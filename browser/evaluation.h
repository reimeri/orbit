// Decode only own data descriptors. CDP deep serialization and ordinary
// JSON.stringify can invoke page getters after the evaluated script returns.
// All traversal and spooling runs on the file thread; only the UI thread
// submits the next CDP step, after rechecking the request deadline and lease.
class Evaluation {
public:
  struct Step {
    enum Next { Done, Promise, Properties, Compare } next;
    Json data;
  };
  static constexpr size_t budget = 64 * 1024 * 1024;
  explicit Evaluation(const std::string &path) {
    // Rust owns the temporary file. Never recreate it after cancellation.
    int fd = open(path.c_str(), O_WRONLY | O_CLOEXEC | O_NOFOLLOW);
    if (fd >= 0)
      file.reset(fdopen(fd, "wb"));
    if (!file) {
      if (fd >= 0)
        ::close(fd);
      throw std::runtime_error(
          "Could not open private result file; expression was not run");
    }
  }
  static int hex_val(char c) {
    if (c >= '0' && c <= '9')
      return c - '0';
    if (c >= 'a' && c <= 'f')
      return c - 'a' + 10;
    if (c >= 'A' && c <= 'F')
      return c - 'A' + 10;
    return -1;
  }
  static bool parse_u4(const std::string &s, size_t pos, uint16_t &out) {
    if (pos + 4 > s.size())
      return false;
    uint16_t v = 0;
    for (size_t k = 0; k < 4; ++k) {
      int h = hex_val(s[pos + k]);
      if (h < 0)
        return false;
      v = uint16_t((v << 4) | h);
    }
    out = v;
    return true;
  }
  // Reject unpaired UTF-16 surrogate escapes explicitly rather than silently
  // replacing them (which can collapse distinct object keys).
  static bool has_unpaired_surrogate(const std::string &bytes) {
    if (bytes.find("\\u") == std::string::npos)
      return false;
    bool in_string = false;
    for (size_t i = 0; i < bytes.size();) {
      char c = bytes[i];
      if (!in_string) {
        if (c == '"')
          in_string = true;
        ++i;
      } else if (c == '\\') {
        uint16_t u = 0;
        if (i + 6 <= bytes.size() && bytes[i + 1] == 'u' &&
            parse_u4(bytes, i + 2, u)) {
          if (u >= 0xD800 && u <= 0xDBFF) {
            uint16_t lo = 0;
            if (i + 12 <= bytes.size() && bytes[i + 6] == '\\' &&
                bytes[i + 7] == 'u' && parse_u4(bytes, i + 8, lo) &&
                lo >= 0xDC00 && lo <= 0xDFFF) {
              i += 12;
            } else {
              return true;
            }
          } else if (u >= 0xDC00 && u <= 0xDFFF) {
            return true;
          } else {
            i += 6;
          }
        } else {
          i += (i + 2 <= bytes.size()) ? 2 : 1;
        }
      } else {
        if (c == '"')
          in_string = false;
        ++i;
      }
    }
    return false;
  }
  Step receive(bool success, const std::string &bytes) {
    try {
      // Bound work before parsing descriptors or expanding shared subtrees.
      if (bytes.size() > budget - received || ++steps > 16384)
        return error("Result exceeds the evaluation traversal budget; return a smaller projection");
      received += bytes.size();
      if (has_unpaired_surrogate(bytes))
        return error("Not JSON data: string contains unpaired UTF-16 surrogate");
      Json reply = Json::parse(bytes);
      if (!success)
        return error(reply.at("message").get<std::string>());
      if (reply.contains("exceptionDetails")) {
        const auto &d = reply.at("exceptionDetails");
        return error(d.contains("exception") ? reason(d.at("exception"))
                                             : d.at("text").get<std::string>());
      }
      switch (phase) {
      case Initial:
        return visit(std::move(reply.at("result")));
      case PromiseState: {
        const Json *state = nullptr, *result = nullptr;
        if (!reply.contains("internalProperties"))
          return error("Chromium did not provide the promise state");
        for (const auto &p : reply.at("internalProperties")) {
          if (!p.contains("value")) continue;
          if (p.at("name") == "[[PromiseState]]" && p.at("value").contains("value"))
            state = &p.at("value").at("value");
          if (p.at("name") == "[[PromiseResult]]")
            result = &p.at("value");
        }
        if (state && *state == "pending")
          return {Step::Promise, nullptr};
        if (!result || !state)
          return error("Chromium did not provide the promise result");
        if (*state == "rejected")
          return error(reason(*result));
        return visit(*result);
      }
      case Identity:
        if (reply.at("result").at("value").get<bool>())
          return error("Not JSON data: cyclic object");
        return properties();
      case Descriptors:
        descriptors += reply.at("result").size();
        if (descriptors > 262144)
          return error("Result exceeds evaluation property budget; return a smaller projection");
        frames.back().props = std::move(reply.at("result"));
        return advance();
      }
    } catch (const std::exception &e) {
      return error(e.what());
    }
    std::terminate();
  }

private:
  enum Phase { Initial, PromiseState, Identity, Descriptors } phase = Initial;
  struct Frame {
    std::string id;
    Json value, props;
    size_t index = 0;
    std::string key;
    size_t length = 0;
  };
  size_t received = 0, steps = 0, descriptors = 0;
  std::vector<Frame> frames;
  std::unique_ptr<FILE, decltype(&fclose)> file{nullptr, &fclose};

  static std::string dump_utf8(const Json &v) {
    return v.dump(-1, ' ', false, Json::error_handler_t::replace);
  }
  Step output(std::string raw, bool failed) {
    if (raw.size() > 40000 && file) {
      FILE *out = file.release();
      bool ok = fwrite(raw.data(), 1, raw.size(), out) == raw.size() &&
                fflush(out) == 0;
      if (fclose(out) == 0 && ok)
        return {
            Step::Done,
            {{"eval_spill", failed ? "error" : "value"}, {"bytes", raw.size()}}};
    }
    // On a write/close failure the complete payload is still available to Rust.
    return {Step::Done,
            {{failed ? "error" : "evaluation_json", std::move(raw)}}};
  }
  Step error(std::string why) {
    return output("Page evaluation: " + why, true);
  }
  static std::string reason(const Json &e) {
    if (e.contains("value")) {
      const auto &v = e.at("value");
      return v.is_string() ? v.get<std::string>() : dump_utf8(v);
    }
    return e.value("description",
                   e.value("type", std::string("unknown exception")));
  }
  static bool scalar(const Json &r) {
    auto type = r.at("type");
    if (type == "number" && r.value("unserializableValue", std::string()) == "-0")
      return true;
    return !r.contains("unserializableValue") && r.contains("value") &&
           (type == "string" || type == "boolean" || type == "number" ||
            r.at("value").is_null());
  }
  static Json scalar_value(const Json &r) {
    if (r.at("type") == "number" &&
        r.value("unserializableValue", std::string()) == "-0")
      return Json(0);
    return r.at("value");
  }
  Step visit(Json r) {
    if (scalar(r))
      return output(dump_utf8(scalar_value(r)), false);
    if (phase == Initial && r.value("subtype", std::string()) == "promise") {
      phase = PromiseState;
      return {Step::Promise, r.at("objectId")};
    }
    return descend(r);
  }
  Step properties() {
    phase = Descriptors;
    return {Step::Properties,
            {{"objectId", frames.back().id}, {"ownProperties", true}}};
  }
  Step descend(const Json &r) {
    if (frames.size() >= 128)
      return error("Result exceeds evaluation depth limit; return a shallower projection");
    bool array = r.value("subtype", std::string()) == "array";
    if (r.at("type") != "object" ||
        (!array && (r.contains("subtype") ||
                    r.value("className", std::string()) != "Object")))
      return error("Not JSON data: " +
                   r.value("subtype", r.at("type").get<std::string>()) +
                   "; return plain data properties instead");
    // Object IDs are handles, not identity: Chromium can give the same object
    // different IDs. Strict equality with ancestors does not run user code.
    Json ancestors = Json::array();
    for (const auto &f : frames)
      ancestors.push_back({{"objectId", f.id}});
    frames.push_back(Frame{r.at("objectId"),
                           array ? Json::array() : Json::object(),
                           Json::array()});
    if (ancestors.empty())
      return properties();
    phase = Identity;
    return {Step::Compare,
            {{"objectId", frames.back().id},
             {"arguments", std::move(ancestors)},
             {"functionDeclaration", "function(){'use strict';for(let "
                                     "i=0;i<arguments.length;++i)if(this==="
                                     "arguments[i])return true;return false}"},
             {"throwOnSideEffect", true},
             {"returnByValue", true}}};
  }
  static void append(Frame &f, Json value) {
    if (f.value.is_array())
      f.value.push_back(std::move(value));
    else
      f.value[f.key] = std::move(value);
  }
  Step advance() {
    for (;;) {
      auto &f = frames.back();
      while (f.index < f.props.size()) {
        const auto &p = f.props.at(f.index++);
        f.key = p.at("name").get<std::string>();
        if (f.value.is_array() && f.key == "length") {
          f.length = p.at("value").at("value").get<size_t>();
          continue;
        }
        if (p.contains("symbol") || !p.at("enumerable").get<bool>() ||
            !p.contains("value") || p.value("wasThrown", false))
          return error(
              "Not JSON data: accessor, symbol or non-enumerable property");
        if (f.value.is_array() && f.key != std::to_string(f.value.size()))
          return error("Not JSON data: sparse array or extra array property");
        const auto &v = p.at("value");
        if (!scalar(v))
          return descend(v);
        append(f, scalar_value(v));
      }
      if (f.value.is_array() && f.value.size() != f.length)
        return error("Not JSON data: sparse array");
      Json value = std::move(f.value);
      frames.pop_back();
      if (frames.empty())
        return output(dump_utf8(value), false);
      append(frames.back(), std::move(value));
    }
  }
};
