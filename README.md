<div align="center">

# 🦀 unified — **v0.1**

### One native Rust binary. Many native sections. One browser.

**Gateway · Orchestration · Website models · Media · News · Scanner · Telegram · Skills · Agent brain**

![Version](https://img.shields.io/badge/version-v0.1-blue)
![Language](https://img.shields.io/badge/product-English--only-green)
![Tests](https://img.shields.io/badge/tests-1%2C588%20passing-brightgreen)
![Status](https://img.shields.io/badge/status-in%20preparation-orange)

**[User guide](docs/USER-GUIDE-EN.md)** ·
**[Contributing](CONTRIBUTING.md)** ·
**[Security](SECURITY.md)** ·
**[Changelog](CHANGELOG.md)**

</div>

> **Provisional name, not yet published.** `unified` is a working name.
> This repository is being prepared locally; **v0.1** has not been
> released yet. OMNIX is a separate tool and is not part of this project.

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
| 📡 **Scanner** | **99 checks** across DNS, TCP, HTTP headers/cookies, TLS, email authentication and ports, each with labelled positive and negative fixtures |
| ✈️ **Telegram** | Lawful Bot-API-only management for your own groups/channels: analytics, automation dry-run, anti-scam review queue, evidence-based Reporting Center. No spam, forced adding, or mass/fake reporting; a ban is always Telegram's decision |
| 🧩 **Skills** | **12,227 skills** in the registry, of which **12,194 are native** Rust and run standalone; the remaining 33 are honestly labelled engine-driven and refuse until an adapter is bound |
| 🤖 **Agent brain** | The project's own native parametric router/planner — hand-written training in pure Rust, **no external model embedded**. It selects sections, skills, tools and plans; it is not a language model |
| 🩺 **Bug monitor** | One append-only `bugs.jsonl` for every section, with **65 monitor capabilities**: redaction, issue grouping, audit verdicts, metrics and alerts. Send the file back whole for diagnosis |

---

## 📊 v0.1 at a glance (wave 16 snapshot)

| Measure | Value | How to read it |
|---|---:|---|
| Workspace tests | **1,588 passing** | Local test suite at the wave 16 snapshot |
| Skills | **12,227 total · 12,194 native** | Registry count; 33 engine-driven, labelled as such |
| Agent brain held-out accuracy | **0.9767** | Section accuracy on a frozen synthetic held-out set (n = 600), disjoint from training. Synthetic data — not real user language |
| Scanner checks | **99** | Each wired into production collectors with fixtures |
| Monitor capabilities | **65** | Registry count, uniqueness test-enforced |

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

Honest state at the wave 16 snapshot. "Proven" means actually run;
anything covered only by tests or fixtures is labelled that way.

### ✅ Proven

| Area | Evidence |
|---|---|
| Test suite | **1,588 workspace tests passing** locally |
| Skills | **12,194 of 12,227** skills native and executed by the crate suite with canonical inputs; 33 engine-driven, labelled |
| Agent brain | **0.9767** section accuracy on the frozen synthetic held-out set (n = 600); leakage between training and held-out data is test-enforced |
| Scanner | **99 checks**, each with labelled fixtures and live localhost bad-vs-hardened cases |
| Monitor | **65 capabilities**; adversarial suite wired into the monitor cycle so it cannot fail silently |
| Gateway | Localhost endpoints, incremental streaming, failover, admin-token gate and HTTPS exercised locally |
| Website chat (guest) | Gemma guest chat proven end to end in an earlier wave over native CDP |
| Telegram (mock) | Mock Bot API end to end: analytics, automation, evidence/reporting and scam-review flow |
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

---

## 📦 Install / uninstall — v0.1

| Platform | State |
|---|---|
| 🐧 **Linux** | `unified-v0.1-linux-x86_64.tar.gz`; `./install.sh` (no root, default `~/.local`) |
| 🪟 **Windows** | `unified-v0.1-windows-x86_64-setup.exe` (per-user, no admin) — built, **not yet proven on real Windows**, unsigned |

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
  skills/          12,227-skill registry (12,194 native)
  engines/         engine inventory and honest labelling
  agent-brain/     native parametric router/planner
  agent-training/  training/eval data pack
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

**unified v0.1** — in preparation, not yet published.

</div>
