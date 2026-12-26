# Changelog

All notable changes to **unified** are recorded here.

Version numbers are always exactly **two numbers** (for example
**v0.1**) on every user-visible surface — program, installer, docs, and
this changelog. Three-number forms are never used.

## v0.1 — 2026-12-26

First public version. Final snapshot includes the wave-21 live Linux
proof, four native agent tool crates (code, web, data, ops), and the
complete bug-hunt fix series through cycle 53 plus the remaining-items
sweep. Workspace tests: **5,037 passing, 0 failures, 14 ignored**.
Real Windows, signed-in websites, real Telegram, and a real provider
key remain unproven; the original tools must not be deleted yet.

### Added

- **One native Rust binary** merging the earlier projects natively:
  gateway, orchestration, website models, media studio, news, scanner,
  Telegram, skills, agent brain, and a shared bug monitor.
- 🌐 **Gateway** — OpenAI- and Anthropic-compatible ingress, provider
  routing with failover and circuit breaker, incremental SSE streaming,
  HTTPS, per-install admin token, usage ledger (never prompt text).
  Upstream kinds: OpenAI-compatible, Anthropic, Ollama, Gemini, and
  Azure OpenAI, Bedrock, and Vertex.
- 🧠 **Orchestration** — task DAG, bounded agent pool, multi-layer
  verifier, provenance memory, checkpoint/resume, composed mission
  runner.
- 🖥️ **Website models** — native CDP driver, one browser with one tab
  per site and a persistent profile; unmapped and login-gated sites fail
  closed; site refusals are reported precisely and never resent.
- 🎬 **Media studio** — native templates, render presets, caption
  styles, probe/ops, quality checks, and recipes; engine-driven work
  (for example FFmpeg) is labelled as such.
- 📰 **News** — RSS/Atom and OPML parsing, deduplication, language
  classification, province detection, feed discovery, SSRF guards.
- 📡 **Scanner** — **99 checks** across DNS, TCP, HTTP, TLS, email
  authentication, and ports, with labelled fixtures.
- ✈️ **Telegram** — lawful Bot-API-only section: analytics, automation
  dry-run, anti-scam review queue, evidence-based Reporting Center.
- 🧩 **Skills** — **12,233 skills** in the registry, **all 12,233
  native** Rust, descriptor-only 0 (462 hand-written incl. 202
  converted + 11,771 templated variants).
- 🤖 **Agent brain** — native parametric router/planner trained in pure
  Rust on in-project synthetic data, no external model embedded;
  **405,098 parameters**, **0.9766** section accuracy on the frozen
  synthetic held-out v10 set (n = 640).
- 🩺 **Bug monitor** — one `bugs.jsonl` for every section with
  **66 capabilities**: redaction, issue grouping, audit verdicts,
  metrics, and alerts.
- 🖥️ **Embedded English web UI** — console, web chat, video studio,
  skills, and monitor screens served by the binary itself.
- 📦 **Packaging** — Linux tarball with install/uninstall scripts and a
  Windows per-user setup; uninstall removes everything the tool created.
- ✅ **4,437 workspace tests passing, 0 failures, 14 ignored** at the
  wave 19 snapshot (15 packages, sequential `-j1`), plus an
  English-only gate over shipped surfaces.
- 📡 **Scanner suite** — clean-room discovery/TCP/UDP/service/HTTP/
  TLS/DNS/subdomain/template suite with an IANA registry (144 assigned
  IP protocols, 425 services) and one JSON schema; raw protocols are
  permission-required and fail closed, never faked.
- 🧑‍🤝‍🧑 **Specialist agents + section options** — 24-specialist roster
  over the agent core, and typed option registries per section
  (registry-only options are labelled, never claimed as working).
- 🔌 **Kernel bridge** — versioned Living Kernel contract crate
  (traits, manifests, lifecycle, MCP types); not yet wired into the
  shipped binary.

### Known limitations in v0.1

- Not yet installed, run, and completely uninstalled on **real Windows**;
  the Windows setup is unsigned.
- **Real Chrome** attach and the companion extension in an everyday
  browser profile are unproven.
- **Real Telegram** (owner's bot in a real test group) is unproven; the
  section is mock-proven only.
- **Login-gated website chat and Duck.ai** are unproven and fail closed;
  Duck.ai refused chat with HTTP 418 on the test network.
- **Blender** is not installed in the build environment; Blender-driven
  work is labelled and unproven.
- No live **2x / 10x** parity or performance claim is proven yet.
