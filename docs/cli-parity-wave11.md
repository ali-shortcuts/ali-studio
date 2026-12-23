# CLI / terminal-agent parity — wave 11 (lane 11)

Scope: implement the wave-10 queue's terminal surfaces in
`crates/unified/src/wave10.rs` (this lane's file), with unit tests in
the same file and a live harness in `tests-live/wave11-cli/`.
`crates/unified/src/main.rs` is lane 4's file and was **not** edited;
§4 gives the exact patch points for coordinator integration. Until
that wiring lands and the binary is rebuilt, the new commands exist
as tested entry points but are not reachable from the shipped CLI —
the harness reports them as GAP, honestly.

All new surfaces: English-only help, `--json` machine output on every
command, exit 0 ok / 1 runtime failure / 2 usage error, unknown flags
are usage errors (never prompt text), secrets never in argv or
output (env-var names only). No second engine: every command wraps
an existing section-crate API.

## 1. Capability count before / after

Top-level commands (registry `CLI_COMMANDS` in wave10.rs, also the
single source for shell completions):

| | Before (wave 10) | After (wave 11, once wired) |
|---|---|---|
| Top-level commands | 20 (incl. help/version) | **30** |
| Named subcommands | 14 | **42** |
| Interactive terminal chat | none (one-shot `chat` only) | `repl` |
| Shell completions | none | bash/zsh/fish/PowerShell |
| `--json` | doctor/chat/models/providers/telegram | every new command + studio/news/scanner namespaces |

New top-level: `repl`, `studio`, `news`, `scanner`, `completion`,
`about`, `embed`, `memory`, `verify`, `templates`.
Extended in place: `chat --site=`, `telegram doctor`.

## 2. What was built

### Interactive terminal chat — `unified repl`
`repl_cli(cfg, args)` → testable `repl_run(...)` over any line source.
- Model select: `/models` lists gateway models plus all eight
  website sites with fail-closed sites labelled by refusal code;
  `/model <id|number>` selects; selecting a login-gated/unmapped
  site refuses with the labelled reason and keeps the current model.
  `--model=` at startup goes through the same gate.
- History: full multi-turn history sent on every gateway turn,
  `/history`, `/new`, `/save FILE`, `/load FILE`,
  `--history-file=FILE` (load on start, save after each turn and on
  exit; atomic replace, owner-only 0600 on Unix), `--max-history=N`
  trimming, `/system [TEXT|clear]`, `/usage` (turns + token totals).
- Streaming: `--stream` / `/stream on|off` prints gateway SSE deltas
  as they arrive, with history in the request; `--json` emits NDJSON
  events (`ready`, `delta`, `assistant`, `tool`, `models`,
  `history`, `usage`, `error`).
- Tool activity: `--tools` / `/tools on|off` offers the model a
  read-only local allowlist (`unified_models`, `unified_sites`,
  `studio_search`, `studio_describe`, `news_classify`,
  `scanner_catalog`); every call is shown as `[tool] name -> ok/
  refused (N bytes)` on stderr (args/results never echoed as
  activity), results feed back for up to 4 rounds, and any
  non-allowlisted tool a model requests is displayed and refused,
  never run. `/tool NAME {json}` runs one allowlisted tool manually.
  On the streaming path tool-call deltas are displayed, not executed
  mid-stream (labelled as such).
- Website models: `website:duckai` / `website:gemma` turns go
  through `unified_website::website_chat` on the one existing
  browser (CDP `--debug-port`, default 9222; never launches a second
  browser). Only the latest user message is sent (the site tab keeps
  its own conversation); system prompt is prepended on turn 1 only.
- A failed turn is reported and the session continues; the user
  message stays in history so it can be retried after `/model`.
- Prompt (`you> `) only on a real TTY and never in `--json` mode, so
  piped/scripted use stays clean.

### `chat --site=SITE` (extends wave-10 `chat_cli`)
One-shot website chat with the same fail-closed gate checked before
any browser contact; unknown site = exit 2, fail-closed = exit 1
with code+reason, `--stream --site` = exit 2 (site replies arrive
whole), `--json` supported.

### `unified studio …` (Ali Studio media)
`tools [--limit=N]`, `search <query>`, `describe <tool>` (full input
schema), `doctor`, `call <tool> [json] | --args-file=FILE |
--args-stdin` (exactly one argument source; `--args-stdin` avoids
PowerShell quoting pain). Structured tool refusals print as data and
exit 1; bad JSON / unknown subcommand exit 2.

### `unified news …`
`parse <file|->`, `search <query> --file=<feed.xml>` (offline,
dedup via `NewsStore`), `fetch <url>` (SSRF-guarded crate fetch),
`feeds [--opml=FILE]` (configured `news_feeds` + OPML pack),
`classify <title…> [--summary=]`, `opml-import <file>`,
`opml-export <file> [--out=FILE]`. Search without `--file` is a
usage error naming the gap, not a silent empty result (persistent
store search remains unwired — see §5).

### `unified scanner …`
`scan <host> [--ports=…]` (positional ports still accepted; invalid
ports exit 2, never silently dropped), `audit <host>
[--ports=] [--no-dns] [--no-tls] [--no-http] [--timeout-ms=]`
(full host audit + catalog findings + risk score), `catalog
[--category=] [--search=]`, `checks [<id>]` (category summary or
one check with remediation), `resolve <host>`. Monitored variants
(`scan_with_monitor`, `audit_host_with_monitor`,
`resolve_with_monitor`) take the caller's `BugMonitor`.

### `unified telegram doctor` (extends wave-10 `telegram_cli`)
Offline readiness: token env name + configured-or-not (never the
value), store counts, official reporting guidance, next steps.
No network; `--live` remains on `telegram status`.

### Operator/agent citizenship
- `completion <bash|zsh|fish|powershell> [--json]` generated from
  the `CLI_COMMANDS` registry (top-level + subcommands), so
  completions cannot drift from the command set.
- `about [--json]`: version (two-number `v0.1` only), data dir,
  default model, providers (key env names only), capability count.
- `embed [--model=] [--json] <text…|stdin>`: gateway embeddings;
  honest exit 1 when no embedding model is configured.
- `memory remember|recall|list` over orchestration provenance
  memory in the data dir.
- `verify --criteria="contains:X;min_len:N" <text…|->`: exit 0/1/2.
- `templates list|show <id>`: built-in agent role templates.

## 3. Tests and live proof

Unit tests (in `wave10.rs`, `wave11_*`): registry/completion
coverage for all four shells; scripted REPL session (model list,
fail-closed refusal, echo turn, history, usage, save/load/new,
0600 history file); REPL streaming NDJSON; manual tool activity +
non-allowlisted refusal; model-select number/fail-closed/unknown;
studio tools/search/describe/doctor/call errors; news
parse/search/feeds/classify/OPML import+export on local fixtures;
scanner catalog/checks/resolve + invalid-port exit 2; about/embed
(honest failure)/memory/verify/templates/telegram-doctor;
`chat --site` fail-closed/unknown/stream exits without browser
contact. Result (2026-12-22, `CARGO_BUILD_JOBS=2 cargo test -p unified wave11`):
all 5 `wave11_*` tests pass (8 passed / 0 failed including other
lanes' wave11-named tests; 54 filtered out). `cargo check -p unified`
passes; the only new warnings are dead-code for the not-yet-wired
entry points, which §4 removes. Compile was heavily contended:
three check attempts over ~35 minutes were blocked first by the
build-directory file lock and then by other lanes' mid-edit breaks
in `unified-core` and `unified-gateway` before reaching this file.

Live harness `tests-live/wave11-cli/` (`./run.sh`, `--strict`):
isolated `UNIFIED_HOME`, no external network; baseline wave-10
checks, every wave-11 surface, and a local `serve` mock (echo chat
completions over HTTP + `scanner scan` against the live serve port).
Before main.rs wiring the new surfaces report GAP; each flips to
PASS automatically after wiring + rebuild. Result against the pre-wiring release binary (2026-12-22):
**4 PASS, 0 FAIL, 27 GAP** — baseline version/chat/unknown-command
and the serve-mock chat pass live; every wave-11 surface is GAP
(`unknown command`) exactly as expected before §4. `results.json`
in the harness directory carries the per-probe detail.

## 4. Exact `main.rs` patch points (coordinator / lane 4)

1. Help text (`print_help`): add lines for `repl`, `studio`, `news`,
   `scanner`, `completion`, `about`, `embed`, `memory`, `verify`,
   `templates` (copy the `*_HELP` constants' first lines in
   wave10.rs), extend the `chat` line with `[--site=SITE]`, and add
   `doctor` to the `telegram` line.
2. Dispatch match in `main()`: add arms beside `chat`/`models`/
   `telegram`, each wrapped in `run_monitored` like the existing
   arms (section/operation/cause suggestions):
   - `"repl" => run_monitored(&bugs, Section::Gateway, None, EventKind::Gateway, "cli_repl", "REPL_FAILED", &[0], || wave10::repl_cli(cfg.clone(), &args))`
     (long-lived like serve/mcp if preferred: call directly; the
     wrapper op would sit open for the whole session — direct call
     is the better match, mirroring `serve`/`mcp`.)
   - `"studio" => … Section::Media, EventKind::Media, "cli_studio", "STUDIO_FAILED", || wave10::studio_cli(&args)`
   - `"news" => … Section::News, EventKind::News, "cli_news", "NEWS_FAILED", || wave10::news_cli(cfg.clone(), &args)`
   - `"scanner" => … Section::Scanner, EventKind::Scanner, "cli_scanner", "SCANNER_FAILED", || wave10::scanner_cli(&args, &bugs)`
   - `"completion" => … Section::Core, EventKind::Discovery, "cli_completion", "COMPLETION_FAILED", || wave10::completion_cli(&args)`
   - `"about" => … Section::Core, EventKind::Discovery, "cli_about", "ABOUT_FAILED", || { let d = cli_data_dir(&args); wave10::about_cli(cfg.clone(), &args, &d) }`
   - `"embed" => … Section::Gateway, EventKind::Gateway, "cli_embed", "EMBED_FAILED", || wave10::embed_cli(cfg.clone(), &args)`
   - `"memory" => … Section::Orchestration, EventKind::Tool, "cli_memory", "MEMORY_FAILED", || { let d = cli_data_dir(&args); wave10::memory_cli(&args, &d) }`
   - `"verify" => … Section::Orchestration, EventKind::Orchestration, "cli_verify", "VERIFY_FAILED", || wave10::verify_cli(&args)` — note verify exit 1 = criteria failed, so use `ok_codes &[0, 1]` if a failed verification should not record as an error particle.
   - `"templates" => … Section::Orchestration, EventKind::Discovery, "cli_templates", "TEMPLATES_FAILED", || wave10::templates_cli(&args)`
3. Telegram monitor allowlist in `main()`: add `"doctor"` to the
   `known` array so the operation is `telegram_cli_doctor`, not
   `telegram_cli_unknown`.
4. No Cargo.toml change: wave10.rs uses only crates already in
   `crates/unified/Cargo.toml` (`unified-media`, `unified-news`,
   `unified-scanner`, `unified-website`, `unified-orchestration`
   were already dependencies).
5. After wiring: rebuild, run `tests-live/wave11-cli/run.sh
   --strict` (all GAPs should flip to PASS) and re-run
   `tests-live/wave10-cli/run.sh` as the regression acceptance test.

## 5. Still unproven / not claimed

- Nothing here is reachable from the shipped binary until §4 lands;
  harness GAPs are the honest state before that.
- Website-model REPL/chat turns against a real signed-in/guest
  browser (no CDP browser in this environment); only the
  fail-closed refusals and selection logic are proven. Duck.ai /
  Gemma live turns remain Ali's one-browser manual proof.
- A real provider model calling the REPL read-only tools (echo
  never emits tool calls); the tool loop is proven via `/tool` and
  refusal paths, not via a live tool-calling model.
- `news fetch` success against a public feed (SSRF guard blocks
  local fixtures by design; parser proven offline), persistent
  news-store search/list/related/cluster, scanner `watch`, studio
  render progress, embeddings success (no embedding model
  configured), and anything on real Windows/PowerShell (completion
  script is generated, not executed there).
- Ctrl-C stopping generation without ending the REPL session
  (needs a signal handler; today Ctrl-C ends the process, history
  file is saved after every completed turn).
