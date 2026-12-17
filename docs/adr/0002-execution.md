# 2. Preserve effects across transport failures

**Context.** A tool may already have modified the workspace when a socket closes.
An invocation, a JS cell and a process can finish at three different times.
Retrying an entire request or dropping the worker can duplicate or lose work.

**Decision.** Let the agent reconcile completed items and settle effects before
requesting another response.

- A [Responses continuation](../responses-websocket.md) belongs to one live
  socket, not a session ID. Answer pings while idle; transfer exclusive ownership
  on checkout. Compare stable request properties including the developer prefix
  before inheriting them. Slice history before projecting media, fragment large
  messages with backpressure, and recheck the deadline before dispatch. HTTP is
  for the upgrade, not a fallback POST. Preserve rejection diagnostics without
  letting a failed diagnostic read defeat status-based recovery.
- Only a validated completed item can authorize execution. Check the entire
  terminal fallback batch for conflicts before releasing any of it. Checkpoint
  raw calls before effects and execute in model order, never past a missing
  earlier position. On disconnect retain even same-poll completions as recovery
  context, not permission for new effects. Let a running invocation finish and
  persist its outcome before repairing missing results. User Stop still cancels it.
- Treat progress as transcript material, not a final answer, title or checkpoint.
  A refusal can answer the user but cannot name a session. Count generated
  reasoning and tool arguments, not metadata or idle tool time, for throughput.
  Account for successful responses even if subsequent tools fail. Only a new
  user turn or assignment resets the local persistent-work budget.
- Keep provider history separate from the visible transcript. Compact using
  reported usage, not encrypted byte size. Keep a contiguous replayable suffix
  with reasoning and calls paired with outputs, including late notices. Skip
  duplicate cuts and settings-only histories; a clock reminder is not progress.
  Retain family preferences and session overrides but drop incompatible effort
  updates when changing model, not the conversation.
- Serialize OAuth refresh, save and logout. A cancelled caller must not abandon
  a rotating token; concurrent 401s share a refresh. Clear live credentials even
  if disk deletion fails. JWT claims are hints, not identity verification.
  Never retry an uncertain paid image request or switch billing paths; only a
  definite 401 permits one refreshed attempt.

**Consequences for [code mode](../code-mode.md).** Reserve a process slot before
spawn. Keep its leader until inherited pipes close so the process-group ID is
safe to signal. A descendant holding a pipe must not block return of the session
ID. Keep disk writes off async workers. Retain unread bytes and keep the
conversation resident through exit persistence. Unawaited native calls end
with the cell; yielded cells and commands can cross ordinary turn boundaries.
If Stop interrupts delivery of a consumptive read, deliver it as a durable
notification before taking the next request snapshot. Disarm recovery once
promise continuations could observe it. Don't drain output while still emitting.

An inline budget limits presentation, never capture. Redact secrets across
chunk boundaries before either display or spooling. Preserve exact non-UTF-8
bytes too. Publish closed private snapshots with path and byte length, not
live logs. Leave cleanup to the OS. Account for partial writes, retain the
unwritten tail, and commit all buffers in a multimodal read together. For a
non-repeatable result, report preservation failure with the complete data.

**Engine ownership.** Pending reactions can outlive QuickJS's module list.
Release references rather than freeing the definition directly. Rust handles
keep the context alive but borrow its definition; release the additional
owned value from declaring or loading. Evaluation consumes the value.
Exercise malformed bytecode through C under Memcheck, not the Rust API that
requires valid input. Truncating the final byte preserves the header and
reaches post-allocation cleanup on the pinned engine. See the
[QuickJS patch](../../patches/quickjs/README.md).
