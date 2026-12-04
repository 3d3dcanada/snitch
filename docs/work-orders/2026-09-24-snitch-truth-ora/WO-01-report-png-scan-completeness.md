# WO-01 — Report PNG text scan completeness

## Context (verified)

`src/png.rs` limits a decoded text chunk to 1 MiB, aggregate reported text to
4 MiB, and reported chunks to 256. A chunk that is decoded but shortened has
`truncated: true`. Once the aggregate or count limit is reached, `read_text`
silently skips subsequent text chunks. It also stops at a malformed length and
returns the earlier chunks without a scan-level warning. `src/inspect.rs` derives
`generator_keywords`, `ai`, and `ai_source` from that returned list. Consequently
an inspection with no generator keyword can mean either “none found in the
examined content” or “a later keyword was not examined.” The limits themselves
are necessary to bound memory and output; removing them is not the fix.

## Steps

1. Add a small PNG text scan result that carries chunks plus an explicit
   completeness/status reason. Use it at the shared parser boundary and propagate
   status into `inspect::Report`, CLI output (`src/cli.rs`), and MCP output
   (`src/mcp.rs`). Preserve the existing public shape for ordinary complete files
   where practical; do not silently turn an incomplete scan into `ai: none` with
   a confident “no generator data” claim.
2. Distinguish per-chunk `truncated` from the whole scan stopping at chunk count,
   aggregate text budget, malformed/truncated PNG, or an unreadable PNG. Keep
   resource caps. Decide and document whether malformed text payloads are skipped
   or reported as an incomplete scan.
3. Add focused fixtures for a generator keyword in text chunk 257, the aggregate
   budget, malformed/truncated structure, and an ordinary PNG. Exercise both
   structured report and rendered CLI/MCP language.

## Gates

None for local SNITCH changes. Any commit or push needs Ken's explicit request.
Do not use a real customer image as a test fixture or publish file contents.

## Definition of Done

- [ ] A capped or damaged scan visibly reports that its PNG text findings are
  incomplete; ordinary complete-file JSON remains compatible where practical.
- [ ] A prompt after the cap cannot yield an unqualified “no generator hints”
  statement. C2PA findings retain their separate trust/source classification.
- [ ] Existing output and write-safety behavior and the board's SNITCH CI
  gates pass; one local CLI and MCP inspection each show the new status.

## Required evidence

- `evidence/wo-01.md`: fixture construction, before/after JSON and rendered
  output, commands, exit codes, and CI gate summary.
