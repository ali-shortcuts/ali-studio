# Wave 21 — OPS-SECURITY research: agent ops/security tools

Date: 2026-12-25. Lane: OPS-SECURITY. Output crate: `crates/agent-ext-ops/`.
Method: public web research at concept level only. **Clean-room**: no code,
rule sets, or fixtures copied from any tool below; all matchers, parsers and
scoring logic in the crate are original hand-written Rust. Defensive only —
no exploit, no live credential verification, no network calls.

## Licence map (why clean-room matters)

| Tool | Role | Licence (per public sources checked 2026-12-25) | What we took |
|---|---|---|---|
| Gitleaks | Secret scanning (git/files/stdin), regex + entropy, SARIF/JSON, baseline, pre-commit | MIT (core); the GitHub Action has separate terms | Concept: prefix rules + entropy gate + baseline suppression + redacted reports |
| Trivy (Aqua) | SCA, IaC misconfig, secrets, licence classification, SBOM; images/fs/repos/k8s | Apache-2.0 | Concept: licence classes (permissive/reciprocal/forbidden-style gate), one inventory → SBOM |
| OSV-Scanner / Syft / Grype | Vuln matching / SBOM generation | Apache-2.0 | Concept: purl as join key; inventory separate from vuln matching |
| Semgrep CE | Pattern/taint SAST, readable YAML rules | Engine LGPL-2.1; **registry rules under Semgrep Rules License v1.0 (not OSI)**; Pro features commercial | Concept only: readable named rules with severity. **No rules copied** — copying registry rules would breach their licence |
| Opengrep | Semgrep fork, cross-file taint | LGPL-2.1 | Noted as alternative; nothing taken |
| TruffleHog | Secret scanning + live verification | AGPL-3.0 | Explicitly **not** modelled: live verification = calling providers with found credentials; excluded by design |
| CodeQL | Semantic SAST | GitHub terms (OSI code / GHAS) | Noted; nothing taken |
| CycloneDX / SPDX | SBOM formats | ECMA-424 (1.6/1.7) / ISO-IEC 5962 (SPDX 2.3, 3.0) | Emit honestly-labelled JSON *subsets* (components/purl/licences; packages/relationships) |
| MCP servers (eval/sandbox/broker examples) | JSON-RPC tools, capability brokers, pre-action allow/ask/deny, rule-of-two, sandboxed eval with anti-reward-hacking gates, JSONL trajectories | Various; treated as untrusted descriptions | Concepts: `ops.*` tool descriptors, deny-by-default policy, hard gates ⇒ reward 0.0, hash-chained trajectory |

Supply-chain caution found during research: a March 2026 compromise of
Trivy release/action tags was reported by multiple sources — reinforces
pinning + checksum verification for any external scanner, and preferring
native in-tree primitives for the agent's own checks.

## Design decisions in `agent-ext-ops`

1. **Secret scan** (`secret_scan`): known-prefix rules (AWS, GitHub,
   Slack, OpenAI-style, Google API key, private-key headers), JWT shape,
   generic `key = value` assignment gated by Shannon entropy (default
   ≥ 4.5, len ≥ 20), placeholder suppression, fingerprint allowlist +
   baseline, always-redacted findings, SARIF-2.1.0-shaped subset.
   Limits (honest): pattern+entropy cannot prove a finding is a live
   credential, and custom formats will be missed — same limit the
   established tools document.
2. **Dependency inventory** (`inventory`): hand parsers for Cargo.toml
   subset, package.json, requirements.txt, go.mod; purl generation;
   licence classification (permissive / weak / strong copyleft /
   unknown) + allowlist gate; CycloneDX-1.6-shaped and SPDX-2.3-shaped
   subsets. No vulnerability DB, no advisory fetching — inventory only.
3. **Eval scoring** (`eval_score`): weighted axes (default 5-axis,
   correctness-heavy), hard gates (test tampering, secret leak, sandbox
   violation, reward hacking) forcing terminal reward 0.0, pass
   threshold, mean/median/pass-rate aggregate. Deterministic, offline.
4. **Sandbox policy** (`sandbox_policy`): deny-by-default
   allow/ask/deny for read/write (lexical path normalisation, traversal
   denied), commands (denylist, allowlist, shell-metachar ⇒ ask),
   network (exact/`*.` host allowlist, non-standard port ⇒ ask), env
   (secret-like names denied), plus rule-of-two session check
   (untrusted input + sensitive access + external effects needs a
   human grant). Checker only — executes nothing, so it can sit in
   front of any executor/MCP broker.
5. **Trajectory replay** (`trajectory`): FNV-1a hash-chained JSONL
   steps, secret redaction on record, chain verification (tamper ⇒
   first broken seq), deterministic replay diff. Note: FNV-1a is a
   fingerprint, not a cryptographic hash — tamper-evidence here is
   against accidental/naive edits, not a determined attacker; upgrade
   path is a real SHA-256 if a dependency is later approved.
6. **MCP descriptors** (`mcp_tools`): `tools/list`-shaped `ops.*`
   descriptors; transport/dispatch stays in `kernel-bridge`.

## Not done / next steps

- No git-history scanning, no container/IaC scanning, no SAST engine,
  no vuln matching (needs an advisory source + update policy).
- SBOM/SARIF outputs are subsets, not schema-validated full documents.
- Wiring into Ali Studio UI / kernel-bridge dispatch is integration
  work for the coordinator; this lane delivers the crate + tests only.
