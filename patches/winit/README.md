# Orbit Wayland image clipboard and file drops

Base: the official crates.io `winit` **0.30.13** release archive.
`default.nix` pins its version and SHA-256; `wayland-image-input.patch` contains
only Orbit's changes. Upstream source and its license are fetched into the Nix
store, not copied into this repository.

Upstream 0.30 has no Wayland `wl_data_device` destination; iced's clipboard API
only exposes text. Orbit's local patch registers an ordinary data device per seat,
negotiates Copy for local `text/uri-list` drops, and emits the existing
`WindowEvent::DroppedFile`. `platform::wayland::clipboard_offer` selects the preferred
image or UTF-8 text MIME on the input seat and returns its pipe immediately.
Orbit drains that single pipe asynchronously with a ten-second timeout and byte
limit. No X11, helper executable or clipboard-manager protocol is involved.

For a copy, `copy_clipboard_file` sets the selection during the button action,
using the seat's input serial and an open file. It does not first read the image
or round-trip through the storage worker. Requests from paste targets stream the
original bytes off the event loop, even after Orbit loses focus or unlinks the
note image. Nonblocking writes have a ten-second deadline.

URI reads run through calloop with a ten-second timeout and a 1 MiB limit.
Dropped offers are owned by their transfer until finish/destruction, not the next
drag's enter/leave lifecycle. The implementation dispatches the small destination
protocol directly to avoid SCTK 0.19's destruction of still-transferring dropped
offers when a new drag enters. Selection follows the latest keyboard, pointer-button
or touch input and is cleared on keyboard-focus loss/removal. Transfer pipes
are close-on-exec so agent subprocesses cannot inherit them.

Cargo uses the application's root lockfile, not the release archive's. App tests
include the patched URI parser directly so spaces, Unicode and rejection of
nonlocal URIs are checked against the production code. A missing
`.build-deps/winit` link on a fresh checkout is expected until `nix develop`.

## Updating the pin or patch

1. Download/unpack the official release in a temporary working directory. Verify
   its SHA-256 against the crates.io release checksum. Keep a pristine copy.
2. Apply `wayland-image-input.patch` with `patch -p1 --fuzz=0`, make the desired
   edits in that temporary source tree, and regenerate a unified diff against
   the pristine release. Include newly added files with `/dev/null` as their old
   path; exclude generated files, registry metadata and the upstream lockfile.
3. When upgrading, update `version` and `hash` in `default.nix`, the exact app
   dependency in `crates/orbit-app/Cargo.toml`, and the root lockfile as needed.
   Never use a floating branch or relax the checksum to make a build pass.
4. Run `nix develop --command just verify`, `nix flake check`, and
   `nix develop --command just smoke-gpu` on a Wayland desktop. Confirm
   `cargo tree --locked -e features -i winit` still has no X11 backend.
   Follow `docs/images.md` for native input acceptance after behavior changes.
