# snitch

Three small command-line tools for image metadata, written in Rust: `snitch` reads it, `no-comment` strips it, `credit` adds yours. A fourth program is the MCP
server. **This repository is public.**

```bash
cargo fmt --check && cargo clippy --all-targets && cargo test
```

- The tools make no network call of any kind. Keep it that way: it is the promise on the first page.
- `legacy/python/` is the original version and the specification. A behaviour change is checked against it.
- Never state more than the file proves. "No C2PA record" does not mean "not AI".
- No personal pictures, names, paths or keys in tests, fixtures or commit messages.
- Publishing to crates.io or tagging a release is the owner's step.
