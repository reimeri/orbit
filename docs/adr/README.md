# Architecture decision records

These notes explain why Radar handles a few cross-component problems the way
it does. The failure cases matter when evaluating a change. The particular
locks, data structures, UI components and dependency patches are replaceable.

When revisiting a decision, describe the trade-off and how to check the
behavior at risk. Keep usage instructions in the feature guides and
version-specific workarounds in the [patch notes](../development.md#environment).

| Problem | Decision |
| --- | --- |
| A save finishes after the user edits or stops a session | [Publish committed changes without replacing live state](0001-session-ownership.md) |
| The connection drops after a tool changes the workspace | [Recover without repeating effects](0002-execution.md) |
| Search results or Git status disagree with files on disk | [Separate discovery from user data](0003-workspace.md) |
| Text moves or leaves the screen during selection or search | [Identify positions in the document](0004-documents.md) |
| A browser operation outlives the user's handoff | [Bind actions to the tab and its current driver](0005-browser.md) |
| A desktop event outlives its original target | [Track the lifetime of desktop resources](0006-desktop.md) |
