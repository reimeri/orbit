# Development and compilation

## Environment

Use `nix develop` for Rust, Cargo, rust-analyzer and native libraries. Launch
your editor from the shell or configure it to use the flake. The supported
toolchain is pinned by `flake.lock`. Keep iced out of `orbit-core`; the app uses
wgpu on native Wayland, without an X11 backend or software-renderer fallback.

The flake has a source allowlist. New build inputs must be known to Git
(`git add <files>`) as well as included by the allowlist. The shell prepares
`.build-deps/` links to checksum-pinned patched dependencies in the Nix store;
package and formatting checks prepare their own links. Do not edit the links or
Cargo's registry. Re-enter the shell after changing a patch. Nix normalizes
mtimes: if Cargo reuses a stale artifact, clean only the affected crate and
profile. See the patch notes for the pin, rationale and regression checks:

- [notification activation: iced runtime, iced-winit and winit](notifications.md#native-window-activation)
- [winit: clipboard and file drops](../patches/winit/README.md)
- [iced-winit: screenshot ordering](../patches/iced-winit/README.md)
- [iced-wgpu: image, quad and scissor snapping](../patches/iced-wgpu/README.md)
- [iced-widget: editor, menus and Markdown](../patches/iced-widget/README.md)
  and [pulldown-cmark: block math](../patches/pulldown-cmark/README.md)
- [cryoglyph: retaining glyphs when the GPU atlas grows](../patches/cryoglyph/README.md)
- [cosmic-text: shaping](../patches/cosmic-text/README.md) and
  [iced-graphics: layer merging, caret and selection](../patches/iced-graphics/README.md)
- [QuickJS: pending-module lifetime](../patches/quickjs/README.md)

## Comment policy

Keep source code free of comments, including doc, inline and block comments. Express
intent through names and structure. Delete tautologies and stale explanations.
File an issue for a workaround rather than defending it in the source. Record
non-obvious choices, their constraints and consequences in [ADRs](adr/README.md).

Run `just lint-comments` for the ratchet, also part of `just lint` and
`just verify`. It checks tracked and non-ignored new source files, including
tests and standalone scripts. Comments are welcome in build recipes and
configuration files, including the `justfile`, Nix, TOML, YAML workflows,
Git configuration and AppArmor profiles.

For dependency patches, the parser sees only the resulting text of each hunk
and reports additions. Include both delimiters when editing a multiline literal
or block comment so the parser can distinguish them.

Upstream context, literal data, interpreter directives, generated locks,
assets and prose aren't code comments.

[The baseline](../scripts/comment-baseline.txt) preserves the Apache adaptation
notice and public API docs in iced patches whose crates deny missing docs.
Each entry covers one occurrence in one path, independent of line number.
When removing an exception, delete its baseline entry in the same change.
After initial seeding, the baseline can only shrink. Local lint compares with
HEAD; the pull request check compares with the base commit. Reproduce it with
`nix develop .#lint --command just lint-comments <base-sha>`. This smaller
shell needs neither Cargo nor CEF.

## Choose the cheapest useful check

Run these from the repository root inside `nix develop`:

| Situation                       | Command                                            |
| ------------------------------- | -------------------------------------------------- |
| Most edits                      | `cargo check --locked -p orbit` or `just check` |
| Core logic                      | `cargo test --locked -p orbit-core`                 |
| One test                        | `cargo test --locked -p orbit-core <test-name>`     |
| Integrated CEF browser (sandboxed Linux user) | `just browser-smoke` |
| Need to see the UI              | `just run`                                         |
| Renderer/Wayland changes        | `just smoke` and `just smoke-gpu`                  |
| Before handing off a change     | `just verify`                                      |
| Packaging or Nix changes        | `nix flake check`                                  |
| Nix sandbox troubleshooting     | `nix build --no-link .#test-check`                 |
| Release CI or release-only bugs | `nix build .#release-check`                        |
| Actual performance measurements | `cargo run --locked --release`                     |

`just test` selects the pinned Mesa Lavapipe CPU Vulkan driver. For a focused UI
test use `just test <test-name>` or
`./scripts/test-renderer.sh cargo test --locked -p orbit <test-name>`.
`just verify` checks formatting, Clippy, workspace tests, QuickJS under
Valgrind, and rendered frames on a private headless Weston compositor.
Tests use temporary state and local fixtures; they do not verify login or live
model access. The smoke and marketing recipes enable the `staged-capture`
feature for the full fixture suite; those scenes and assets are not in the
default binary. `just smoke-gpu` checks your desktop driver, which Lavapipe
cannot validate.

- `nix flake check` checks formatting, builds the release package and captures
  a real frame from the wrapped installed binary. It does not run workspace
  tests. Use `nix run` to try the package interactively.
- `nix build --no-link .#test-check` runs the sandboxed workspace tests and
  QuickJS memory checks. Only the two Orbit crates use optimization level 0;
  dependencies retain release optimization.
- `nix build .#release-check` requires the same package and formatting checks
  as `nix flake check`, plus workspace tests at full release optimization and
  both QuickJS memory checks. Leave it to release CI unless explicitly
  requested or investigating a release-only failure. A local build makes
  the checked package available at `result/bin/orbit`.

Wait for events in tests, not elapsed time. Subscribe before checking a condition;
use the notification for the state being asserted (for example, *commit* for
durable state, not the earlier UI change). Gate concurrent work with channels
or FIFOs. Advance a fixture clock when the behavior under test depends on time.
Keep deadlock detection outside the test, e.g. `timeout 10m just test`; do not
make successful assertions depend on a busy machine meeting a deadline.

Keep `target/` and the same toolchain, linker (mold), profile and compiler flags
between builds. Dev/test profiles are incremental and retain line tables, not
full dependency debug info. Nix builds do not use the local `target/` tree.
They cache compiled dependencies and then `orbit-core` separately for the app
and tests. UI edits reuse the core build; core edits also rebuild the app.
Changes to manifests, the lockfile, Cargo configuration, patched dependencies
or the toolchain can trigger a cold build. Add `-L` to see what compiles.

Use `just timings` for a Cargo timing report, a temporary `CARGO_TARGET_DIR`
for cold measurements, or `CARGO_BUILD_JOBS=4` if memory is constrained.

## Publish a Linux AppImage

On `master`, commit the code you want to ship, then run:

```sh
./scripts/release.sh 0.1.2
```

Use a new Cargo version (an optional leading `v` is accepted). The script
updates the workspace version and lockfile together, shows the diff, and runs
`just verify` before committing **only** `Cargo.toml` and `Cargo.lock`.
Keep unrelated edits out of those two files. It creates an annotated tag and
pushes `master` and that tag to `origin` atomically, triggering the release.
If verification fails, the edits stay in the checkout; fix the failure and
rerun the same command. If the push fails, retry the printed push command.

The [release workflow](../.github/workflows/appimage.yml) only builds new
version tags; the tag must be exactly `v` plus the Cargo version. It runs
`nix build --no-link -L .#release-check` in parallel with the AppImage build.
Publishing requires both the Nix check and the AppImage smoke test to pass.

The workflow builds the AppImage on x86_64 Ubuntu 26.04, then tests the
resulting image on a fresh runner without Nix. It checks the embedded update
feed, reconstructs the image from its zsync control file and a local seed,
verifies the checksum, captures a window under Weston/Lavapipe, and tests
the sandboxed CEF helper with a loopback site.
Only then does it attach the AppImage, SHA-256 file and `.AppImage.zsync` to
the tag's GitHub Release. The embedded feed tracks GitHub's latest stable
release in the publishing repository (`reimeri/orbit` for local builds);
prereleases still get all three assets but are not advertised by that feed.

No release credentials beyond the workflow's `GITHUB_TOKEN` are needed; the repository
must allow Actions to write release assets. To retry a failed build or upload,
rerun the failed jobs for the same tag. Publication skips identical assets and
refuses to overwrite different bytes. Protect release tags and do not move them.

For a local packaging build, install the Ubuntu build dependencies listed in the
workflow, plus Nix and rustup. From the checkout on that system:

```sh
nix build .#appimage-inputs --out-link result-inputs
export RUSTUP_TOOLCHAIN="$(cat result-inputs/rust-version)"
rustup toolchain install "$RUSTUP_TOOLCHAIN" --profile minimal
packaging/appimage/build.sh result-inputs target/dist
```

Build **outside** `nix develop` for this target. Nix supplies the same patched
crate sources and dictionary as the Nix package, the unmodified upstream CEF
archive matching the pinned headers, and a checksum-pinned Type 2 AppImage
runtime. The AppImage ships a 512 px desktop icon, strips the staged CEF binaries,
and keeps only the US English locale pack for Chromium’s built-in strings. ICU
and rendering resources are retained for multilingual web content. Ubuntu
supplies the ELF interpreter and system ABI. The launcher
finds bundled resources relative to itself; it doesn't change the library
search path or tools available to agent shell commands.

## Capture a marketing screenshot

From the repository root, run:

```sh
nix develop --command just marketing-shot
```

This writes **`target/orbit-marketing.png`**, a 2560 × 1600 capture of the
window contents (1280 × 800 at 2× scale). To choose a different output file,
pass its path, for example `just marketing-shot "/tmp/Orbit demo.png"`
inside the dev shell. The parent directory must exist.

The recipe uses the smoke test’s private headless Weston display and pinned
CPU Vulkan driver. It doesn’t need a desktop or login, use your Orbit state,
or execute the commands shown in the chat. Edit the [staged sessions and
transcript](../crates/orbit-app/src/ui/marketing.rs) to change the scene.

To rebuild the banner at the top of the README from that capture, run:

```sh
nix develop --command just marketing-banner
```

This combines the full window with the title and background in
[`assets/marketing/`](../assets/marketing/) and writes `orbit-banner.png` there.
It does not retake the screenshot. To preview an alternate capture without
changing the README image, use `just marketing-banner "/tmp/Orbit demo.png" "/tmp/banner.png"`
inside the dev shell.

## Runtime troubleshooting

- **No Wayland session:** verify `WAYLAND_DISPLAY` and `XDG_RUNTIME_DIR` from a
  terminal in your Wayland desktop. Xwayland is intentionally unsupported.
  For SSH/CI use `just smoke` instead of inventing a display value.
- **GPU startup trouble:** verify the host's Vulkan/graphics driver installation
  and Wayland session, then retry. On NixOS keep `hardware.graphics.enable` and
  the appropriate vendor driver enabled. On other distributions, `nix develop`
  adds the pinned Mesa hardware drivers to Vulkan discovery unless you set
  `VK_DRIVER_FILES`, `VK_ICD_FILENAMES` or `VK_ADD_DRIVER_FILES`. Clear stale
  overrides (including `ICED_BACKEND` and `WGPU_BACKEND`) before re-entering the
  shell and run `just smoke-gpu` to check the GPU. Proprietary drivers still need
  a working host setup. The installed wrapper supplies loaders, not a
  machine-specific graphics driver. There is no application software fallback.
- **No Vulkan adapter for tests:** run `just test` inside `nix develop` to select
  the pinned CPU driver, or use `scripts/test-renderer.sh` for a focused Cargo
  command. Do not export its ICD selection in your normal desktop environment.
- **Missing native library or linker:** re-enter `nix develop`. A raw
  `target/debug/orbit` is intended to run inside the dev environment. Use the
  wrapped `nix run` / `result/bin/orbit` outside it.
- **Fonts:** the shell and package provide a fontconfig fallback containing
  DejaVu and normal system/user font directories. The package preserves an
  explicitly supplied `FONTCONFIG_FILE`.
- **Unexpected rebuild:** check changes to the compiler, features, profile,
  `RUSTFLAGS`, target triple, linker configuration and environment before cleaning.
  Reopening the same pinned shell alone should not require recompilation.
- **Smoke timeout:** rerun `just smoke` and inspect its printed app/Weston logs.
  Test `just smoke-gpu` separately to distinguish CPU-driver/window plumbing from
  the host GPU stack. A Lavapipe check passing does not certify the host GPU.

## Implementation notes

The [Part 3 architecture review](architecture-review.md) records the refactors
and the reasoning behind the boundaries that were kept.

`crates/orbit-core` owns persistence, OAuth, the provider, agent loop and tools.
`crates/orbit-app` owns iced UI, clipboard, the browser panel and folder selection. `browser/host.cc` is the
separate sandbox-enabled CEF host; see [the browser guide](browser.md).
Audio inspection runs FFmpeg’s `ffprobe` under `timeout` from `ORBIT_MEDIA_TOOLS` (Nix shell
and package) or `PATH` (install FFmpeg and coreutils on the AppImage host).
PDF previews run Poppler’s `pdfinfo` and `pdftoppm` from `ORBIT_PDF_TOOLS`
(the packaged tool directory; otherwise resolved on `PATH`). The Nix package and dev shell supply both tools.
The AppImage uses the host’s Poppler installation, including its matching fonts
and CMap data, and does not change the agent shell’s tool or library paths.

The installed wrapper provides Git and xdg-open; the desktop provides the portal
for the optional folder chooser. Manual path entry needs no portal.

The Wayland app ID, desktop entry and icon name are all `orbit`. Packaging resizes
[`assets/icon/orbit.png`](../assets/icon/orbit.png) for the desktop icon theme. The square sRGB master keeps
its transparent corners; the package downsizes it without cropping.

- [Code mode](code-mode.md) documents execution, resource limits and recovery.
  [Responses transport](responses-websocket.md) covers connection reuse and fallback
  to full input.
- [Session and rendering performance](performance.md) covers storage boundaries,
  recovery, and viewport caches. For measurements, see the
  [whole-app performance audit (HTML)](benchmarks/app-performance.html),
  [session and rendering benchmarks](benchmarks/session-and-rendering.md),
  [editor benchmarks](editor-performance.md) and [file-index benchmarks](file-tags.md#verification-and-benchmarks).
- Use `theme::button` and the shared styles in `crates/orbit-app/src/theme.rs`
  rather than hard-coded colors. For vertical scrolls use `scrollbar::scroll`:
  it reserves the rail even when content fits. Keep row backgrounds and hit
  targets outside that gutter. Use `scrollbar::horizontal` for horizontal scrolls.
- Test captures share one Vulkan engine. Serialize prepare/render/readback in
  `test_renderer.rs` because cloned iced MSAA pipelines share resizable targets.
  CPU fixture preparation can run in parallel.
- To update the fixed model catalog, follow the
  [model-update skill](../.agents/skills/update-openai-models/SKILL.md).
