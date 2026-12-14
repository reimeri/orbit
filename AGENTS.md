# General implementation guidance

Project-specific requirements override these defaults.

Read [README](README.md) for the project overview and [Development](docs/development.md)
for the pinned environment, build commands and troubleshooting. Prioritize the
requested task and keep the implementation simple without cutting useful functionality.

## Preserve agent-relevant data

- Never truncate or discard data that the agent might need. Output budgets limit what is sent inline, not what is preserved.
- If data is too large to send inline, save it completely to a private temporary file under `/tmp` and give the agent the file's absolute path and exact byte size instead. The agent can read or search the file for what it needs.
- Do not delete or otherwise manage these temporary files; leave cleanup to the OS. If saving fails, retain the data and report a recoverable error rather than returning incomplete output as though it were complete.
- Display-only shortening is fine when the complete underlying data remains available.

## Failure recovery & threat model

Orbit is a single-user local desktop app whose agent runs local shell commands.
Design recovery and validation proportionally to that environment:

- Automatically recover when safe from realistic failures: network/API drops, OAuth expiry, process crashes or restarts, and missing or deleted user files.
- If recovery needs user action, explain what failed, what was preserved, and the shortest way to continue.
- Do not engineer or test multi-tenant server defenses or contrived local-storage faults: no TOCTOU symlink-swap hardening, no workspace jailbreaks that hurt legitimate local workflows (e.g. `@`-tagging symlinks or `../` paths), no arbitrary DoS size caps on internal model/tool JSON, and no per-table local SQLite write-failure / config-file-sabotage retry machinery.

## Compatibility

The only part of the codebase that should have backwards compatability is session loading. Old user sessions should generally be loadable with newer versions of orbit.

Otherwise do not maintain backward compatibility.

## Rust development workflow

- Use `nix develop --command <tool> ...` or work inside `nix develop`.
- Prefer `cargo check --locked` for iteration and `cargo test --locked -p orbit-core` for core-only changes.
- Preserve `target/`; do not routinely run `cargo clean`, release builds, or `nix build` in the edit loop.
- Keep compiler flags, feature selection, and linker configuration stable. Toolchain/flag changes rebuild dependencies.
- Run `just verify` before handoff; also run `nix flake check` for packaging or Nix changes and `just smoke-gpu` for graphics changes when a Wayland desktop is available.
- Use `nix build --no-link .#test-check` only as needed to investigate Nix sandbox failures.
- Leave `nix build .#release-check` to release CI unless the user explicitly requests it or you are investigating a release-only failure.
- Keep iced out of `orbit-core`. Target native Wayland only, with no X11/Xwayland backend.
- Use `orbit` for configuration and state; do not read or migrate older directories on startup.

## Avoid Overly Defensive Code

Write idiomatic, straightforward Rust. Trust the type system and established invariants instead of adding redundant checks and abstractions.

- **Validate at boundaries.** Validate untrusted input once when parsing or constructing values. Pass validated, strongly typed values inward rather than repeatedly checking the same conditions.
- **Trust established invariants.** Do not defensively revalidate values already guaranteed by Rust's type system, validated constructors, or internal APIs. Avoid redundant `Option` checks, unnecessary pattern matching, and repeated validation of known-good data.
- **Avoid premature helper extraction.** Keep single-use logic inline at the call site unless extracting it meaningfully improves readability, encapsulates a complex operation, or enables reuse.
- **Keep error handling proportional.** Use `Result` and `?` for operations that can legitimately fail. Do not wrap infallible internal operations in unnecessary `Result` or `Option` types, introduce redundant error handling, or silently swallow errors with fallbacks such as `unwrap_or_default()`.
- **Do not hide invariant violations.** Handle expected failures explicitly, but do not add fallback branches for states that should be impossible under established invariants. Fix broken assumptions at their source rather than masking them with defaults.

## Testing guidelines

Inspect existing coverage before adding tests. Choose the smallest set that
would catch plausible bugs, prioritizing state transitions, persistence across
restarts, concurrency/cancellation, and real user workflows. Trivial or already
covered changes need no new tests.

### Test design

- **Test observable contracts, not internals.** Tests should survive refactors that preserve behavior. Assert through public APIs and structured state rather than private fields, internal widget trees/IDs, SQLite table/column names, or internal operation/commit/shaping counts.
- **Do not freeze incidental presentation or tuning.** Never hardcode exact UI copy, error/notice prose, formatted labels, relative timestamps, theme colors/contrast thresholds, model/tool catalog lists, defaults, animation phases/timings, or tuning caps. Assert typed errors, structured fields, or presence/absence (`is_err()`, `is_some()`); derive limits and catalog choices from shared constants or explicit test fixtures.
- **Keep independent expected values for real contracts.** For actual protocols, persisted formats, specified algorithms, and deliberate fixtures, verify concrete expected outcomes independently rather than calling the implementation under test or writing tautologies.
- **Avoid pixel-scraping and sub-pixel layout locks.** Do not use software screenshots (`test_renderer::screenshot`), raw RGBA comparisons, exact `f32` equalities, or `< 1px` geometry checks to test styling, hover states, tooltips, icons, borders, opacity, or animations. Reserve GPU/pixel assertions strictly for custom renderer/atlas patches and a minimal Wayland smoke check.
- **Do not scrape UI layouts to drive state tests.** Dispatch messages or call state APIs directly instead of rendering full views to click by exact label text or guess widget coordinates from container geometry. Only use layout/input rendering when layout, hit-testing, containment, or overflow is the behavior under test.
- **Never lock in unwanted behavior.** Do not write tests for backward compatibility (retired models, old schemas/directories) or freeze missing features and UX quirks (e.g. asserting a menu ignores keyboard navigation).
- **Use realistic, asymmetric, lightweight inputs.** Prefer small parameterized limits and modest fixtures over allocating tens of megabytes, spawning dozens of OS processes, seeding tens of thousands of SQLite rows, or leaking megabytes into `/tmp`. Use asymmetric inputs and real failure modes to catch bugs uniform inputs miss.

### Test structure & hygiene

- **Prefer the lowest-cost test level** that reliably detects the targeted failure; use integration tests only when correctness depends on component interactions.
- **Do not pollute production code for tests.** Never add `#[cfg(test)]` fields, counters, callbacks, or synchronization probes to production types solely to observe or orchestrate private internals. Keep test seams limited to lightweight boundary injection (e.g. loopback fixture URL or deterministic clock to avoid network/wall-clock flakiness).
- **Do not test third-party crates or OS/stdlib guarantees.** Skip tests that primarily exercise `iced` built-in widgets (`hover`, `column!`, `draw_svg`, `draw_image`), `reqwest` redirects, derived `serde` errors, `chrono` formatting, POSIX semantics, or unused third-party APIs.
- **Keep benchmarks, probes, and live scripts out of `#[test]`.** Do not add `#[ignore]` timing/CPU/memory probes or paid live-API scripts to unit test modules (put standalone benchmarks/tools under `examples/` or `scripts/`). Keep `ui/smoke.rs` minimal—only a few stages verifying native Wayland/wgpu startup, screenshot ordering, and representative rendering—rather than an unasserted tour of every UI feature.
- **Keep tests deterministic and self-contained.** Never depend on wall-clock sleeps/timeouts for grouping or ordering, external environment variables that silently pass when unset, or uncleaned temp directories.
- **Consolidate overlapping scenarios.** Extend an existing test when exercising the same mechanism rather than adding parallel tests with heavy duplicated setup.

### Reviewing tests

- Ask whether each test would actually fail if the targeted behavior were broken (avoid no-op callbacks, immutable-borrow assertions, and false-cause checks).
- Remove duplicate, trivial, or implementation-coupled tests—including any dead helpers or `#[cfg(test)]` hooks they leave behind.
- Do not weaken assertions or change expected values merely to make a failing test pass.
- Run relevant tests after changes and report failures honestly.
- Briefly explain what important risks the new tests cover and any significant risks left untested.
