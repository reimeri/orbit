# 5. Bind browser actions to the tab and its current driver

The user and agent share a [browser tab](../browser.md). An operation can
finish after the user takes control, closes the tab or replaces its login.
Checking permission only at dispatch would let a late screenshot or script
result cross that boundary.

Orbit owns tab identity, driver changes and host lifetime. Requests use a
private connection to the sandboxed CEF helper, not a debugging port.
A result still has to belong to the same tab and driver after asynchronous
processing. Taking control can suppress results but cannot undo actions
already dispatched. Browser ownership does not restrict local shell access.

## Page and host boundaries

- A resized panel may still display an old frame. Its coordinates are not
  valid for the new surface. Similarly, a semantic action targets the node
  from inspection, not whatever element now has focus or a matching label.
- Reading a JavaScript value can run page code. Calling a getter or
  `toJSON` while collecting a result could perform an action the requested
  expression never did. [Evaluation](../browser.md#evaluate-page-javascript)
  returns data properties, not handles. An expression can have side effects
  even if collecting its result fails. That's why Orbit opens a private
  output file before dispatch: the size isn't known yet and rerunning the
  script to recover lost output could repeat an action.
- CEF callbacks can release their buffers on return and tab closure can be
  synchronous. The [host](../../browser/host.cc) copies callback data before
  handing it to workers. Shutdown needs to allow cookie flushing; unexpected
  exit also requires cleaning up renderer processes.

## Pinned CEF workarounds

Chromium changes the stack guard in forked children that return through
`CefExecuteProcess` ([CEF #3912](https://github.com/chromiumembedded/cef/issues/3912)).
That explains `NO_STACK_PROTECTOR` on the Linux call path. Revisit the
reader-mode switch on upgrade ([Orbit #19](https://github.com/reimeri/orbit/issues/19)).
The `native_browser_spa_link_keeps_rendering` check looks for a subsequent
paint because a URL change alone didn't catch the failure.
