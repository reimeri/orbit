# 5. Keep browser authority in Orbit

**Context.** The [browser](../browser.md) spans a Rust session, a sandboxed CEF
process and an untrusted page. A callback can outlive a tab, resize or user
takeover. Reading a JavaScript value can itself run page code.

**Decision.** Rust owns host lifetime, tab identity, control leases and output
files. Neither the model nor a widget chooses host handles, profiles or CDP
methods. Share project identity only across Git-registered worktrees, preserving
the project's relative subdirectory. Use private pipes, not a debugging port;
separate protocol output from native diagnostics. On Linux the call path into
`CefExecuteProcess` requires `NO_STACK_PROTECTOR`: Chromium changes the guard in
forked children that return through that path ([CEF #3912](https://github.com/chromiumembedded/cef/issues/3912)).

- In `browser/host.cc`, CEF's UI thread owns objects and admits work. Copy
  callback-owned buffers before returning. Parse large results and spool on
  file workers. Count submitted calls through response and decoding even after
  cancellation. Let one step per request access its decoder at a time. Drain
  workers before shutdown. EOF allows cookie flushing. On unexpected exit,
  terminate the process group before reaping its leader to avoid orphaned
  renderers. Closing can erase a tab synchronously.
- Recheck deadline and lease between steps and after Rust finishes asynchronous
  processing, before returning page content, errors or files. Release transient
  handles even after cancellation. Don't recreate a cancelled destination.
  Keep large values out of the JS heap and nested JSON opaque to the shared IPC
  decoder so one deep result can't disconnect unrelated tabs.
- In `semantics.h`, follow accessibility child IDs, not wire order, in the main
  frame. Exclude editable values, iframe trees and labels incorporating other
  fields' values. Validate and act synchronously on the resolved node rather
  than reselecting it or relying on current focus.
- In `evaluation.h`, read own data descriptors in the page world without adding
  user activation or bypassing CSP. Avoid deep serialization and stringify:
  getters could execute after the requested script. Object handles aren't
  identity; compare ancestors by strict equality. Reject unpaired UTF-16
  escapes rather than silently collapsing distinct keys.
- Match input to the current surface generation. Share the centered rectangle
  for drawing and hit testing in DIPs, not backing pixels. During fit resizing
  an old frame can stay visible but isn't a new input target. Use Linux XKB
  codes and actual virtual-key mappings. Keep captured drags through release
  outside the bounds; cancel on target loss. Repaint the old popup footprint.
  Recycle frame storage only after the last reader releases it.

**Consequence.** Lifecycle errors belong to the originating request. Page
results and late queued input cannot follow the user into a replacement tab.

Track removal of the version-specific reader-mode switch in
[Orbit #19](https://github.com/reimeri/orbit/issues/19). The regression check is
`native_browser_spa_link_keeps_rendering`: the URL can change before the
soft-navigation observer runs, so verify a subsequent paint.
