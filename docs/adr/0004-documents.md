# 4. Keep document positions independent of widgets

**Context.** The app mounts only part of a transcript. A reply can grow,
reparse earlier Markdown, or reflow while the user is reading, finding text
or dragging a selection. Neither widget identity nor screen coordinates are
stable document positions.

**Decision.** Project the source without rewriting it. Use logical positions
for document operations and the renderer's actual geometry for interaction.

- `activity`, `message_window`, `chat_selection` and `conversation_find` share
  display order, including row-major table cells, empty fences and image alt
  text in every load state. Tool status follows the running command, not the
  invocation that yielded. Index whole hard lines or Markdown items. Rebuild
  copied text on demand across unmounted ranges. Keep Markdown and TeX source,
  not rendered pixels, in persistence and the clipboard.
- Reuse shared history and completed blocks, not stale offsets. Streaming
  Markdown can change earlier items through reference resolution. Invalidate
  affected selections and search results. A replacement query invalidates old
  navigation immediately. Prefer visible hits, then nearest in transcript
  order, forward on ties. Reveal the matching visual line, not just its block;
  unfold hidden content and confirm after measurement. Losing a match during
  streaming must not take over scrolling.
- Observe actual clamped geometry even when everything fits or total height
  hasn't changed. Measure mounted rows including overscan. Epochs reject stale
  measurements but are not widget keys. Combine outer and inner measurements
  from one redraw using the same previous bounds so only one layer adjusts the
  anchor. Respect floating attachment clearance and pending Find reveals. A
  shrinking transcript, growing composer or clamped prompt jump is **not**
  user intent to follow the tail. Preserve numerical measurements, not inactive
  widget trees. Keep width-defining code lines mounted to avoid horizontal
  scrollbar jumps; fall back to ordinary layout when the mapping is ambiguous.
- Move surviving keyed child trees on reorder and drop unmounted state. Keep
  overlay positions stable in the widget hierarchy so focus and scroll survive.
  Paint, sensors and hit testing use the same animated layout; topmost gets
  first input. Capture the selector's own click but let outside clicks dismiss
  a menu and reach their target. Resolve input against the active draft after
  earlier batched edits. Neither stale questionnaire events nor shortcuts for a
  hidden editor should act on a replacement.

**Text geometry.** Generic paragraph hits lose the hard-line index. Use one
shaped paragraph for paint, links, decorations, hit tests and selection.
Work from original byte offsets, including non-LF separators. A trailing-half
hit can put the caret after the glyph while selecting the glyph's own word.
Keep disjoint visual runs for bidi spans. Divide the entire shaping cluster's
advance among graphemes, retaining float positions and affinity at wraps;
omitted wrap spaces belong at the preceding row end. Re-hit after scrolling
and at release. See [iced-graphics](../../patches/iced-graphics/README.md).

Apply viewport and metrics together before shaping. Estimate offscreen heights,
seek by logical line and fraction, then measure the destination without moving
the caret. An explicit seek cancels pending reveal. Re-resolve bidi direction
on edit; reuse only unchanged prefixes with matching attributes, levels and
word boundaries. Include direction in caches. Prefer the requested fallback
family even at a nearby weight. Move the suffix once on multiline edits.
Replay restores both selection ends and preserves separately edited CR and LF
boundaries. See [cosmic-text](../../patches/cosmic-text/README.md).

**Worker consequences.** Run grammars, dictionary checks, PDF rasterization,
equation preparation and image decoding off the UI thread. Scope spelling to
editor, revision and dictionary. Mask non-prose without shifting bytes; expand
local invalidation to adjoining words. Carry grammar state through skipped
lines without building spans. Coalesce streaming edits without delaying newly
visible stable code. Render requested PDF pages, not entire documents.

Load Markdown images from current rendered items, not stale parser URLs.
Probe orientation and size from the same download, reserving stable layout
across loading, error and retry. Separate network waits from decoder slots.
Previews are ephemeral, not session media. Wait for GPU readiness, not a
timer, before replacing the image transition. If the origin moved, fade in
place. Animate only in the modal and skip expired GIF frames rather than
restarting their delays.
