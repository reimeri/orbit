# 1. Publish committed changes without replacing live state

A conversation can keep streaming while its last snapshot is being saved.
Replacing the conversation with that snapshot on success would lose newer
edits. Publishing a submission before saving it would let the agent act on
a message that might disappear on restart.

Orbit commits a first message and consumes the shared draft together. It
applies the accepted change to the live conversation, not the entire saved
snapshot. A retry of the same submission cannot start a second turn. The
same distinction matters for Settings: a layout autosave must not publish
preferences the user is still editing, and a delayed Save response must not
undo newer edits.

## What can overlap

- A turn can still be saving after its visible activity ends. Cleanup belongs
  to the run that started it, not to whichever run is current when it finishes.
  Steering and child results arriving at that boundary must reach either the
  current turn or the next one.
- [Subagents](../subagents.md) stop and are deleted with their parent,
  including children whose transcripts aren't loaded. Project deletion also
  has to exclude new sessions during discovery. A late load or notification
  must not resurrect a deleted session.
- A [fork](../session-forks.md) is independent. A transcript length alone
  cannot recreate its context: tools can update earlier rows and compaction
  can replace provider history. Forks preserve both histories as of the
  saved pre-prompt boundary. Media can be shared until its last owner is gone.
- Switching away from a conversation is not a restart. Unread command
  results, cell IDs and JS store values can outlive an in-memory transcript.
  A delayed import still belongs to the draft that requested it.

## Concurrency in the current implementation

When nested, locks in [the agent](../../crates/orbit-core/src/agent.rs) follow
this order: library, family lifecycle, session load, persistence, then live
state. Holding live state across I/O blocks UI reads. Waiting for a turn to
finish while holding family admission can deadlock: the finishing task may
need admission itself. The safe sequence is to signal, release, wait and
recheck.

[UI storage jobs](../../crates/orbit-app/src/io_worker.rs) order conflicting
operations without making a blocked session delay unrelated actions. SQLite
still has one writer. [Send and switch traces](../performance.md) distinguish
queue contention from time spent in the database.

A long-running reader can prevent a passive WAL checkpoint from copying
all committed pages back into the database. [The store](../../crates/orbit-core/src/store.rs)
tracks completed checkpoints separately from writes so it can retry even
if no more writes arrive.
