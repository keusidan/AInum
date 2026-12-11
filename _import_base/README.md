# arce.ai-base

Shared foundational specifications and pure core libraries for ARCE.AI.

## Repository Layout

- `spec/` — Canonical machine-readable JSON specifications and cross-language parity test vectors:
  - `spec/tokens.json` — Light and dark color palette tokens
  - `spec/agents.json` — Built-in agent roles, keywords, and tool allowlists
  - `spec/presets.json` — Built-in OpenAI-compatible provider presets
  - `spec/settings_policy.json` — Chat-editable settings policy, security blocks, and shared defaults
  - `spec/vectors/*.json` — Golden parity test vectors (`redaction`, `hosts_ssrf`, `segmenter`, `plan_graph`, `compaction`, `tool_call_split`, `safe_url`)
- `rust/` (`arce_base`) — Pure Rust foundational crate
- `dart/` (`arce_ai_base`) — Pure Dart foundational package (no Flutter SDK dependency)

## Build & Test

### Rust (`arce_base`)

```bash
cd rust
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

### Dart (`arce_ai_base`)

```bash
cd dart
dart pub get
dart analyze
dart test
```

## License

MIT License. See [LICENSE](LICENSE).
