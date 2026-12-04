# WO-04 — Integrate SNITCH's file tools into ORA

## Context (verified 2026-09-24; recheck before execution)

Ken explicitly asked that SNITCH be built into ORA if it is not already. The
exposed tools currently include `mcp__ora__snitch_stats` and five separate
`mcp__snitch__*` tools. ORA's `snitch_stats` is a read-only **website analytics**
tool, not an image metadata tool. The inspected ORA release source has only
`snitch_stats` in `/home/wess/ora-release/src/mcp_registry.json` and its
analytics dispatch in `/home/wess/ora-release/src/mcp_tools.rs`. The five file
tools live in SNITCH's `src/mcp.rs`. This is source/tool-surface evidence, not
proof of every installed binary or later ORA branch.

ORA is governed, audited, and fail-closed (`/home/wess/ora-runtime/AGENTS.md`).
The current installed MCP path documented there is
`/home/wess/ora-release/target/release/ora-runtime mcp serve`. ORA's active
checkout had protected/untracked audit state at board creation. The ORA owner
must reconcile its current work order and branch before editing either checkout.

## Steps

1. Recheck `tools/list` on the **installed** ORA MCP and the active ORA source.
   If all five SNITCH capabilities are already governed and auditable through
   ORA, document an end-to-end check and mark this WO **ALREADY INTEGRATED**.
   Do not mistake `snitch_stats` for this integration.
2. If missing, align with the ORA owner and its active work order. Add the five
   capabilities to ORA's governed registry/dispatch with explicit authority:
   inspect, verify, and clean-text are reads; strip and add-credit write new
   local files and require ORA's write authority. Preserve SNITCH's safe output
   paths, refusal to overwrite, source immutability, no-upload behavior, and
   per-run proof limitations. Pass explicit caller identity into ORA's audit
   path; redact sensitive paths and metadata values from routine audit output.
3. Reuse the corrected SNITCH engine or a bounded, verified local SNITCH
   executable through ORA's governed call path. Avoid copying metadata parsers,
   exposing a generic shell escape, or silently forwarding tool calls outside
   ORA audit. Keep `snitch_stats` as the analytics tool; avoid name collisions.
4. Add policy and integration tests for allowed reads, denied writes without
   authority, successful authorized writes, overwrite refusal, partial-scan
   status, APNG proof scope, C2PA trust distinction, error propagation, and
   redacted audit. Check no network upload occurs. Follow ORA's resource gate
   before any model load, slice, render, or required heavy build.
5. Verify source tests, then the actual installed ORA MCP behavior separately.
   Coordinate any release rebuild, installation, service activation, or agent
   configuration change with Ken; record exact versions and which surface was
   tested. Retire the separate SNITCH MCP entry only after ORA parity is proved
   and Ken approves that configuration change.

## Gates

- **ORA ownership:** inspect its governing board, protected state, branch, and
  active agent ownership before touching ORA. A SNITCH board does not authorize
  an ORA edit or release.
- **External/installed actions:** no push, release, service install/restart,
  live activation, or Ken configuration change without his explicit approval.
- **Security:** ORA policy and audit checks must pass before exposing write tools.

## Definition of Done

- [ ] The installed ORA MCP exposes all five SNITCH file capabilities with
  correct read/write authority and audit, or evidence proves they were already
  present and equivalent.
- [ ] Calls through ORA produce the same truthful SNITCH outcomes, with no
  silent metadata upload, source overwrite, or unaudited write route.
- [ ] Denial, success, sensitive-data redaction, and exact installed behavior
  are demonstrated with local fixtures; source-only tests are labeled as such.
- [ ] Any separate SNITCH MCP configuration is resolved only after proven ORA
  parity and approved agent-configuration change.

## Required evidence

- `evidence/wo-04.md`: ORA owner/board/branch snapshot; source and installed
  tool inventory; integration design; test and audit excerpts with paths and
  metadata redacted; install/activation authorization and observed results.
