---
name: update-openai-models
description: Check official OpenAI documentation for newer Astra, Sol, Terra, Luna, and API image models, then update Orbit's catalog, reasoning efforts and default image model.
---

# Update the OpenAI model catalog

## Research before editing

1. Use web search and read official OpenAI model pages, reasoning guidance,
   changelog, and (where documented) ChatGPT/Codex availability:
   - https://developers.openai.com/api/docs/models
   - https://developers.openai.com/api/docs/guides/latest-model — read the migration
     guidance for the models being replaced, noting changes that affect Orbit.
   - https://developers.openai.com/api/docs/guides/reasoning
   - https://developers.openai.com/api/docs/changelog
2. Find the newest generally available **Astra**, **Sol**, **Terra**, and **Luna** family
   versions. Do not infer API identifiers or capabilities from marketing names,
   unrelated families, dates, or search snippets. Do not substitute a preview or
   specialist variant without user approval. API availability alone does not
   prove access through Orbit's ChatGPT subscription endpoint.
3. Record exact API IDs, display names, supported `reasoning.effort` values,
   usable input context windows, tool support, and priority-tier limitations.
   Include source URLs and the check date in your report. If authoritative
   information is unavailable or conflicting, ask the user rather than guessing
   or changing a known-working catalog. No live API calls without authorization.

Current capability reference links (refreshed 2026-12-11):

- https://developers.openai.com/api/docs/models/gpt-6.3-astra
- https://developers.openai.com/api/docs/models/gpt-6.2-sol
- https://developers.openai.com/api/docs/models/gpt-6.1-terra
- https://developers.openai.com/api/docs/models/gpt-6-luna
- https://developers.openai.com/codex/models
- https://developers.openai.com/api/docs/guides/fast-mode

## Update the app

- `crates/orbit-core/src/models.rs` is the single fixed catalog. Keep **one current
  entry per family**; replace older family versions rather than accumulating
  old versions or compatibility aliases. Update the family constant’s provider
  ID, not its stable family key or UI name. Keep Sol as the fresh-install default.
  Verify both the fixed effort list and `supports_fast` for the subscription model;
  standard speed is always available. Do not equate Fast with Ultrafast.
- Keep effort lists model-specific. The current catalog has low, medium, high,
  xhigh, max for Astra/Sol; Terra and Luna additionally have none. Do not carry these lists
  forward without checking the replacement models' documentation.
  Astra also offers **Persistent** as a local selection, not a fixed effort.
  Verify [Codex subscription mapping](https://github.com/openai/codex/blob/main/codex-rs/protocol/src/openai_models/reasoning_effort.rs)
  and [Orbit’s clock contract](../../../docs/responses-websocket.md#persistent-mode)
  separately from the public Responses API beta when replacing Astra.
- Preferences belong to **families**, not provider versions. Never discard an
  existing family's saved effort or Fast choice on an upgrade. Only a genuinely
  new family starts at Medium (or a supported effort) with Fast off.
- A saved app default, subagent profile, or session on an older family member
  must resolve to that family's current ID, not to Sol or the app default.
  Sessions keep their own overrides; a manual switch to a different family
  still uses its configured defaults. Keep supported settings independently:
  for unsupported effort use the family default (Medium or the first supported
  effort when repairing the default itself); for unsupported Fast use Standard.
  Fall back to the configured app default only for an unrecognized session family.
- Keep provider requests restricted to current IDs. Check that `saved_model`
  resolves the outgoing provider ID on read, including skipped releases. If
  a provider naming scheme changes, retain the ability to identify its family
  from stored selections without offering retired IDs in the catalog.
- Settings, the default-model dropdown and footer all use the shared catalog.
  Persist reconciled sessions and show the actual destination in the selection
  notice. Never rewrite historical model attribution in usage or completed runs.
- Chat models remain a fixed catalog. Image models have a custom editable ID:
  never replace saved image IDs (including an ID equal to an earlier default).
  Do not read/modify user configuration or credentials during this workflow.
- Check the official Images generation/edit references, model pages and changelog
  for the newest generally available successor to the default API image model
  (currently `gpt-image-2.6-sunburst`). Keep the same family/purpose unless the user
  approves a change; do not infer identifiers or replace it with a preview.
  Update only `DEFAULT_API_MODEL` in `crates/orbit-core/src/image_tools.rs`. That
  constant supplies fresh settings and the explicit Reset button. Saved model
  fields survive unchanged. Verify both generation and editing support, document
  supported quality/GIF restrictions, and do not silently change the selected
  quality or backend. Runtime discovery is out of scope.
- Subscription image defaults (`CODEX_MODEL`) are separate: inspect current public
  Codex sources and subscription availability before changing them. API model
  availability alone is not evidence of subscription access.
- Update model `audio_input` capability flags only from verified documentation.
  All current chat catalog models accept images; only GPT-6.3 Astra accepts native audio. Codex
  voice UI availability is not evidence of direct model audio support.
- `crates/orbit-core/src/provider.rs` uses ChatGPT/Codex Responses. Fast currently
  sends `service_tier: "priority"` and
  `x-codex-routing-hint: model=<id>;tier=priority`. Normal mode omits the body tier
  and sends only `model=<id>` in the hint. Preserve body/header consistency on
  retries and compaction; do not invent additional headers.
- Check each model's default `context_limit` against the [Codex model catalog](https://github.com/openai/codex/blob/main/codex-rs/models-manager/models.json)
  `context_window`, not the advertised maximum. Preserve user overrides by
  family and update [context limits](../../../docs/responses-websocket.md#context-limits).
- Update this skill's reference links, README, and affected tests.

Image references:
- https://developers.openai.com/api/docs/models/gpt-image-2.6-sunburst
- https://developers.openai.com/api/reference/resources/images/methods/generate
- https://developers.openai.com/api/reference/resources/images/methods/edit
- https://developers.openai.com/api/docs/guides/image-generation
- https://developers.openai.com/api/docs/changelog
- https://github.com/openai/codex/tree/main/codex-rs/ext/image-generation

## Verify and report

Use `nix develop --command ...` for tooling. Keep `target/` and existing build
flags. Run focused core/UI tests and `just verify`; run `just smoke-gpu` for UI
changes when a Wayland desktop is available. Cover any changed effort boundary,
preserved family defaults and session overrides across upgrades, unsupported
Fast/effort repair, unknown-family recovery and notices, request
body/header consistency, and preserved custom/saved image IDs versus fresh/reset
image defaults. Update `docs/images.md` and its live acceptance checklist. Avoid redundant catalog snapshot tests.

Report replacements, evidence, checks run, and any unverified subscription
availability. If there are no verified newer models, report that result without
making speculative edits.
