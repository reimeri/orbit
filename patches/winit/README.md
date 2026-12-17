# winit: Wayland activation, clipboard and file drops

Base: the official crates.io `winit` **0.30.13** release archive.
[default.nix](default.nix) pins the version, SHA-256 and patch order.

[`notification-activation.patch`](notification-activation.patch) lets an
existing Wayland window submit the notification server's activation token
to the compositor. See [native window activation](../../docs/notifications.md#native-window-activation)
for the corresponding iced patches.

## Clipboard and drops

[`wayland-image-input.patch`](wayland-image-input.patch) adds support for
Wayland file transfers. Upstream 0.30 has no Wayland `wl_data_device` destination; iced's clipboard API
only exposes text. Orbit's local patch registers an ordinary data device per seat,
negotiates Copy for local `text/uri-list` drops, and emits the existing
`WindowEvent::DroppedFile`. `platform::wayland::clipboard_offer` snapshots the selection identity on the input
seat and its original MIME names. Orbit requests one representation at
keypress. Only if a URI list is empty or nonlocal does it open a fallback pipe
on that same offer. Expired offers fail with a request to copy and paste again;
Orbit does not read a replacement selection. Notes selects only images or UTF-8 text. Recognized raw
file formats stream to disk; image, text and URI-list reads are bounded. No X11, helper executable or clipboard-manager protocol is involved.

On Hyprland only the first data device on a connection receives the selection.
The iced-winit `wayland-clipboard.patch` reads standard text from that same
winit offer, leaving writes and primary selection to iced. Only synchronous
text reads wait on the UI thread, with a one-second deadline.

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

Cargo uses the application's root lockfile, not the release archive's. The public
`platform::wayland::local_file_paths` parser is shared by drops and clipboard
imports; app tests exercise this API without including private winit sources. A missing
`.build-deps/winit` link on a fresh checkout is expected until `nix develop`.

## Updating the pin or patch

1. Download/unpack the official release in a temporary working directory. Verify
   its SHA-256 against the crates.io release checksum. Keep a pristine copy.
2. Work in the order listed in `default.nix`, using `patch -p1 --fuzz=0`.
   For each patch you change, save a copy of the tree **after earlier
   patches but before this one**. Apply this patch, edit and diff against
   that copy before applying the next patch. Both patches touch
   `src/platform/wayland.rs`; a combined diff would apply changes twice.
   Use `/dev/null` as the old path for new files and exclude generated
   files, registry metadata and the upstream lockfile. Check the complete
   series against a fresh copy of the release.
3. When upgrading, update `version` and `hash` in `default.nix`, the exact app
   dependency in `crates/orbit-app/Cargo.toml`, and the root lockfile as needed.
   Never use a floating branch or relax the checksum to make a build pass.
4. Run `nix develop --command just verify`, `nix flake check`, and
   `nix develop --command just smoke-gpu` on a Wayland desktop. Confirm
   `cargo tree --locked -e features -i winit` still has no X11 backend.
   See the [native input checks](../../docs/images.md#native-input-implementation-and-acceptance) after behavior changes.
