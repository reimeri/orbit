# 6. Keep desktop integration and packaging explicit

**Context.** A Wayland offer, a notification ID and a rendered frame all have
an owner and a lifetime. Development, headless tests and installed packages
must not silently substitute one another's drivers or environment.

**Decision.** Keep desktop protocols in the app and pinned dependency patches,
not in the agent core. See [development](../development.md) for patch sources
and verification commands.

- Snapshot the Wayland selection, MIME types and primary pipe at paste time.
  Fallback uses the same still-valid offer, never a later selection. Accept
  known formats and local URI lists, not arbitrary protocol tokens or remote
  URLs. Keep dropped offers through transfer completion regardless of the next
  drag. Flush deferred receives explicitly. Bound stalls, not total transfer
  time. Publish an open image file during the user action; readers can finish
  independently after unlink. See [winit](../../patches/winit/README.md).
- Queue paths rather than decoded files. Prepare imports in paste order and
  publish to the owning draft after pending selection/deletion commits. Don't
  replace a new selection with delayed text. Retry failed saves without
  importing again.
- Deliver [notifications](../notifications.md) from live events, not transcript
  replay or coalesced redraws. Pin D-Bus calls and signals to the daemon's
  unique owner and connection order. IDs can be reused before old clicks are
  processed. Associate the activation token with that delivery only; an action
  consumes it. Retry ambiguous expired-ID rejection once and drop superseded
  events rather than replaying delivered notifications.
- Preserve atlas coordinates and submit the old pixel copy before writes can
  reuse slots. Match shader edge rounding to Rust scissor rounding, including
  half-pixel ties. Reserve scrollbar gutters even for fitting content. Keep
  surface rounding off dividers, selection and edge-to-edge panels. Tint icons
  from the enclosing control and apply alpha separately from RGB. Use a single
  snapped rectangle for aligned parts. See [asset provenance](../../crates/orbit-app/src/icons/README.md).
- Offscreen capture runs update, layout and draw without waiting for a Wayland
  frame callback. Cancel at zero size; don't broadcast synthetic display frames
  that could recursively request captures. Serialize GPU preparation through
  readback when clones share resizable targets. Check the client exit and
  rendered-frame confirmation, not just Weston's exit. Isolate GL benchmark
  compositors because terminated clients leave presentation events outstanding.

**Build consequences.** Keep Nix source inputs explicit. Use the same generated
patch links for development, formatting and packaging. Cache both release and
test graphs without shipping test features. Resolve core through the workspace
to preserve feature unification; discard placeholder crates and build examples
that import app code only with the real app. Match hook compiler settings and
refresh restored mtimes alongside vendored sources so Cargo can reuse artifacts.
Keep line tables for backtraces without full GUI debug data. Supply fonts in
the sandbox. Select Lavapipe only for tests; outside NixOS the development
loader may need absolute Mesa hardware paths.

Link the AppImage natively on Ubuntu using upstream CEF, not Nix-patched ELF
files. Strip debug sections but keep English Chromium resources. Limit the
AppArmor user-namespace grant to the admin-installed helper. Don't export a
private loader or command path to agent shells. Stage dictionary files rather
than read-only store directories. Write update metadata in place: rewriting the
ELF could move or drop the appended SquashFS payload. Release the requested
version without inherited build metadata. On retry compare existing downloads
byte for byte and upload only missing assets.
