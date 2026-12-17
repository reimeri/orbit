# 1. Make committed state the handoff point

**Context.** A session can stream while a worker is saving it. The sidebar can
outlive either the conversation or the worker. Treating a visible status as a
lock, or replacing live state with the last saved snapshot, loses edits.

**Decision.** In `orbit-core/agent`, acquire locks in this order when needed:
library barrier, family lifecycle, per-session hydration, conversation persistence,
short-lived state. Never hold the state or summary registry lock over I/O. Don't
hold family admission while waiting for an agent, a process or an async result:
the finishing task may need admission itself. Signal under the guard, then
release, wait and recheck. Foreground storage jobs take priority, but waiters
within each tier remain FIFO and background work gets a turn under sustained load.

- Give the spawned future its reservation before its first poll. Install the
  cancellation token with the running state. Only that generation can release
  its reservation, and only terminal bookkeeping can leave Stopping. Keep late
  output. A turn includes final persistence even after visible activity ends.
- Commit a first message and consume its shared draft together. Publish accepted
  edits by applying only the committed change to live state. Serialize steering,
  tool notices and child delivery with the final checkpoint so input either
  continues the current turn or arrives after the idle transition.
- Parent and children share admission. Stop All closes even unloaded families;
  only an explicit start reopens that family. Filing settles delivery without
  resuming queued work. Delete a family atomically before eviction. Project
  removal also closes library admission during discovery, since its set of
  families could otherwise grow. Reject old loads, callbacks and sidebar
  snapshots after deletion, even when a damaged child has no readable summary.
- Snapshot the selected profile when accepting a child assignment. Show the
  latest assignment per child, but keep historical results addressable. Publish
  notifications only for durable results. Preserve terminal text on failed
  delivery rather than rerunning the child. Wake waiters for assignment changes,
  not every streamed token. Acknowledgment covers only failures visible at the
  user action; newer failures and outstanding questions remain independent.

**Storage consequences.** In `store`, serialize and diff before taking the SQLite
writer. Read committed WAL snapshots independently. Release the writer before
advancing the checkpoint generation. A separate passive checkpointer can retry
frames held by a reader even if no more writes arrive. Decode history in batches
and rebuild indexes in source order. Publish cold recovery only after durable
repair; an evicted live runtime is not a restart. Keep its process IDs, unread
results and JS store, not its transcript. Failed saves stay dirty for retry and
must not prevent unrelated sessions from flushing.

A [fork](../session-forks.md) is not just a transcript prefix. Store both history
lengths and edits relative to the **stored** pre-submission predecessor. Tool
rows can be rewritten, provider context replaced, and pending observations not
yet consumed. Load headers first, reconstruct immutable deltas in prefix order
from one snapshot when needed, and include inherited unloaded points in a full
rewrite. Commit the independent branch before publishing it. Share immutable
media until the last referencing session is gone.

**UI consequences.** Order conflicting jobs by resource, not globally. Keep
the outgoing view and draft until the destination loads and the foreground
flush succeeds. Create a fork last to avoid hidden duplicates. Reconcile
preference changes with the worker's last successful save, including pending
project deletions. A late capture, import, cleanup or note save must still
belong to the selected project, session and revision before affecting its view.
Keep explicit renames over asynchronous naming; naming failure cannot fail
the turn. See [subagents](../subagents.md) and [persistence](../performance.md).
