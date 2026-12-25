# iced-winit: Wayland integration and screenshot ordering

Base: checksum-pinned crates.io **iced_winit 0.14.1**. See
[default.nix](default.nix) for the patches applied without fuzz.

- [`notification-activation.patch`](notification-activation.patch) routes the
  iced window ID and desktop activation token to the live winit window.
  See [native window activation](../../docs/notifications.md#native-window-activation).
- [`wayland-clipboard.patch`](wayland-clipboard.patch) reads standard text
  from [winit's Wayland offer](../winit/README.md). Two independent data
  devices don't reliably receive the same selection. For asynchronous
  clipboard tasks (including browser and menu paste), capture the offer at
  dispatch and read it on a worker so a slow clipboard owner cannot block
  the window thread. Writes and primary selection still use iced.

## Screenshot ordering

Upstream executes `window::screenshot` against the renderer's last recorded
primitives, even after rebuilding the UI. Normal paragraph text is recorded via
weak references. Replacing the widgets or their paragraphs invalidates those
references: screenshots retain stale backgrounds/icons but omit text. A delay
before requesting a screenshot does not guarantee the next redraw's ordering.

[`screenshot-ordering.patch`](screenshot-ordering.patch) queues requests on
their owning window. A private control
event runs the existing redraw handler's UI update/layout/draw and IME-preedit
steps before rendering the screenshot offscreen. Multiple pending requests for
the same window share the resulting image. No extra display-frame subscription
event is broadcast: otherwise a `window::frames` subscriber requesting captures
could recursively trigger itself.

Captures do **not** wait for presentation or configure/acquire a window surface.
Wayland frame callbacks can be withheld for occluded/minimized windows; waiting
for a successful presentation can stall captures indefinitely. The normal display
redraw path is unchanged. Nonzero-sized hidden windows can still be captured.
Closing a window, requesting a nonexistent window, or capturing at zero size
cancels the pending task by dropping its sender (the API has no error result).

## Regression coverage

The [screenshot fixture](../../crates/radar-app/src/screenshot_check.rs)
requests a capture immediately after a view change, then changes the text
and marker and requests two more captures. It checks for missing text,
stale content and lost or inconsistent queued responses.

This runs with `staged-capture` in `just smoke` (part of `just verify`) and
`just smoke-gpu`. The installed package smoke check uses the default build
and does **not** exercise the ordering fixture. These checks do not simulate
minimized windows or surface errors.

After changing a patch, re-enter `nix develop`. If Nix-normalized source
mtimes leave stale artifacts, invalidate only the patched crate with
`cargo clean -p iced_winit`. Preserve the rest of `target/`. Run
`just verify`, `nix flake check`, and `just smoke-gpu` on a Wayland desktop.
Remove this patch when upstream provides equivalent capture ordering.
