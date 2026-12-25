# 4. Identify positions in the document

A reply can grow, reflow or leave the viewport while someone selects text or
searches. A widget or a screen coordinate identifies what was visible in one
frame, not the text the reader chose.

Radar uses logical positions for [Find and copy](../chat-activity.md#reading-and-searching)
and the renderer's actual line geometry for pointer input and scrolling.
This lets the app omit offscreen widgets without losing text. It also means
that a change to the displayed text can invalidate a position even if the
underlying entry still exists.

## Cases that distinguish the two

- Streaming a Markdown reference definition can change an earlier paragraph.
  Search hits and selections based on its old text can become invalid.
  Changing the raw-input disclosure on a tool has a similar effect.
- A transcript can contain a table, a wide code block or a folded prompt.
  Revealing a match means bringing the right line and column into view, not
  just scrolling to the top of the message. Copying a range can span content
  that has no widgets at all.
- A resize, a growing composer or a shorter transcript can clamp the scroll
  offset without the user asking to follow new messages. Applying both an
  outer row correction and an inner message correction to the same shift
  can move the reader twice.
- Glyphs and text offsets aren't one-to-one. A ligature can span graphemes,
  a bidirectional selection can have disjoint visual ranges, and the same
  offset can belong to either side of a wrap. The [iced graphics](../../patches/iced-graphics/README.md)
  and [cosmic-text](../../patches/cosmic-text/README.md) notes explain how
  the current renderer handles these cases.

For representative workloads and behavior checks, see [performance diagnostics](../performance.md#rendering).
