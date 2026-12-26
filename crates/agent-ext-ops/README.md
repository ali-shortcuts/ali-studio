# agent-ext-ops

Wave 21 OPS-SECURITY lane. Clean-room, licence-aware, defensive-only
native Rust agent ops/security primitives (pure Rust, synchronous,
offline; only `serde`/`serde_json`).

- `secret_scan` — known-prefix + generic-assignment + Shannon-entropy
  secret detection, redacted findings, baseline/allowlist suppression,
  SARIF-shaped subset. No live credential verification.
- `inventory` — Cargo/npm/PyPI/Go manifest parsing, licence
  classification + policy gate, CycloneDX/SPDX-shaped JSON subsets.
  Inventory only; no vulnerability database.
- `eval_score` — weighted rubric, anti-reward-hacking hard gates
  (tamper/leak/violation ⇒ terminal reward 0.0), aggregate stats.
- `sandbox_policy` — deny-by-default allow/ask/deny checker for file,
  command, network, env actions + rule-of-two session check. Decides
  only; executes nothing.
- `trajectory` — hash-chained JSONL recording with secret redaction,
  chain verification, deterministic replay diff.
- `mcp_tools` — MCP `tools/list`-shaped `ops.*` descriptors.

Research and licence notes: `docs/research-wave21/ops-tools.md`.
