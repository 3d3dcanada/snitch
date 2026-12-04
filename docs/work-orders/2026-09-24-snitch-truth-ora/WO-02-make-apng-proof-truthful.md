# WO-02 — Make APNG pixel proof truthful

## Context (verified)

The README says every decoded frame is identical after stripping and “the tool
proves it.” `src/strip.rs::pixels_identical` calls `ImageReader::decode()` once
for each file and hashes that returned image. That is a per-image raster check,
not a demonstrated check of every APNG frame. `src/png.rs` preserves `acTL`,
`fcTL`, and `fdAT` as display chunks, which supports animation preservation but
does not make the per-frame claim proven. `src/mcp.rs` currently returns a general
`pixels_identical` boolean and a decoded-pixel proof sentence.

## Steps

1. Choose the narrowest truthful proof. At minimum, correct README, CLI, MCP,
   and code comments so an APNG result says exactly what was checked. If claiming
   every frame, actually decode and compare all frames using the existing image
   dependency where supported; return an unavailable proof rather than a success
   when full verification cannot run.
2. Add a two-frame APNG fixture with different frame contents and a removable
   metadata chunk. Verify the output still contains the animation chunks in the
   expected order and that its visual playback or decoded frames retain both
   frames. Test the actual reported proof scope.
3. Keep the existing strict no-overwrite, atomic-output, and failure behavior;
   no new image dependency merely to justify a broader claim.

## Gates

None for local SNITCH changes. Commit/push needs Ken's explicit request. A
source or fixture check is not a claim of cross-viewer platform acceptance.

## Definition of Done

- [ ] README and every output surface state a proof scope that the code actually
  checks, with APNG called out when relevant.
- [ ] An animated fixture retains its frames and display chunks after strip;
  a failed or unavailable proof cannot be reported as `true`.
- [ ] Relevant tests and the board's SNITCH CI gates pass, and an actual
  CLI/MCP strip of the fixture shows the corrected proof wording/result.

## Required evidence

- `evidence/wo-02.md`: fixture provenance, chunk/frame observations, before/after
  proof text, commands, exit codes, and test summary.
