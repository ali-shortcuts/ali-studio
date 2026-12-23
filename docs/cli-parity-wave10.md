# CLI / terminal-agent parity — wave 10 audit (lane 11)

Scope: audit + live evidence + prioritised gap list only. No crate code was
changed. Dual track confirmed by Ali: **(A) Linux CLI tarball with web chat**
and **(B) Windows NSIS setup**. Gap list is split by track in §5–§6; §7 is the
shared implementation queue.

## 1. Verdict (honest)

The binary is a strong **server + MCP** tool and a thin **CLI**. Everything a
graphical/agent user can do exists somewhere (gateway HTTP, admin console,
MCP tools), but the terminal surface itself is 15 commands, and its only chat
path is hardcoded: `unified chat <prompt>` always sends model `echo-1`, one
user message, no system prompt, no history, no streaming, no tools, no
`--json`, no stdin. A terminal agent (or Ali in a shell) cannot today: pick a
model/provider/site, hold a conversation, run the agent loop, read
usage/ledger/monitor, manage virtual keys, search news, audit/watch a host,
or search/describe media tools — without speaking HTTP or MCP JSON-RPC by
hand. That is the parity gap. Almost every proposed command below is a thin
wrapper over a function that already exists and is already live-proven via
HTTP/MCP, so this is wiring, not new engine work.

Also: the web **console is an admin dashboard, not a web chat** — it has
sections/gateway/models/monitor/usage/issues/ledger/live/circuit/timeline/
doctor/config panels and no chat box, model picker, or streaming reply.
Track A ("Linux CLI tarball **with web chat**") therefore has a P0 gap in the
console itself, not only in the CLI.

## 2. Live evidence

Harness: `tests-live/wave10-cli/` (`./run.sh`, `--strict` makes GAPs fail).
Isolated `UNIFIED_HOME`, no external network, admin token never printed.
Binary under test: `target/release/unified`, sha256 `c202423e5d6757cb…`,
mtime 2026-12-22 02:00. **Result: 52 PASS, 0 FAIL, 35 GAP** (`results.json`).

Proven live: help (15 commands) · `doctor --json` (exit 1 = warnings only:
16 pass / 12 warn / 0 fail in a clean home — no config, TLS off, CDP 9222
silent, 5 unmapped sites + DeepSeek login-gated, media transcription weights
absent, no news feeds) · `doctor --lang=fa` · `config init/validate/show/path`
(+ bad JSON → exit 2) · `status` (6 sections, 179 media tools) · `sites`
(8 sites; mapped: duckai, gemma, deepseek; fail-closed: g4f, askai, t3-chat,
infinall, arena) · `chat` one-shot echo · `dag-demo` · `media-tools` (179) ·
`media-call` structured errors (unknown tool / missing input → exit 1, bad
JSON → exit 2) · `news-fetch` loopback refused by SSRF guard + invalid URL
rejected · `serve`: `/health`, `/v1/models`, chat completions, `stream:true`
SSE (5 frames, `[DONE]`), `/v1/messages` Anthropic shape, `/console` HTML,
`/admin/*` 401 without token and 200 with token (status/models/usage/ledger/
monitor-issues/companion), `/metrics` · `admin-token show/path` ·
`scan 127.0.0.1 <live serve port>` · `tls-self-signed` (ca/ca-key/cert/key) ·
MCP stdio: initialize, tools/list (17: 13 core + website_snapshot + 3
meta-tools), resources/list, prompts/list, and calls gateway_models,
gateway_chat, website_sites, media_doctor, orchestration_verify,
memory_remember→recall, news_parse, unified_tool_search, scanner_scan;
bad `--profile` → exit 2.

Not proven (labelled, not claimed): website_chat against a real browser
(no CDP browser here) · news-fetch success against a public feed (SSRF guard
correctly blocks the local fixture; parser proven via MCP `news_parse`) ·
embeddings success (no embedding model configured: HTTP 400
`embedding_not_supported` for echo-1) · a real media render from CLI (only
catalogue + structured refusals) · TLS serving (cert generation only) ·
anything on real Windows (§6).

Observed CLI defects (all GAP-tier in the harness):
`--version`/`version` unknown · unknown command exits **0** ·
`chat --help`, `chat --model=…`, `chat --stream`, `chat --json` are echoed
back as prompt text · `chat` with no prompt succeeds with an empty echo ·
stdin is ignored · `scan` silently filters invalid ports (`abc,99999` →
exit 0) · `status --json`/`sites --json` are tolerated only because output
is already JSON and unknown flags are ignored everywhere.

## 3. Current CLI surface (15 commands, `crates/unified/src/main.rs`)

| Command | Does | Limit vs graphical/agent surface |
|---|---|---|
| `config init/show/validate/path` | template, redacted resolved config, validation | no `get/set`, no provider add/remove, no edit-in-editor |
| `doctor [--json] [--lang=fa\|en]` | all-section checks, exit 0/1/2 | best CLI citizen; model for the rest |
| `serve` / `console` | gateway HTTP(S)+SSE, admin API, console, companion endpoint | no `--open` browser launch, no daemon/service control, no log tail |
| `admin-token show\|rotate\|path` | per-install token | — |
| `tls-self-signed` | local CA + leaf | no `tls status`/expiry |
| `mcp [--profile=…]` | MCP stdio, 17 tools + 179 media via meta-tools | no `mcp tools/call` one-shot for shell debugging |
| `status` | section JSON incl. gateway models | no human table, flags ignored |
| `sites` | 8 website sites, mapped labelled | no site state/accounts/companion |
| `media-tools` | 179 tool names | names only: no search/describe/schema/doctor |
| `media-call <tool> [json]` | native dispatch | JSON-in-argv only (painful in PowerShell), no `--args-file`, no progress |
| `scan <host> [ports]` | dns/tcp/http-banner/confidence | no audit/catalog/checks/watch/export; bad ports silently dropped |
| `news-fetch <url>` | fetch+parse one feed | no parse-file, store, list, search, OPML, feeds config |
| `chat <prompt>` | echo-1 one-shot | see §1 — the central gap |
| `dag-demo` | fixed plan→build→check DAG | demo only: no real DAG/agent/checkpoint input |

## 4. Capability → surface map

CLI = today · HTTP = gateway/admin · MCP = tool name. "—" = absent.

| Capability | Console/web | HTTP | MCP | CLI today | Parity |
|---|---|---|---|---|---|
| Chat (any model/provider, stream, tools, history) | **no chat UI** | `/v1/chat/completions` (+SSE), `/v1/messages` | `gateway_chat` (model+prompt only) | echo-1 only | **P0** |
| Models / providers list | models panel | `/v1/models`, `/admin/models` | `gateway_models` | inside `status` JSON | P0 |
| Website-model chat / snapshot | — | via gateway model ids | `website_chat`, `website_snapshot` | — | P0 |
| Companion (open site, list tabs, state) | — | `/admin/companion[/open\|/list]` | resources | — | P1 |
| Site accounts (5 slots/site, cookie import) | — | — | — | — | P2 (crate-only) |
| Usage / ledger / circuit breaker / live | panels | `/admin/usage|ledger|circuit-breaker|live`, `/metrics` | — | — | P1 |
| Monitor summary/tail/issues + triage | panels | `/admin/monitor[/tail\|/issues]` | resource | — | P1 |
| Virtual keys + teams | — | `/admin/virtual-keys[/revoke\|/rotate\|/teams]` | — | — | P1 |
| Embeddings | — | `/v1/embeddings` | — | — | P1 |
| Agent loop (plan/tools/HITL/budget) | — | — | — | `dag-demo` only | **P0** |
| DAG run/checkpoint/resume, templates, eval | — | — | verify only | — | P1 |
| Memory remember/recall (+vector/episodic) | — | — | `memory_remember/recall` | — | P1 |
| Verify / assurance / secret scan | — | — | `orchestration_verify` | — | P2 |
| Media catalogue search/describe/doctor | — | — | meta-tools + `media_doctor` | names only | P1 |
| Media tool call | — | — | `ali-studio/*` | `media-call` ✓ | ok, polish P2 |
| News fetch/parse | — | — | `news_fetch`, `news_parse` | fetch only | P1 |
| News store/list/search/related/cluster/OPML/pipeline | — | crate API only | — | — | P2 |
| Scanner scan | — | — | `scanner_scan` | `scan` ✓ | ok |
| Scanner audit/catalog/checks/watch/export | — | — | — | — | P2 |
| Doctor / config / status / sites | panels | `/admin/doctor|config|status` | `unified_status`, `website_sites` | ✓ | ok |
| Alerts / prompt versions / traces (core) | — | — | — | — | P2 (crate-only) |
| Shell completion, man/help per command, version | n/a | n/a | n/a | — | P1 |

## 5. Track A — Linux CLI tarball (with web chat)

Current state: `dist/unified-v0.1-linux-x86_64.tar.gz` = `unified` +
`install.sh` + `uninstall.sh` + `README-FA.md`. `install.sh` is per-user
(`~/.local`), writes config+data under `share/unified/`, manifest-guarded
complete uninstall, and the binary auto-discovers
`../share/unified/config/unified.json` relative to the exe — good bones.

What the Linux terminal must do, and gaps:

- **A1 P0 Web chat in the console.** Add a chat panel to `/console`: model
  picker (from `/admin/models` + website models, fail-closed sites labelled),
  message box, streaming reply (existing SSE), fa/en + RTL, token already in
  sessionStorage. Acceptance: from a fresh tarball install, `unified console`
  → browser → chat with echo-1 and with a configured provider, streamed.
- **A2 P0 `unified console --open`** (xdg-open) and print one copyable URL;
  today the user must copy the URL by hand. Same for `serve` first-run hint.
- **A3 P0 Real terminal chat** (§7 P0-2): model/provider/site selection,
  `--stream`, stdin, `--json`. The tarball is sold as CLI-first; echo-only
  chat is the headline gap.
- **A4 P1 First-run flow.** `install.sh` ends by telling the user to
  `export UNIFIED_HOME=…` and pass `--config=` to `serve`, although exe-
  relative discovery already finds the installed config — confusing and
  PATH is not persisted. Fix the printed next steps to exactly:
  `unified doctor` → `unified console --open`; mention PATH only if
  `~/.local/bin` is missing from it. Add `unified setup` (interactive,
  fa/en: provider kind, base_url, api-key **env var name** — never the key
  itself in argv/history, model, test call, write config) so first run does
  not mean hand-editing JSON.
- **A5 P1 Script/agent citizenship:** `--version`, exit 2 on unknown
  command/flag, per-command `--help`, `--json` on every read command,
  `completion bash|zsh|fish`. Terminal agents drive this binary; exit-0
  typos silently corrupt their state.
- **A6 P2 Service mode:** `unified service install|status|uninstall`
  (systemd user unit) so `serve` survives logout; `unified logs [--follow]`
  over the monitor file. Optional for v0.1, needed for "always-on gateway".
- **A7 P2 Tarball completeness:** ship `docs/USER-GUIDE-FA.md` + this parity
  doc's command reference in the tarball (today only README-FA), and a
  `SHA256SUMS` entry verified in the install hint.

## 6. Track B — Windows NSIS setup

Current state (from `installer/windows/unified.nsi` +
`dist/windows/README-FA.md`, read-only audit): per-user, no admin,
`%LOCALAPPDATA%\unified\` (exe + `config\unified.json` kept on reinstall +
`data\` + README + marker-guarded complete uninstall), Start Menu shortcuts
(doctor console, README, uninstall), HKCU Add/Remove entry, fa/en installer,
finish-page "run doctor" in `cmd /k`, unsigned (SmartScreen warning),
media crate built opt-level=0. **Not yet installed/run/uninstalled on real
Windows** — that proof is still Ali's machine; nothing below changes that.

What the Windows track needs from the CLI, and gaps:

- **B1 P0 First run must land somewhere useful.** Today: setup → doctor in a
  cmd window → dead end (no chat, no console shortcut, binary not on PATH
  by design). Add Start Menu shortcuts **unified console** (`console
  --open`, §7) and **unified chat** once REPL exists; finish page offers
  console first, doctor second. Acceptance on Ali's Windows: install →
  console opens in browser → echo chat works → doctor exit code explained
  in fa.
- **B2 P0 Doctor as the support contract.** `doctor` is the one command a
  Windows user will be asked to run and send back. Needs: `--json` file
  output hint, and the README's stale claim fixed — `dist/windows/README-FA.md`
  says doctor "prints JSON of six sections"; default doctor is human fa/en
  text, JSON needs `--json`. Also add `unified doctor --copy`/`--out=FILE`
  so evidence capture is one step in PowerShell/cmd.
- **B3 P1 PowerShell/cmd ergonomics.** `media-call <tool> '{"input":"…"}'`
  JSON-in-argv breaks under PowerShell quoting; add `--args-file=FILE` and
  `--args-stdin` (§7). Persian output in legacy cmd codepages can garble —
  document Windows Terminal / `chcp 65001`, and make `--lang=en` the
  documented fallback. Paths with spaces (`%LOCALAPPDATA%`) must stay quoted
  in every printed hint.
- **B4 P1 Version/support identity:** `--version` (two-number `v0.1` only)
  and `unified about` (version, config path, data dir, install dir) so a
  screenshot from Ali identifies the build. Unknown-command exit 0 also
  breaks any `.bat`/PowerShell automation on this track.
- **B5 P1 Companion extension in setup.** Website-model use needs the
  browser companion; the NSIS package does not ship `companion/` or
  instructions to load it. Ship the folder + a fa README step, or state
  honestly in setup/README that website chat needs that manual step.
- **B6 P2 Signing + rebuild:** unsigned setup → SmartScreen friction every
  install; media opt-level=0 → slow renders. Both already labelled in the
  NSI/README; keep labels until a signed, full-opt rebuild is proven on
  real Windows. No CLI work, listed so the track gap list is complete.

## 7. Prioritised implementation queue (shared core)

Conventions for every new command: `--json` machine output, `--lang=fa|en`
human output, exit 0 ok / 1 runtime failure / 2 usage error, per-command
`--help`, secrets never in argv or output (env-var names only), every path
monitored via existing `run_monitored`. Reuse, don't reimplement:
`Gateway::chat_full`/`handle_streaming`, `mcp_dispatch`, admin data builders,
`unified_website::website_chat`, `unified_news::*`, `unified_scanner::*`,
`mcp_hygiene` catalogue/search/describe. Each item flips its harness GAP
probe to PASS — re-run `tests-live/wave10-cli/run.sh` as the acceptance test.

### P0 — terminal equals graphical chat
1. `unified --version` / `version` → `unified v0.1`; unknown command/flag →
   exit 2 + usage to stderr; `<cmd> --help` for every command.
2. `unified chat [--model=M] [--provider=ID] [--site=SITE] [--system=TEXT]
   [--stream] [--json] [--temperature=T] [--max-tokens=N] [prompt…]`
   — prompt from argv, else stdin (pipe), else usage error exit 2;
   `--stream` prints tokens as they arrive (gateway SSE path in-process);
   `--site=duckai` routes to `website_chat` (fail-closed sites refuse with
   their labelled reason); default model from config, not hardcoded echo-1.
3. `unified repl [--model=M] [--site=SITE]` — multi-turn terminal chat:
   history, `/model`, `/site`, `/new`, `/save FILE`, `/exit`, Ctrl-C stops
   generation not the session. This is "graphical chat in the terminal".
4. `unified models [--json]` and `unified providers [--json]` (id, kind,
   models, enabled, breaker/health from `routing_snapshot()`).
5. `unified agent [--model=M] [--tools=core|website|media|all]
   [--max-steps=N] [--budget-tokens=N] [--yes] <goal…>` — the existing
   agent loop over the MCP tool catalogue, HITL prompt before side-effecting
   tools unless `--yes`, step/tool activity printed live (fa/en).
6. Console web-chat panel + `unified console --open` (Track A1/A2, B1).

### P1 — operate everything from the terminal
7. `unified setup` first-run wizard (A4) + `config get|set <key> [value]`,
   `config provider add|remove|list` (key via env-var name only).
8. `unified usage [--json]`, `unified ledger [--group=day|model|provider]`,
   `unified monitor [summary|tail [--limit=N] [--section=S]|issues
   [--triage FP --status=S]]`, `unified health` (local serve probe).
9. `unified keys list|create|revoke|rotate`, `unified keys teams …`
   (virtual-keys admin API, in-process; new key shown once).
10. `unified embed [--model=M] [--json] <text…>`; `unified companion
    status|open <site>|tabs`; `unified website-chat <site> <prompt…>`
    (alias of `chat --site=`), `unified snapshot <site> [--mode=…]`.
11. `unified memory remember|recall|list`, `unified sessions list|show|rm`
    (REPL/agent sessions persisted in data dir), `unified verify
    [--criteria=…] <text|->`.
12. `unified media-doctor`, `unified media-search <query>`,
    `unified media-describe <tool>` (schema), `media-call --args-file=|
    --args-stdin`; generic `unified tool list|search|describe|call` over
    the whole MCP catalogue for shell debugging.
13. `unified news parse <file|->`, `news feeds list|add|remove`,
    `news fetch-all`; `unified scan` invalid-port rejection (exit 2).
14. `unified completion bash|zsh|fish|powershell`; `unified about`;
    `doctor --out=FILE`.

### P2 — depth parity (crate capabilities with no surface at all)
15. Orchestration: `dag run <file.json> [--workers=N] [--checkpoint=FILE]`,
    `dag resume <checkpoint>`, `templates list|show`, `eval run [devset]`.
16. News: `news list|search|show|related|cluster|opml-import|opml-export`
    over the persistent store; `news watch` (breaking/poll tiers).
17. Scanner: `scan-audit <host>`, `scan catalog|checks`, `scan watch
    add|list|run`, `scan export [--format=json|csv] [--redact=…]`.
18. Website accounts: `sites accounts list|add|remove`, cookie import via
    file (never argv), per-site state — only with the one-browser rules.
19. Core: `alerts list|test`, `prompts list|show|label`, `trace show <id>`;
    `service install|status|uninstall` + `logs` (A6); `tls status`.

## 8. What not to do

No second chat engine in the CLI (wrap gateway/website paths), no guessed
selectors for unmapped sites (fail-closed stays), no secrets in argv, no
three-number versions, no claiming Windows/web-chat proof before Ali's real
machine and a fresh-tarball console chat are seen working.
