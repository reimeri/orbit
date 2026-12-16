# Images and code-mode media

Orbit's built-in image tools use the calling session's workspace, never the currently
selected UI workspace.

## Attach files to chat

With the chat field focused, press **Ctrl+V** (or **Shift+Insert**) to paste.
You can also drag one or more local files onto a main conversation window.

- **Plain text** pastes into the editor. Pasting a path as text does not open it.
  The editor stays live during transfers; delayed text goes at the current caret
  without replacing a new selection.
- **PNG, JPEG, WebP and GIF images** get a thumbnail and are sent as prepared
  images. The existing per-image limits apply (79 MiB encoded, bounded decoded
  pixels/animation memory). For a GIF the model sees the first frame; the
  original animation remains available locally.
- **Audio recordings** are sent to Astra as [native audio](#native-audio) in addition
  to the file reference. Other models receive just the reference.
- **Videos and other files** show a file-type icon above the filename, centered
  together in the tile. Hover over a shortened filename to see the full name.
  Sent messages show the file-type icon next to the filename and byte count.
  The model receives the name, exact byte size, absolute snapshot path and
  clipboard MIME type when available. No binary data is uploaded as a media
  part, no frames are extracted, and no audio is transcribed. The agent can inspect the file using local tools.
  For example: “Look at the attached recording around 00:08.”
- **Copying files in a file manager** imports the files in order, not the text of
  their paths. Orbit accepts local URI lists (including GNOME copied-file lists).
  Recognized raw clipboard formats (including video, audio, PDF, CSV, archives
  and octet-stream) stream to disk without the image byte limit. Internal
  application tokens and HTML-only offers are not imported as files.
  Only regular files can be imported; remote URIs aren't downloaded.

The attachment strip above the editor shows pending imports. Hover a tile to
remove it with **×**; click an image preview to open the full-size viewer. You
can send attachments without typing a message, or as steering during a run.
If one file fails to import, the others stay in the draft and a waiting send is
cancelled. Imports stay with the draft where they started if you switch sessions.
In an expanded [questionnaire](questionnaires.md), they attach to the current
answer instead. Read-only child conversations cannot accept attachments.

Orbit keeps private snapshots in its configuration directory under `attachments/`.
Moving or deleting the source does not break a draft or sent message. Images are
content-addressed; other files are streamed to individual snapshots in `attachments/files/`.
Removing a tile or deleting a session does not delete snapshots, which may still
be referenced by another draft or fork. There is no automatic orphan collection,
so large video attachments continue to use disk space.

### Native input implementation and acceptance

Orbit uses ordinary Wayland data offers for paste and Copy-only file drops
([winit patch notes](../patches/winit/README.md)). A raw binary paste times out
after ten seconds without input, not after ten seconds of continuous transfer.
The drop destination is selected when Wayland delivers the filenames.

On a Wayland desktop, paste a screenshot, plain text, and a video copied in a
file manager. Drop a mixed selection including a filename with spaces. Check
that order and sizes survive reopening the draft, and that removing or moving
the original video before sending does not break the model's snapshot path.
Smoke fixtures do not exercise transfers from another Wayland client.

## Native audio

With **GPT-6.3 Astra**, drop, paste or [tag](file-tags.md) a WAV, MP3, M4A,
audio-only WebM or Ogg recording and ask about it. For example, “What sound
interrupts the speaker, and when?” Orbit sends the original recording inline,
including any embedded metadata, not a transcription. Switching to Astra also
sends eligible recordings still in the conversation context.

Orbit uses FFmpeg's `ffprobe` to identify audio and exclude video tracks.
Nix supplies it. With the AppImage, install FFmpeg and coreutils (`timeout`) on the host.
If inspection fails, the file stays available as a snapshot; check the attachment tooltip
or transcript for the reason, then correct the problem and reattach the file.
Videos are local file references, not native audio or video inputs.

[Audio limits](https://developers.openai.com/api/docs/guides/audio-understanding#formats-and-limits):
use clips between 25 ms and 20 minutes, within 50 MiB **after** base64 encoding
(including the URL prefix). Orbit checks size and any duration reported by
`ffprobe` before sending. Over-limit files remain complete local snapshots. The service also limits **decoded** audio to 64 MiB across the entire
context, including earlier turns and tool results. If you hit this limit, start
a new chat with fewer or shorter clips. Orbit does not truncate recordings.

## Paste images into project notes

With the Notes editor focused, **Ctrl+V** or **Shift+Insert** pastes an image
into the thumbnail strip below the text. A text-only clipboard still pastes at
the caret. While a slow source is transferring, editing stays live: delayed text
is inserted at the then-current caret in the originating note, without replacing
a newly selected range. Quitting offers to cancel unfinished transfers.
Notes and their images follow the project across conversations and
Orbit-managed worktrees; neither is attached to chat or sent to a model.

Click a thumbnail to open the full-resolution image viewer. **Copy image** puts the original bytes, at their original resolution and in
their original PNG, JPEG, WebP or GIF format, on the native Wayland clipboard.
**Delete image → Confirm** (click the red trash button again) removes that paste's private original
and thumbnail. Escape disarms the confirmation. If a thumbnail or original is
unreadable, Notes shows the storage error and **Retry images** without reloading
your text. Duplicate pastes are independent. Deleting the project also
removes its note images. Deletion does not retract copies already on the
clipboard or pasted into other apps.

Native acceptance: copy a screenshot from another app, paste twice in Notes,
replace the clipboard with text, and use **Copy image** on a thumbnail. Paste
immediately into another image-capable app and verify the full resolution. Delete one of
the two thumbnails, restart Orbit, and copy the remaining one. Also paste plain
text into the middle of a note and verify that the chat draft is unchanged.

## View

```js
image(await tools.view_image({path: "assets/screenshot.png"}));
```

`view_image({path: string})` returns `{image_url: string}`. Both main and child agents
can call it. It accepts local PNG, JPEG, WebP and GIF; paths may be relative or
absolute. Non-regular files (including FIFOs) are rejected without blocking.
There is no `detail` argument: Orbit uses the Codex unified image budget (original
transport detail, at most 6000 pixels per dimension and 10,000 32-pixel patches).
EXIF orientation is applied during preparation. The source file is never modified.
Model images are prepared as PNG; animated GIF model input is a **static first
frame**, explicitly reported to the agent, not an inspection of the animation.

## Generate and edit

```ts
tools.image_gen__imagegen({
  prompt: string,
  output_path: string,
  transparent_background?: boolean,             // false by default
  referenced_image_paths?: string[],              // up to 5 absolute paths
  num_last_images_to_include?: number,            // 1–5
  gif?: {
    frame_count?: number,                        // 2–16, default 9
    frame_duration_ms?: number                   // 20–2000, default 200
  }
}): Promise<{image_url: string; output_hint?: string}>
```

Generation is available only to the **main agent**. The schema follows Codex,
except that Orbit requires `output_path` instead of automatically choosing an
artifact destination. Unknown arguments are rejected.

```js
// @exec: {"yield_time_ms": 120000}
generatedImage(await tools.image_gen__imagegen({
  prompt: "A simple blue compass icon on a transparent background",
  output_path: "assets/compass.png",
  transparent_background: true
}));
```

- Omit both reference mechanisms to generate a new image. Supply references to edit.
- Explicit `referenced_image_paths` are absolute, following Codex's contract.
- Alternatively, use `num_last_images_to_include` for images actually emitted to
  the model in this session's current history. They are selected newest-first,
  then sent oldest-first. Nested UI previews and child-session images do not count.
  Complete/yield the emitting cell before selecting those images in another call.
  Compaction can remove images from current context; use their saved paths if so.
- Never provide both mechanisms. Too few available images is an actionable error.
- For GIF editing, inspect extracted frames and create a regular-grid spritesheet.
  Reference the spritesheet and supply `gif`; direct GIF references are rejected,
  including GIFs selected through recent history.
- Omit `gif` for PNG output, or supply `gif: {}` for the default animation.
- Do not print full results with `text` or `notify`: they contain base64. Use
  `generatedImage(result)`, which emits the image and the saved-path hint.

### Files and recovery

`output_path` must have `.png` without `gif`, or `.gif` with it. Relative paths
resolve against the calling workspace; absolute paths are allowed. The parent
must already exist and pass a write preflight. Existing files and symlinks,
including dangling symlinks, are **never overwritten**. Orbit checks the resolved
parent: it must not be in the config root’s `media/` (session cleanup) or
`note-images/` (note or project cleanup). This also rejects symlinks into either
directory. Other config paths, including managed worktrees, follow the normal
destination rules.

Orbit stages the complete file alongside its destination and publishes it with
Linux `renameat2(RENAME_NOREPLACE)`. A competing destination writer wins
without being overwritten. Files are caller-owned:
session deletion never removes them. A crash can leave an uncommitted
`.orbit-image-*.tmp` in the destination directory.

Invalid arguments explain what to correct and are rejected before requests.
Generation can consume usage even if cancelled or if a connection fails. Orbit
never automatically retries uncertain image requests, HTTP 429/5xx, or API 401.
Only a definite Codex 401 gets one synchronized OAuth refresh/retry. There are
no redirects, model/quality downgrades, format fallbacks, or billing switches.

After receiving valid image bytes, Orbit saves a private recovery snapshot before
publishing the caller file. If publication fails or cancellation is observed before
publication, the error identifies those bytes: copy them to a new destination,
**do not regenerate**. Malformed/unexpected returned image bytes are preserved
under `/tmp` when possible, with a complete-data fallback if preservation fails.
A successful publication is never undone because of a later persistence failure.
Publication and logical session deletion share a lifecycle lease. If deletion wins,
received bytes are preserved outside the deleted session directory; the recovery
path therefore remains usable. Successful tool return data is built from the
received bytes, not by rereading a concurrently deletable preview.
Restart marks unfinished calls interrupted; it never replays a generation request.

## Settings and credentials

**Settings → Images**:

- Codex subscription (default): ChatGPT OAuth. The pinned public Codex image
  backend model is `gpt-image-2`; this is independent of the API model field.
- OpenAI API: official `/v1/images/generations` and `/v1/images/edits`, using the
  privately saved API key. API billing is separate from ChatGPT subscription usage.
- API model ID: one editable ID for generation and editing, initially
  `gpt-image-2.6-sunburst`. Reset explicitly adopts the current built-in default.
- Shared quality: `auto` (default), `low`, `medium`, `high`, `xhigh`, `max`.
  Orbit sends the selected quality unchanged. The [API image generation
  guide](https://developers.openai.com/api/docs/guides/image-generation) lists
  all six for GPT-Image-2.6 Sunburst, but only up to `high` for `gpt-image-2`.
  Sunburst can generate a GIF from text or use still images as edit references;
  frame dimensions and count must fit its pixel budget.
  API GIF output requires access to the model’s GIF preview and does not
  support streaming, partial images, masks, or custom compression. API support
  does not establish Codex subscription access.
- Size is automatic. Save applies settings; Cancel discards staged image changes.
  Each image call snapshots the saved settings; changing settings does not mutate
  a request already underway.

**Settings → Account** has a masked API-key field. Once a key is saved, use the
trash icon beside **Save key** to remove it.
Credentials are in private `image-api-key.json` alongside the application's
existing OAuth storage, not in `settings.json`, transcripts or model prompts.
There is no environment override. OAuth sign-out does not remove the API key.
Private files use mode 0600 and the application storage root uses mode 0700.

The model-update skill maintains `image_tools::DEFAULT_API_MODEL` from official
documentation. Updating that constant does **not** replace saved IDs, including
IDs that once matched the default. Subscription defaults must be checked against
Codex separately, not inferred from public API availability.

## Helpers, persistence and UI

- `image(url | {image_url} | ImageContent)` emits an image.
- `audio(url | {audio_url} | AudioContent | {path})` emits audio for a capable chat model.
  `audio({path: "sounds/intro.ogg"})` accepts absolute or workspace-relative paths
  and snapshots the recording without passing base64 through JavaScript.
  Clips that fail inspection are preserved and the helper reports an error.
- `content(block | iterable)` emits MCP text, image, audio, resource and resource-link
  blocks in order. Invalid blocks fail without discarding preceding emissions;
  encrypted MCP text is not accepted by this helper.
- `generatedImage({image_url, output_hint?})` emits image then optional hint.

Media URLs must be inline base64 data URLs, not HTTP(S) URLs or bare paths.
`text`, `notify`, and existing text tools keep their text contracts.

All four chat models accept images. With **GPT-6.3 Astra**, `audio()` sends a
recording as native audio. Use WAV, MP3, M4A, WebM, or Ogg with its matching
MIME type; wrap raw PCM in WAV so the sample rate travels with the recording.
The [inline audio limit](https://developers.openai.com/api/docs/guides/audio-understanding#formats-and-limits)
is 50 MiB including the data URL prefix and base64 encoding.
With Sol, Terra, or Luna the helper preserves the artifact and reports a
capability error rather than emitting unsupported audio.
If you switch away from Astra after emitting a clip, subsequent requests carry
the saved path instead of audio. The original remains available if you switch back.
[Audio attachments](#native-audio) use the same model-dependent behavior.

JavaScript sees Codex-shaped result objects. Rust, SQLite and UI snapshots use
ordered typed text/media parts and private file references, not repeated base64
strings. Provider projection materializes bytes at the request boundary. Text
budgets still preserve complete oversize output under `/tmp`; they never stringify
or discard image/audio parts. Yields consume emitted content once. Compaction changes the provider context,
not the transcript or its media references.

Private originals, prepared images and thumbnails live in `media/<session-id>/`
under the existing **orbit storage root**. They survive restart and source-file
changes. Deletion releases media only when no session (including a fork)
still references it; compaction and transcript eviction do not remove media.
Failed cleanup after a committed deletion is reported without recreating the session.

Click a thumbnail to view the image at natural size, scaled down if needed
to fit the window. Hover for the path, resolution and byte size. Use Play/Pause
for GIFs; click the image or backdrop, or press Escape, to close. The viewer
and file preview use the same GIF playback clock. Both keep the current frame
visible while preparing the next, then wait for its deadline. Late uploads get
their full display time; after a UI stall, playback skips missed frames.
Pausing cancels the pending frame. Closing cancels decoding and playback.
Decoding runs on workers,
with at most two UI decoders. Recently viewed decoded thumbnails can be reused
when scrolling back, without rereading the saved thumbnail file.

Resource policy: 79 MiB per media input, 10,240,000 decoded image pixels,
512 GIF frames / 256 MiB cumulative decoded animation data, 256 MiB JS heap,
16 MiB serializable store and 64 media emissions between yields. Two image-tool
calls can be active globally; waiting acquisition is cancellable. Image preparation
is serialized to bound decoded allocations. These are explicit Orbit resource
limits, not promises about every backend's acceptance limits.

## Markdown images in chat

Chat renders standard Markdown images such as:

```md
![Screenshot](assets/screenshot.png "Click to inspect")
![Diagram](assets/diagram.svg)
![Local image](file:///home/me/Pictures/example.png)
![Remote image](https://example.com/image.webp)
```

Relative paths resolve against the **displayed conversation's workspace**, including
child conversations, not the process working directory or another selected project.
Absolute paths and local `file://` URLs are also supported. URL-encode spaces and
special characters in destinations, or use Markdown angle-bracket destinations for
paths with spaces. PNG, JPEG, WebP and GIF share the existing image validation limits.
Self-contained UTF-8 SVGs render as static images, both inline and in the viewer.
Orbit does not run SVG scripts or load external images referenced by the SVG.
Data URLs and other source schemes are not supported.

HTTP(S) images load **automatically** when their message is mounted in the chat.
This contacts the image host (including any tracking URL in the Markdown); Orbit
sends no account credentials or browser cookies. Downloads have a 30-second timeout,
at most five redirects and the same 79 MiB input limit, including responses without a
Content-Length header. Embedded URL credentials and non-HTTP(S) redirects are rejected.

Previews fit the chat column and show the image's alt text beneath them. The optional
title appears on hover. Click a preview for the same natural-size viewer and
GIF Play/Pause control. Chat previews themselves remain static.
Loading previews are rectangles sized from image metadata, including EXIF rotation,
before pixel decoding starts. The rectangle, loaded preview and error/retry state
share the same aspect-ratio layout, so decoding completion does not move the chat.
Metadata is probed during source loading where the format permits it. A bounded
in-memory cache remembers the last 256 resolved sources' dimensions across scrolling
and session switches. On the first load
(or after that cache is evicted/restarted), a neutral rectangle can resize once the
previously unknown dimensions arrive. Changed source dimensions can also resize it.
Loading and error states preserve the alt text. Click a failed image rectangle to
retry; hover it for the full error details (even for very thin images).
Ordinary links to image files remain links, not embedded previews.

Markdown images are **not saved with the conversation** and are not added to model
context as media. Only their Markdown source text is persisted. When a message leaves the mounted transcript, pending loads are
cancelled. Successfully loaded previews can be reused immediately on scroll-back,
including their original bytes for the viewer. This offscreen cache is shared with
decoded tool/attachment thumbnails, retains up to 64 MiB and 256 entries, and
evicts the least recently viewed entries first. Failures are not cached offscreen.
Switching sessions clears offscreen Markdown previews, not saved-media thumbnails.
When a later occurrence of the same image destination comes into view, Orbit reloads
the source once and uses the new preview for every occurrence, including earlier
messages. Scrolling back to an earlier link does not restore the old image.
Orbit does not watch the source for changes between loads. An already open
modal can finish using its loaded bytes. Two source loads and two shared decoders may run concurrently;
the retained Markdown cache is capped at 256 MiB across visible messages. If that
limit is reached, use fewer/smaller images or scroll other image messages out of view
and retry. Images never create files in session media storage.

## Reference provenance and live acceptance

Public OpenAI Codex source, Apache-2.0, checked at commit
`b1573f102413e96a6481087922bf425231222dee`:

- `ext/image-generation/src/tool.rs`, `imagegen_description.md`, `imagegen_gif_description.md`
- `core/src/tools/handlers/view_image.rs`, `view_image_spec.rs`, `core/src/image_preparation.rs`
- `code-mode-runtime/src/runtime/{content.js,value.rs,audio.rs}`
- `protocol/src/models/mcp_content.rs`, `codex-api/src/images.rs`

Repository: <https://github.com/openai/codex>. Orbit independently implements the
contracts in Rust/QuickJS, not Codex/V8 or its extension/attachment machinery.
Image preparation shares its budget and validation approach, not byte-identical
encoding. Metadata is not retained in prepared PNGs; originals remain unchanged.

API references: [generate](https://developers.openai.com/api/reference/resources/images/methods/generate)
and [edit](https://developers.openai.com/api/reference/resources/images/methods/edit).

Automated tests use local fixtures, never user credentials. The following live
acceptance checks consume account usage and must be authorized separately:

1. Codex sign-in: generate a PNG, edit it with an absolute reference, inspect both.
2. API key + explicit API selection: generate/edit with the configured model;
   verify separate billing and requested model/quality in the result hint.
3. Generate a 2-frame GIF if the account has access; verify animation and pause in
   the modal. If unavailable, confirm an explicit backend error with no fallback.
4. Try an invalid format, reference combination and existing destination: confirm
   actionable errors and no remote request.
5. Restart; move/delete the caller image. Open the saved tool thumbnail/modal.
6. Switch sessions and inspect a child image. Confirm children cannot call imagegen.
7. In an Astra session, attach a known WAV clip, tag a second recording and
   ask about their contents. Try `audio({path: "clip.wav"})` in code mode.
   Switch to Sol and continue with a text prompt; the earlier clip should be a path reference. Emit the clip again on Sol and
   verify the capability error identifies the saved artifact.
8. Cancel a slow generation: confirm the uncertainty/recovery message; inspect the
   destination and recovery artifacts before choosing whether to repeat anything.

Public Codex source and HTTP fixtures do not establish live subscription model
entitlement or availability. GIF is backend/account-dependent; unsupported quality
combinations are also expected service errors, not reasons for implicit fallback.
