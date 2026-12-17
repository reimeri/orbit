# 3. Separate discovery from user data

**Context.** Files can change between a search, a click and a save. Git status
can hide files. Neither a cache hit nor a clean status grants ownership.

**Decision.** Use cancellable workers for discovery. Resolve explicit user
input independently and capture immutable content at submission.

- In `file_index`, Git supplies files, including tracked files under ignored
  directories. The walker supplies directories and handles non-Git workspaces.
  Keep the index's own cache out of results even through aliases. Watch empty
  directories too. Compare directory identity and change time with discovery
  start, and probe external Git/ignore policy, including absent files. Reattach
  replaced directories; rebuild on inconclusive probes. Cancellation includes
  sorting and Git descendants holding pipes open.
- [File tags](../file-tags.md) and [skills](../skills.md) share quoting.
  Parse Markdown across lines so code samples, links and quoted markers don't
  become accidental references. Check the whole tag, not just ranked prefix
  results. Don't send on Enter while verification is pending. Preserve symlink
  aliases and relative paths; a nonblocking open avoids hanging on FIFOs.
  Inaccessible paths remain literal. Prefer the nearest project skill without
  crossing an unknown repository boundary. Ambiguous shorthand is not a match.
  Capture explicit skill bodies as submission content, not developer policy.
- Keep media bytes out of SQLite and text budgets. Publish complete snapshots
  only; serialize expensive imports and validate every animation frame. Check
  WebP RIFF bounds before the EXIF reader can allocate from an unverified length.
  Honor orientation and re-encode pixels without private metadata for transmission.
  Materialize media at the provider boundary. Image tools may use images already
  emitted in the current response. Keep an independent recoverable result before
  publishing to the requested path atomically without overwriting it. Session
  deletion and publication share a lease. See [images](../images.md).

**Git consequences.** In `orbit-app/git`, clear inherited repository overrides
and let Git determine membership, effective attributes and line counts. An
unborn branch compares against Git's empty tree without assuming a hash format.
Use NUL-delimited paths, via stdin for large sets. A staged deletion and its
untracked replacement both contribute; handle file/directory replacements
without counting descendants twice. Distinguish a non-repository from a Git error.

Raw diff IDs alone miss successive unstaged edits. Check device, inode, size
and timestamps including ctime, the staged blob for automatic conversions,
and effective attributes. Skip caching external filter results. Check membership
and file versions again after reading; don't cache partial scans. Refresh
periodically. Keep sidebar ref reads independent of expensive changes scans.

**Worktrees.** Revalidate a live Git root before acting. Reserve a fresh branch
atomically before checkout so filter failures aren't treated as name collisions.
Never adopt an existing directory or undo a partial checkout recursively.
Release only Orbit's empty reservation. Check ignored and status-hidden files
before removal. An oldest reflog entry dates a checkout only if it records
creation; read only that entry when possible and let Git handle reftable.
