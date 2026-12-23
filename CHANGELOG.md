# Changelog

All notable changes to **unified** are recorded here.

Version numbers are always exactly **two numbers** (for example
**v0.1**) on every user-visible surface — program, installer, docs, and
this changelog. Three-number forms are never used.

## v0.1 — in preparation (not yet published)

First public version, being prepared locally. Nothing has been released
yet; this entry will be dated when **v0.1** is actually published.

### Added

- **One native Rust binary** merging the earlier projects natively:
  gateway, orchestration, website models, media studio, news, scanner,
  Telegram, skills, agent brain, and a shared bug monitor.
- 🌐 **Gateway** — OpenAI- and Anthropic-compatible ingress, provider
  routing with failover and circuit breaker, incremental SSE streaming,
  HTTPS, per-install admin token, usage ledger (never prompt text).
  Upstream kinds: OpenAI-compatible, Anthropic, Ollama, Gemini, and
  Azure OpenAI.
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
- 🧩 **Skills** — **12,227 skills** in the registry, **12,194 native**
  Rust; the remaining 33 are labelled engine-driven.
- 🤖 **Agent brain** — native parametric router/planner trained in pure
  Rust on in-project synthetic data, no external model embedded;
  **0.9767** section accuracy on the frozen synthetic held-out set
  (n = 600).
- 🩺 **Bug monitor** — one `bugs.jsonl` for every section with
  **65 capabilities**: redaction, issue grouping, audit verdicts,
  metrics, and alerts.
- 🖥️ **Embedded English web UI** — console, web chat, video studio,
  skills, and monitor screens served by the binary itself.
- 📦 **Packaging** — Linux tarball with install/uninstall scripts and a
  Windows per-user setup; uninstall removes everything the tool created.
- ✅ **1,588 workspace tests passing** at the wave 16 snapshot, plus an
  English-only gate over shipped surfaces.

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
