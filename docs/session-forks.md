# Session forks

Hover over a forkable user prompt or the controls row just below it. Click the
**fork icon** on the right to start a new session. Nothing is sent automatically.
The local weekday and send time appear beside the icon.

The prompt text and attachments start in the new session's composer.
Keep an original [file tag](file-tags.md) to reuse its captured bytes,
remove it to omit the file, or add a new tag to attach another workspace file.

Open **Panels → Forks** to see related conversations. Pin Forks for direct access from the rail. Clicking
the fork count beneath a prompt opens the same tree and highlights the branches
that started at that prompt. The panel stays open as you switch within the family
and closes when you leave it.

In a fork, **Forked here** separates inherited history from the new conversation.
Choose **View parent** on that separator to jump to the original prompt. Forks remain ordinary sidebar sessions: rename,
settle and delete them individually. Deleting a project still deletes its sessions.
Deleting the source conversation does not delete its forks.

Forks share the working directory; starting a fork does **not** roll back files,
re-run commands or inherit live tools or subagents. Media directories used by
inherited context are retained until the last referencing session is deleted.

## What the fork inherits

Only main-conversation prompts submitted between turns have saved fork
points. Steering messages don't. You can still fork an earlier saved point
while a turn is running.

A fork starts with the transcript and model context from **before** the
selected prompt, including earlier fork points. Later context compaction
doesn't change those points. The new session has its own copy of the
inherited history, so forking a long chat can take additional disk space.
