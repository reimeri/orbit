# Architecture decision records

These records describe accepted decisions, grouped by the constraint they protect.
When a constraint changes, update the affected record or link to its replacement.
Keep operational instructions in the feature guides.

| Record | Where to look |
| --- | --- |
| [1. Make committed state the handoff point](0001-session-ownership.md) | Agent, subagents, SQLite, forks, UI workers |
| [2. Preserve effects across transport failures](0002-execution.md) | Responses, authentication, QuickJS, shell, output |
| [3. Separate discovery from user data](0003-workspace.md) | Git, worktrees, tags, skills, media |
| [4. Keep document positions independent of widgets](0004-documents.md) | Transcript, search, preview, editor, input |
| [5. Keep browser authority in Orbit](0005-browser.md) | CEF, control leases, CDP, surfaces |
| [6. Keep desktop integration and packaging explicit](0006-desktop.md) | Wayland, GPU, notifications, Nix, AppImage |
