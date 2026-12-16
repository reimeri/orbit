# Questionnaires

Use `tools.ask_user_async` in the main conversation when a decision needs user input.
Never assume an answer. Work only on tasks independent of the decision; if nothing
can proceed without the answer, end the turn. Submission resumes the conversation.
Review and Explore cannot post questionnaires.

```js
text(await tools.ask_user_async({
  questions: [{id: "audience", question: "Who will read the report?", kind: "text"}]
}));
```

The tool returns the JSON string `{"accepted":true}` once the request is saved.
This is a receipt, not the user's answer. There is nothing to poll or collect.
The **Question** panel shows requests in posting order.

The request belongs to the conversation. Finishing or stopping a turn, switching
sessions, or restarting Orbit does not dismiss it. Restoring it does not start
a turn or replay a notification. Partially edited answers and undo history are
in-memory UI drafts, not saved answers.

- **Submit** sends one user message with the request ID, question IDs and prompts,
  and complete answers in order. It steers a running agent at the next response
  boundary, or starts a new turn if the agent has finished or stopped. In chat,
  each prompt and answer has its own row, with a muted question bubble for the
  prompt and a checked bubble for the answer. The prompt takes one line; hover
  over a shortened prompt to see the full question. Answers wrap without truncation.
  Find and copy use that text; the IDs are only included in the agent message.
- **Esc** dismisses the current request, even when collapsed, without sending a
  message or starting or stopping agent work. Menus, dialogs, search and side
  panels handle Esc first.
- Submitting or dismissing leaves the ordinary composer draft alone. Answer text is literal, not composer file tags or skill mentions. Attachments follow
  their corresponding answer in both chat and the agent message. If saving fails, the
  panel retains the draft for retry; a committed reply cannot be sent twice.

## Validation and limits

- 1–24 questions with unique, nonblank IDs of at most 128 UTF-8 bytes.
- Nonblank question text; `kind` is `select` or `text`.
- Select questions require 1–20 nonblank string options. The UI always provides
  a custom answer field; agents must not include it in `options`.
- Text questions ignore `options`. Unknown request/question fields are rejected.
- The complete serialized request is limited to **1 MiB**, checked before parsing.
- Answers must contain non-whitespace text. Otherwise their contents are preserved,
  including leading/trailing whitespace and multiline text.
- Answers have no questionnaire-specific byte or line cap.

## UI behavior

The non-modal **Question** panel replaces the composer. Chat,
selection/copy, sidebar navigation, search and settings remain available. Sessions
with pending questions appear under **Needs attention**, ahead of Working.

- Paste a screenshot or files, or drop one or more local files onto the expanded questionnaire.
  The attachment strip above the panel shows only the current answer’s attachments. Click a
  thumbnail to open it or its × to remove it. Switching options keeps the attachments.
  Files are passed as local references, just like in chat. Attachments are supporting material: each question still needs text or a selected option.
  You can move between answered questions while imports finish, but cannot submit
  until they finish. A drop belongs to the answer on screen when Wayland delivers the
  filenames, not when you release the mouse. If the drag source is slow, wait for the
  attachment tiles before switching questions or submitting. Like answer text,
  unsubmitted attachments are not restored on restart.
- The header shows progress and previous/next arrows. Moving forward requires a
  valid answer; only the footer’s final **Submit** sends the questionnaire.
- No option is selected initially. Click the inline editor or pencil to use a custom
  answer; selecting a numbered option leaves the custom draft intact. Blank
  custom text disables Next/Submit.
- Each predefined option has **Edit**. Edit/E seeds Custom answer with the option
  text and puts the caret at the end, without changing the original option or
  advancing. A different nonempty custom draft requires **Keep draft / Replace**,
  defaulting to Keep draft. Typing during this confirmation does not edit the draft.
- The header collapse/resume control hides the body and footer, retaining the
  current question, answers, and replacement confirmation.
- Each answer keeps its own in-memory text edit history across question navigation,
  collapse, and session switches. Undoing **Edit** or **Replace** restores the prior
  custom text (empty if there was none), not the selected preset. History goes
  away with the questionnaire; undo cannot retract a submission.
- Switching sessions preserves questionnaire drafts and the ordinary composer draft.
- Long prompts/options scroll in a bounded body. Hover **Question** for keyboard hints.
  The editor grows with multiline text, then follows the caret as you type.
- Text and custom answers use the composer’s [spell check](spellcheck.md).
  Right-click an underlined word for suggestions. Choosing a suggestion edits
  only that answer and can be undone with Ctrl+Z.

While the expanded panel is focused:

| Keys | Action |
| --- | --- |
| Up/Down, 1–9, 0 for option 10 | Select an option |
| E | Edit selected predefined option |
| Enter / Tab | Next or Submit |
| Shift+Tab | Back |
| Shift+Enter | Newline in text |
| Ctrl+Z / Ctrl+Y | Undo / redo a text edit in the focused answer editor |
| Ctrl+Backspace / Ctrl+W | Delete previous word, or selected text |

Within text, letters, digits and arrows edit the answer. Text uses the same iced
editor and logical Unicode word-deletion implementation as the composer, including
selection/copy/cut/paste, word movement, Home/End, Shift selection and mouse selection.
In replacement confirmation, Tab or Left/Right switches actions; Enter activates.
Answer-editing and navigation shortcuts stop when focus moves outside the panel or it is collapsed.

For local validation and UI tests, run `just test questionnaire` inside
`nix develop`.
