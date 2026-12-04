# SNITCH report truth and ORA integration — 2026-09-24

This board records source-checked follow-up work for the **Rust** SNITCH in
`/home/wess/snitch`. It is a future-agent handoff, not a claim that the fixes or ORA
integration are complete. Start with [HANDOFF-2026-09-24.md](HANDOFF-2026-09-24.md).
The older [finish board](../BOARD-SNITCH-FINISH-2026-08-29.md) documents the
Python-era work and Rust transition; its sentence that everything in this repo is
finished does not cover the findings below.

| Work order | Priority | Status | Owner / dependency |
| --- | --- | --- | --- |
| [WO-01](WO-01-report-png-scan-completeness.md): report PNG scan completeness | High | OPEN | SNITCH |
| [WO-02](WO-02-make-apng-proof-truthful.md): make APNG proof truthful | High | OPEN | SNITCH |
| [WO-03](WO-03-evaluate-compact-mcp-inspect.md): evaluate compact MCP inspect | Optional | OPEN, measure first | SNITCH |
| [WO-04](WO-04-integrate-snitch-into-ora.md): integrate SNITCH into ORA | User requested | OPEN, separate ORA owner gate | ORA and SNITCH |

## Execution rules

1. Read this board and the relevant work order before editing. Check branch, status,
   protected files, and concurrent ownership in **both** repos before WO-04.
2. Complete WO-01 and WO-02 in order. WO-03 is conditional on measured agent value.
   WO-04 may be planned alongside them, but integration must use the corrected
   SNITCH behavior and ORA's own active work order and owner.
3. Reproduce each problem with a small fixture; keep the existing memory and output
   safety limits. Preserve honest C2PA provenance: text keywords are untrusted hints,
   and absent or unverified credentials do not prove authenticity.
4. Record commands, exit codes, fixture inventory, before/after output, and decisions
   in `evidence/`. Update the status row only after its DoD is demonstrated.
5. Do not commit, push, install, activate an ORA service, publish, or alter Ken's
   installed agent configuration without explicit authorization for that action.
   Source tests, installed MCP behavior, and user acceptance are separate gates.
6. Keep work focused. No agent fan-out is required for this board. A future ORA
   owner can take WO-04 after checking its separate governance and protected state.

## Baseline

The source observations, paths, and current ORA tool exposure are recorded in
[evidence/baseline.md](evidence/baseline.md). They were checked on 2026-09-24 and
must be refreshed before implementing WO-04. Documentation was written on branch
`docs/snitch-report-truth-2026-09-24`; no implementation or ORA files were changed.

## SNITCH verification commands for code work

Run the repository's CI gates after each implemented SNITCH work order, and save
output with exit codes. A focused regression test can run first, but does not
replace these gates:

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
```

`README.md` documents ExifTool and optional c2patool requirements. Record when
a tool is absent and which C2PA checks therefore could not run. ORA's separate
resource and Cargo gates are in its own `AGENTS.md`; follow those for WO-04.
