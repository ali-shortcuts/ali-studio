<div align="center">

# 🦀 unified — **v0.1**

### One native Rust binary. Many native sections. One browser.

**Gateway · Orchestration · Website models · Media · News · Scanner · Telegram · Skills · Agent brain**

![Version](https://img.shields.io/badge/version-v0.1-blue)
![Language](https://img.shields.io/badge/product-English--only-green)
![Tests](https://img.shields.io/badge/tests-5%2C037%20passing%20%2F%200%20failures-brightgreen)
![Status](https://img.shields.io/badge/status-v0.1%20published-brightgreen)
[![CI](https://github.com/ali-shortcuts/ali-studio/actions/workflows/ci.yml/badge.svg)](https://github.com/ali-shortcuts/ali-studio/actions/workflows/ci.yml)
![Licence](https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-blue)
![MCP](https://img.shields.io/badge/MCP-67%20tools-purple)

**[User guide](docs/USER-GUIDE-EN.md)** ·
**[Contributing](CONTRIBUTING.md)** ·
**[Security](SECURITY.md)** ·
**[Changelog](CHANGELOG.md)**

</div>

> **Final v0.1 published 2026-12-28** (merge `6da1b71`, PR #5, main CI
> 5/5 green). `unified` is a working name. OMNIX is a separate tool and
> is not part of this project.

---

## ✨ What it is

Several earlier projects merged **natively** into one Rust workspace and
one binary — no JavaScript runtime, and no shelling out to the old tools.
External engines (such as FFmpeg) are labelled as engines wherever they
are used; they are never presented as native Rust.

```mermaid
flowchart LR
    U[You] --> B[unified v0.1<br/>one native binary]
    B --> G[🌐 Gateway]
    B --> O[🧠 Orchestration]
    B --> W[🖥️ Website models<br/>one browser, one tab per site]
    B --> M[🎬 Media studio]
    B --> N[📰 News]
    B --> S[📡 Scanner]
    B --> T[✈️ Telegram]
    B --> K[🧩 Skills]
    B --> A[🤖 Agent brain]
    B --> R[🩺 Bug monitor<br/>one bugs.jsonl]
```

| Section | What it does |
|---|---|
| 🌐 **Gateway** | OpenAI- and Anthropic-compatible ingress, provider routing, failover, circuit breaker, incremental SSE streaming, HTTPS. Upstream kinds include OpenAI-compatible, Anthropic, Ollama, Gemini, and Azure OpenAI |
| 🧠 **Orchestration** | Task DAG with dependency scheduling, bounded agent pool, multi-layer verifier, provenance memory, checkpoint/resume, composed mission runner |
| 🖥️ **Website models** | Website chat driven in-process over CDP with a hand-written WebSocket client. **One browser, one tab per site**, persistent profile. Unmapped or login-gated sites **fail closed** |
| 🎬 **Media** | Native media studio: templates, render presets, caption styles, native probe/ops, quality checks and recipes. FFmpeg-driven work is labelled engine-driven |
| 📰 **News** | RSS/Atom and OPML parsing, deduplication, language classification, province detection, feed discovery. News content is external data; the product itself is English-only |
| 📡 **Scanner** | **99 checks** plus a JSON-only suite over the IANA registry: **144 assigned IP protocols / 425 services**, dedicated probes where feasible, privileged raw protocols labelled permission-required |
| ✈️ **Telegram** | Lawful Bot-API-only management for your own groups/channels: analytics, automation dry-run, anti-scam review queue, evidence-based Reporting Center. No spam, forced adding, or mass/fake reporting; a ban is always Telegram's decision |
| 🧩 **Skills** | **12,233 skills** in the registry, **all 12,233 native** Rust and descriptor-only **0** (462 hand-written incl. 202 converted + 11,771 templated variants). Live engine steps behind a skill (network, models, rendering, browser, Bot API) remain owning-section work and are not claimed by the skill itself |
| 🤖 **Agent brain** | The project's own native parametric router/planner — hand-written training in pure Rust, **no external model embedded**. It selects sections, skills, tools and plans; it is not a language model |
| 🩺 **Bug monitor** | One append-only `bugs.jsonl` for every section, with **66 monitor capabilities**: redaction, issue grouping, audit verdicts, metrics and alerts. Send the file back whole for diagnosis |

---

## 📊 v0.1 at a glance (final snapshot)

| Measure | Value | How to read it |
|---|---:|---|
| Workspace tests | **5,037 passing, 0 failures, 14 ignored** | Final integration run, whole workspace (19 packages incl. kernel-bridge and agent-ext crates), nothing excluded, offline |
| Skills | **12,233 total · 12,233 native · 0 descriptor-only** | Registry count, live-verified with `unified skills count`; 11,771 templated variants + 462 hand-written (incl. 202 converted) — never quote the headline without this split |
| Agent brain | **405,098 native parameters**; held-out **v10 section accuracy 0.9766** (n = 640, wide trainer; shipped-sim 0.9875) | Own parametric router/planner, no external model. Frozen synthetic held-out sets disjoint from training — not real user language; distant-vocabulary v9 routing stays weak (0.5833) |
| Scanner checks | **99** | Each wired into production collectors with fixtures |
| Monitor capabilities | **66** | Registry count, uniqueness test-enforced |
| MCP tools | **67** | Served by the binary (`unified mcp`) |
| Specialist agents | **24** | Roster over the agent core, with tool-access matrix and verification |
| Media | **179/179 real-output paths · 64/64 filter equivalents** | Equivalents and engine-driven work labelled |
| Release assets | Linux **24,568,831 B** · Windows setup **19,831,937 B** (unsigned) · SBOM **79,863 B** (129 components) · SHA256SUMS **296 B** | Published 2026-12-28, empty release body, Latest |

> Counts are measured from the code, not estimated. A green test run is
> never, by itself, called "complete" — see the proven/unproven split below.

---

## 🚀 Quick start

Build from source (Rust stable):

```sh
cargo build --release -p unified
cargo test --workspace

./target/release/unified doctor        # health checks (add --json for JSON)
./target/release/unified chat hello    # gateway chat via the built-in echo provider
./target/release/unified serve         # gateway on http://localhost:8787
                                       # embedded web chat: http://localhost:8787/chat/
./target/release/unified mcp           # MCP server on stdio
./target/release/unified sites         # website-model sites and their honest state
./target/release/unified telegram help # Telegram section (Bot API only)
```

```sh
curl http://localhost:8787/health
# {"ok":true,"tool":"unified","version":"v0.1"}
```

📖 Full walkthrough: **[docs/USER-GUIDE-EN.md](docs/USER-GUIDE-EN.md)** ·
Installer notes: **[installer/README.md](installer/README.md)**

### Gateway endpoints

`unified serve` binds **localhost only** by default (HTTP port **8787**,
HTTPS port **8788** when TLS is enabled).

| Method | Path | Description |
|---|---|---|
| `GET` | `/health` | Health check |
| `GET` | `/status` | Section status (same data as `unified doctor`) |
| `GET` | `/v1/models` | OpenAI-style model list |
| `POST` | `/v1/chat/completions` | OpenAI Chat Completions ingress |
| `POST` | `/v1/messages` | Anthropic Messages ingress |

Provider API keys are read from the environment variable named by
`api_key_env` — **never** from the config file. Unknown models and total
provider failure return an honest **502**, never a fake answer. Admin and
console routes require a per-install admin token stored owner-only.

### Website models — the one-browser rule

A second browser triggers security verification on real machines, so:

- Only **one** browser stays open, with a **persistent dedicated profile**.
- Each site gets **one tab** in that browser; connecting reuses the tab
  and its signed-in session.
- If a site asks for sign-in, a captcha, or security verification, **you
  complete it yourself in that same tab**. The tool detects and reports
  the state; it never bypasses verification or signs in for you.
- A site's own refusal (for example an HTTP 418 response) is detected,
  reported precisely, and failed fast — never resent or bypassed.

---

## ✅ Proven vs ⚠️ unproven

Honest state at the final v0.1 snapshot. Per-section traceability: **[docs/traceability-index.md](docs/traceability-index.md)** — verdict **not complete**; the original tools must not be deleted yet. "Proven" means actually run;
anything covered only by tests or fixtures is labelled that way.

### ✅ Proven

| Area | Evidence |
|---|---|
| Test suite | **5,037 workspace tests passing, 0 failures, 14 ignored** locally (final integration, whole workspace, 19 packages) |
| Skills | **12,233 of 12,233** skills native, descriptor-only 0, executed by the crate suite with canonical inputs; live engine steps remain owning-section work |
| Agent brain | **405,098 parameters**, held-out v10 section accuracy **0.9766** (n = 640; shipped-sim 0.9875), frozen synthetic sets; leakage between training and held-out data is test-enforced; v9 distant-vocabulary routing is weak and tool F1 on older sets dropped — reported, not hidden |
| Scanner | **99 checks**, each with labelled fixtures and live localhost bad-vs-hardened cases |
| Monitor | **66 capabilities**; adversarial suite wired into the monitor cycle so it cannot fail silently |
| Gateway | Localhost endpoints, incremental streaming, failover, admin-token gate and HTTPS exercised locally |
| Website chat (guest) | Gemma guest chat proven end to end in an earlier wave over native CDP |
| Telegram (mock) | Mock Bot API end to end: analytics, automation, media send, dashboard data, evidence/reporting and scam-review flow (96% of traced capabilities; real Telegram 0%) |
| Media real output | **179/179** tools have a real-output path (equivalents labelled); filter registry **64/64** native equivalents; transcribe needs a user-installed whisper engine + model, fa/ps unproven |
| Wave-21 live Linux proof | Fresh install of the published-style Linux package, graphical web chat clicked through, agent video/code/research, **146 live news stories**, scanner with saved history, real 15.03 s video, full uninstall with no residue, zero JS errors |
| Bug-hunt series | Cycles **1-53** completed and fixed (stopped at 53 by owner order), plus remaining-items sweep and Windows CI-fix rounds; all included in final v0.1 |
| CI | PR #5 exact-head CI **5/5 green**, merged `6da1b71`, main CI **5/5 green** (Linux + Windows) |
| Agent core | Live e2e goal run: intake → cited research → plan DAG → parallel subagent writes → real `rustc --test` → acceptance verify → schedule/memory, approval-gated; browser/computer/GitHub connectors fail closed |
| Frontend design | Premium redesign with before/after screenshots; design audit **136/136** (`evidence/wave18-design/`) |
| News (live) | **7/7 bundled sources HEALTHY** live (2026-12-23); read-only news handlers wired at `GET /api/v1/news/*` behind the admin token |
| Orchestration CLI | `unified plan` (request → task DAG, no model call) and `unified control` (37-capability catalog, 8 binary-reachable) wired into the binary |
| Section options | Typed option registries, test-pinned counts: core 144, media 144, website 75 (54 implemented / 21 registry-only), news 84 (65/19), telegram 83 (72/11), gateway inventory 157, scanner suite 22. Registry-only means validated/stored with no runtime consumer yet — never claimed as a working switch |
| Specialist agents + agent video | 24-specialist roster over agent core (tool-access matrix, handoffs, verification; live team run on a fixture workspace); agent-alone video pipeline produced a real 27.25 s MP4 with voice, captions, music and QC 100 in `evidence/wave19-agent-video/` (engine-labelled voice/render) |
| Browser/computer/engines probe | `unified browser-use probe [--port=N]`, `unified computer-use probe`, `unified engines probe\|ffmpeg-native` (all `--json`) plus MCP `browser_use_probe` / `computer_use_probe` / `ffmpeg_native_status`; read-only, honest unproven labels, 40 top-level CLI commands |
| English-only gate | Shipped source surfaces pass `scripts/english-gate.py --source` with no findings |
| Linux package | Linux install/uninstall flow with manifest, exercised locally |

### ⚠️ Unproven — not claimed

| Area | What is still missing |
|---|---|
| 🪟 **Real Windows** | The Windows setup is built but **not yet installed, run, and completely uninstalled on real Windows** |
| 🌐 **Real Chrome** | Attach/reuse-tab and the companion extension in a real everyday Chrome/Edge profile |
| ✈️ **Real Telegram** | The owner's bot in a real test group, token supplied through the secure environment route |
| 🔒 **Login-gated sites & Duck.ai** | Signed-in site chat is unproven; Duck.ai refused chat with HTTP 418 on the test network. These sites fail closed until manually mapped and proven |
| 🎞️ **Blender** | Not installed in the build environment; not used and not claimed. Blender-driven work stays labelled and unproven |
| 📈 **Live 2x / 10x claims** | No live 2x or 10x parity/performance claim is proven; such multipliers are goals, not results |
| 🔐 Signing | The Windows setup is unsigned, so SmartScreen may warn |
| 🧩 Section parity | Not complete: gateway 90/90 mapped (0% real-key L2), website code parity 88.4% (0 sites live-verified), media real-output 179/179 (Blender/editor-interop/transcribe fa-ps unproven), news 67/72 whole-product (no native APK, FCM partial), scanner 37/46 traced plugins (37/37 in-scope, loopback proof), Telegram 24/25 mock-only (0% real), Matrix denominator unknown. Deletion verdict: **NO**. See the traceability index |

---

## 📦 Install / uninstall — v0.1

| Platform | State |
|---|---|
| 🐧 **Linux** | `unified-v0.1-linux-x86_64.tar.gz` — **24,568,831 B**; `./install.sh` (no root, default `~/.local`) |
| 🪟 **Windows** | `unified-v0.1-windows-x86_64-setup.exe` — **19,831,937 B** (per-user, no admin) — built, **not yet proven on real Windows**, unsigned |
| 🧾 **SBOM** | `unified-v0.1-sbom.cdx.json` — **79,863 B**, 129 components |
| 🔐 **Checksums** | `SHA256SUMS.txt` — **296 B** |

Final v0.1 was published **2026-12-28** as the Latest release with an
empty body: [github.com/ali-shortcuts/ali-studio/releases/tag/v0.1](https://github.com/ali-shortcuts/ali-studio/releases/tag/v0.1).
`verify-release` and the fresh install/uninstall audit pass on the
Linux package. The Windows setup is unsigned and not yet proven on
real Windows.

**Uninstall removes everything the tool created** — binary, config, data,
logs, memory, certificates, shortcuts, and its own registry entries.
Keep personal files out of the install folder; it is removed as a whole.

---

## 🗂️ Workspace layout

```text
crates/
  core/            config, tool registry, bug monitor
  gateway/         OpenAI/Anthropic ingress, providers, routing
  orchestration/   DAG, verifier, provenance memory, missions
  website/         native CDP website-model driver
  media/           media studio (native ops + labelled engines)
  news/            feeds, dedup, classification
  scanner/         99 security checks
  telegram/        Bot-API-only Telegram section
  skills/          12,233-skill registry (12,233 native, 0 descriptor-only)
  kernel-bridge/   embeddable Living Kernel bridge API (traits, manifests, MCP types)
  engines/         engine inventory and honest labelling
  agent-brain/     native parametric router/planner
  agent-training/  training/eval data pack
  agent-ext-code/  native code tools (repo map, search, patch, review)
  agent-ext-web/   native web research (robots, sitemap, extraction, citations)
  agent-ext-data/  native data/document tools (CSV/JSON/XML/HTML, query, reports)
  agent-ext-ops/   native security/eval tools (secret scan, SBOM inventory, sandbox policy)
  ali-studio/      vendored media core, linked in-process
  unified/         the unified binary (CLI, serve, MCP, console)
webchat/           embedded English web UI
installer/         Linux and Windows packaging
docs/              user guide and per-wave engineering notes
```

---

## 🤝 Contributing & security

- Read **[CONTRIBUTING.md](CONTRIBUTING.md)** before opening a change:
  English-only shipped surfaces, honest proven/unproven labelling, and
  the two-number version rule (**v0.1**, never a three-number form).
- Report vulnerabilities privately as described in
  **[SECURITY.md](SECURITY.md)**. Never put tokens, cookies, or API keys
  in issues, logs, or the bug monitor.

## 📄 Licence

Licensed under **MIT OR Apache-2.0**, at your option. See
[LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
Third-party components and the bundled Liberation Sans font are listed in
[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md); the font licence text is
[crates/ali-studio/assets/OFL.txt](crates/ali-studio/assets/OFL.txt).
All four files ship in the Linux tarball and the Windows installer.

---

<div align="center">

**unified v0.1** — final published release (2026-12-28); real-Windows and signed-in-site proof still pending (see unproven list). Original tools must not be deleted yet.

</div>
