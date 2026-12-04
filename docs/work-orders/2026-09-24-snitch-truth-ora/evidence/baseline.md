# Baseline evidence — 2026-09-24

This is a source and tool-surface snapshot, not proof that later fixes or ORA
integration are installed. Refresh it when execution starts.

## SNITCH

- Repo: `/home/wess/snitch`, Rust root, branch
  `docs/snitch-report-truth-2026-09-24`, based on clean `main` at `d4f053e`.
- `src/png.rs:119-121` sets the 1 MiB per-chunk, 4 MiB total, and 256-chunk
  limits; `src/png.rs:227-240` stops collecting later text chunks without a
  report-level flag. `src/png.rs:210-225` stops on malformed structure and
  returns prior findings. `src/inspect.rs:64-77` derives generator hints from
  that limited list. `tests/png_text.rs` covers per-chunk truncation but not a
  late generator keyword after the whole-scan cap.
- `README.md:82-85` claims every frame is proven identical. `src/strip.rs:51-75`
  hashes one image decoded per input; `src/png.rs:17-21` preserves APNG control
  and frame-data chunks. `src/mcp.rs:224-226` reports a general pixel proof.
- `src/mcp.rs:197-203` adds `c2pa_summary` to a full report;
  `src/mcp.rs:473-479` returns full JSON in both text `content` and
  `structuredContent`. Five file tool names are declared at
  `src/mcp.rs:315-401`.
- Prior review: installed `snitch --version` was `snitch 0.2.0`;
  `cargo test --locked` reported 77 passed across 12 suites. This evidence
  predates future implementation and must be rerun after changes.

## ORA

- Current callable tool inventory included `mcp__ora__snitch_stats` and
  `mcp__snitch__snitch_inspect`, `snitch_strip_metadata`, `snitch_add_credit`,
  `snitch_verify_c2pa`, `snitch_clean_text` as separate SNITCH tools.
- `/home/wess/ora-release/src/mcp_registry.json:74` defines `snitch_stats`
  as 3d3d.ca usage counts; `/home/wess/ora-release/src/mcp_tools.rs:484`
  routes it with analytics. A targeted search found no five SNITCH file tool
  names in those active ORA source files.
- `/home/wess/ora-runtime/AGENTS.md:70` identifies the installed ORA MCP path.
  Installed `tools/list` was **not** exercised for this documentation change.
  Confirm it before deciding whether implementation is needed.
