# WO-03 — Evaluate compact MCP inspection

## Context (verified)

`src/mcp.rs::snitch_inspect` includes the full raw C2PA report plus
`c2pa_summary`. The MCP response writer serializes the same value as readable
`content` text and as `structuredContent`. A client that includes both in model
context can receive a large duplicate payload; an earlier five-image agent run
observed roughly 13k tokens of SNITCH MCP output. This is an ergonomics finding,
not a correctness or privacy defect. A compact mode may be unnecessary if the
agent host already suppresses one representation.

## Steps

1. Measure raw response bytes and actual client-visible context for one C2PA
   rich image, before changing code. Record whether duplication reaches the
   agent and whether the existing `snitch_verify_c2pa` already satisfies the
   task with less output.
2. If there is a material gap, add one optional summary argument to
   `snitch_inspect`, keeping the default full report and JSON behavior. Reuse
   `inspect::c2pa_summary`; retain file identity, GPS/credit findings, provenance
   source, scan completeness from WO-01, and C2PA integrity/trust separation.
   Do not create a second metadata engine or remove details callers expect.
3. Test full and summary responses and compare measured size. Document when an
   agent should select summary or call the existing verify tool.

## Gates

None for measurement or local code. If the client does not surface duplicate
content materially, record that and close this WO as **DECLINED** with evidence.
Commit/push needs Ken's explicit request.

## Definition of Done

- [ ] A measured decision exists. If implemented, summary mode materially
  reduces client-visible output while default/full behavior remains compatible.
- [ ] The summary cannot hide a partial PNG scan or collapse C2PA presence,
  integrity, and signer trust into one unqualified answer.
- [ ] The board's SNITCH CI gates and a real MCP call pass if code changes.

## Required evidence

- `evidence/wo-03.md`: sample characteristics without publishing private image
  contents, measured bytes/context, decision, and test output if implemented.
