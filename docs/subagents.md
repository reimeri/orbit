# Async subagents

Radar's built-in subagents are persistent child conversations. Each assignment has
its own run ID; continuing a child retains its conversation but creates a new run.

| Type | Default model | Default effort | Instructions |
| --- | --- | --- | --- |
| `review` | Sol | `medium` | Review changes for actionable issues, with evidence and file/line references |
| `explore` | Luna | `high` | Fast project inspection and precise answers with source references |

Fast is off by default. In **Settings → Models**, each profile has independent
model, effort and Fast controls. Saving affects the next assignment, including
one that resumes an existing child; assignments already running keep their settings.

Both profiles are **read-only by instruction, not by
filesystem isolation**: their shell commands run with the user's privileges.
They share the parent's workspace, but not its transcript, code-mode store,
runtime cells, shell sessions, or usage counters. New children receive project
`AGENTS.md`, profile instructions, and the explicit task briefing. Subagents
cannot delegate.

## Tools

Parent and child conversations have top-level `exec` and `wait` tools. An Astra
profile set to [Persistent](responses-websocket.md#persistent-mode) also gets
its own clock and deadline per assignment. Main conversations have
the file editing tool `apply_patch` and three delegation tools on `tools`;
children have shell tools, `view_image`,
and live web search (`web__run`), but cannot generate images. Children use
their own web conversation identity and profile model; pass source URLs, not
conversation-scoped web reference IDs, between agents.
Delegation calls resolve to native JavaScript objects or arrays. Use their
fields directly, without `JSON.parse`.

```ts
type Status = "running" | "completed" | "failed" | "cancelled" | "interrupted";
type RunInfo = {
  run_id: string, session_id: string, parent_id: string, request_id: string,
  profile: "review" | "explore", title: string, status: Status,
  configuration: { model: string, effort: string, fast: boolean },
  assignment: number, started: number, finished: number | null,
  notified: boolean, attention_acknowledged: boolean
}

spawn_subagent({
  type?: "review" | "explore",
  task: string,
  title?: string,
  session_id?: string
}): Promise<RunInfo>

wait_subagent({
  run_ids: string[],
  timeout_ms?: number
}): Promise<{
  runs: Array<{
    run_id: string, session_id: string, status: Status,
    final_response?: string, error?: string | null
  }>,
  output_file?: string, output_bytes?: number, output_reason?: "budget", notice?: string
}>

list_subagents({}): Promise<RunInfo[]>
```

`spawn_subagent` durably accepts the task before scheduling it and returns a
record including `session_id`, `run_id`, profile, title, assignment number, and
`status: "running"`. The child survives completion/termination of the spawning
JavaScript cell. Await spawning before ending a cell: unawaited JavaScript tool
calls have the same uncertain-outcome rules as other code-mode side effects.

New children require `type`. Supplying `session_id` continues only an
**idle child owned by this parent**. Radar reuses the child's original profile;
if you also supply `type`, it must match.
A busy child is rejected, not queued. A new assignment consumes no parent
history; include all relevant context in the task. Request identity is tied to
the persisted nested tool-call ID, so redispatching the same accepted call cannot
create a duplicate assignment. A newly issued tool call is a new request.

By default, each parent can run **128 subagents simultaneously** across both
profiles. There is no additional app-wide limit. At capacity, Radar rejects
new assignments and tells the agent to wait for a child to finish.

To raise or lower the limit, quit Radar and edit
`$XDG_CONFIG_HOME/radar/settings.json` (normally `~/.config/radar/settings.json`).
Set `max_concurrent_subagents` inside the existing `settings` object to a positive
integer, for example `"max_concurrent_subagents": 32`. Omit the field to use
the default.

`wait_subagent` waits for **any** requested run to become terminal, or until its
timeout. It returns the status of each requested run and terminal results:

```json
{
  "runs": [
    {
      "run_id": "…",
      "session_id": "…",
      "status": "completed",
      "final_response": "The child's final response for this assignment."
    },
    { "run_id": "…", "session_id": "…", "status": "running" }
  ]
}
```

- Default timeout: 10,000 ms; capped at 300,000 ms. Zero polls immediately.
- Large results keep IDs and statuses in `runs`. The complete JSON, including
  final responses and errors, is preserved in a [private output file](code-mode.md#output-and-cancellation).
  Check `output_file` and `output_bytes` before accessing `final_response`.
  The `notice` includes a partial preview only. Use e.g.
  `jq -r '.runs[0].final_response' FILE | sed -n '1,30p'` to inspect a section.
- Results can be retrieved repeatedly, including after continuing the same child
  or restarting Radar. Waits identify assignments by run ID, not by the latest
  activity in a session.
- Only the terminal response's final message text is returned. Commentary,
  intermediate responses, reasoning and tool outputs remain in the child
  transcript, not in the result.
- Successful empty final text is explicitly `"final_response": ""`.
- `failed`, `cancelled`, and `interrupted` runs return `error`, without a partial
  answer presented as final. Runtime wait cancellation does not itself cancel
  the child assignments.
- Unknown run IDs, or IDs owned by another parent, are rejected.

`list_subagents({})` returns this parent's children, each with its latest assignment
and lifecycle status. It does not return final answers or full transcripts.

Example:

```js
const explore = await tools.spawn_subagent({
  type: "explore",
  title: "Trace login refresh",
  task: "Read-only: trace refresh-token persistence. Identify relevant paths and failure handling. Do not change files."
});
text(explore);
// Do independent main-agent work here, or in another cell.
const result = await tools.wait_subagent({run_ids: [explore.run_id]});
text(result.notice ?? result.runs[0]);
```

## Completion, Stop and restart

Completion or failure queues a small durable observation for the parent. A
running parent receives it at a response/tool boundary; an idle parent starts a
turn to acknowledge it and retrieve the result. Notices can coalesce, do not
include the full answer, and are not new user instructions. A parent's natural
completion does not cancel children.

- **Stop parent:** cancel the parent and its children, including retained child
  command sessions. Suppress automatic wake-up until a new user submission.
- **Stop one child:** cancel only that child and inform/wake its parent.
- **Switch session:** no cancellation and no focus stealing on completion.
- **Quit:** cancel all work and save it. Already executed commands are not undone.
- **Restart:** convert unfinished assignments to interrupted. Do not replay
  commands, resume assignments, or start parents for old notices. Retained
  notices are delivered on the parent's next user-initiated turn. If an individual
  assignment record is malformed, startup identifies it in a warning and skips
  it without changing the row. Other assignments and conversations still open.

If a terminal result can't be saved, **keep Radar open**. Radar retains
the result in memory and retries the save before accepting more input for
that parent and on shutdown. This doesn't rerun the assignment or prevent
other parents from continuing.

## UI

Open **Panels → Agents** to inspect running and completed assignments. Pin Agents to keep its running indicator on the right rail.
Spawn rows link to the child and distinguish a successful spawn from the outcome
of the assignment. Select a child to read its transcript or stop it; **Back to
parent** restores the parent's draft and scroll position. Request continuations
through the parent; children have no composer or editable model selector.

Children appear under their parent rather than as independent sidebar
sessions. Their work and failures contribute to the parent's [attention
status](chat-activity.md#session-attention). Deleting the parent deletes
its children and results, not project files. Stop active turns first.

For focused scheduler and recovery tests, run
`cargo test --locked -p radar-core agent::subagents` inside `nix develop`.
