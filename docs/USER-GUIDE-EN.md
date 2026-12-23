# unified v0.1 — User Guide (English)

> **Provisional name.** `unified` is a working name only; no public name or
> release has been decided. This guide describes only what **v0.1** actually
> does today, including what is **not** proven yet. The shipped product
> is English only (enforced by `scripts/english-gate.py`).

**Contents:** [1. Install](#1-install) · [2. First run](#2-first-run) ·
[3. Connect a website (one browser, one tab)](#3-connect-a-website--one-browser-one-tab) ·
[4. Gateway (OpenAI / Anthropic)](#4-gateway--openai--anthropic-examples) ·
[5. MCP](#5-mcp-usage) · [6. Bug monitor file](#6-bug-monitor-file) ·
[7. Uninstall](#7-uninstall--removes-everything) ·
[8. Troubleshooting](#8-troubleshooting)

---

## 1. Install

### Linux (installer v0.1)

```sh
tar -xzf unified-v0.1-linux-x86_64.tar.gz
cd unified-v0.1-linux-x86_64
./install.sh                              # default prefix: ~/.local
./install.sh --prefix=/opt/unified-prefix # or any prefix you choose
```

No root needed. The installer creates only these paths (relative to the
prefix) and records every one of them in a manifest:

| Path | What it is |
|---|---|
| `bin/unified` | The binary |
| `share/unified/config/unified.json` | Default config (built-in `echo` provider, port 8787) |
| `share/unified/data/` | Data home: bug log, memory, TLS certificates |
| `share/unified/README.md` | Installer guide (English) |
| `share/unified/uninstall.sh` | Full uninstaller |
| `share/unified/manifest.txt` | Exact list of everything the install created |

If a previous version exists in the same prefix, the installer removes it
completely first, so no stale files remain. If `bin/unified` already exists
but does not belong to this installer (no manifest), the installer refuses
to overwrite it.

### Windows — real setup built, not yet proven on real Windows ⚠️

The real NSIS setup exists: `dist/windows/unified-v0.1-windows-x86_64-setup.exe`
(per-user install to `%LOCALAPPDATA%\unified`, no admin, Windows 10+ 64-bit;
Start-menu shortcuts and an "uninstall program" entry; uninstall removes the
binary, config, data/logs/tokens, shortcuts, and its own registry keys).
SHA256: `4571d24184cad570560e59b7a8262032698d65bca79c247254237f7d2ea862f4` (also in `dist/windows/SHA256SUMS.txt`).
**Honest state:** it has **not** been installed or run on real Windows yet,
it is **unsigned** (SmartScreen may warn — only run it if the hash matches),
and its media crate was built at opt-level=0 (slower; to be rebuilt on a
high-RAM machine before a final release).

**Owner test steps:** 1) verify the hash with `Get-FileHash` in PowerShell;
2) run the setup, keep the default folder and the "run doctor" tick;
3) `cd $env:LOCALAPPDATA\unified`, run `.\unified.exe doctor`, keep the JSON;
4) run `.\unified.exe serve`, check `curl.exe http://127.0.0.1:8787/health`
(expect `{"ok":true,"tool":"unified","version":"0.1"}`), stop with Ctrl+C;
5) uninstall from Settings → Apps, then verify the install folder, Start-menu
folder and `HKCU:\Software\unified` / Uninstall registry keys are gone.
Full checklist: `../installer/README.md`.

### Build from source (developers)

```sh
cd ~/workspace/projects/unified-rust
~/.cargo/bin/cargo build --release --target-dir target
./target/release/unified doctor
```

Prerequisite: the media section links Ali Studio as a path dependency, so
that sibling checkout must exist at the relative path in
`crates/media/Cargo.toml`. The project is not yet fully self-contained.

---

## 2. First run

Set the data home **inside the install tree** so logs and memory are removed
by uninstall too, then check the status:

```sh
export UNIFIED_HOME="$HOME/.local/share/unified/data"
export PATH="$HOME/.local/bin:$PATH"     # if not already on PATH

unified doctor        # health checks (add --json for JSON)
unified chat salam    # first chat — built-in echo provider, model echo-1
unified sites         # website-model sites and their honest state
unified media-tools   # the 179 native media tools
unified               # help: every command
```

> ⚠️ Without `UNIFIED_HOME`, the tool creates a `.unified/` folder in the
> current directory for its bug log and memory, and the uninstaller will not
> touch it (it prints the path so you can delete it yourself).

All commands:

```
unified serve [--config=FILE] [--tls ...]   gateway HTTP+HTTPS + companion endpoint
unified console [--port=N]                  web console (English) + admin API
unified admin-token show|rotate|path        per-install admin token
unified config init|show|validate|path      config template / checks
unified tls-self-signed [--out-dir=DIR]     local CA + certificate files
unified mcp                                 MCP server on stdio (192 tools)
unified doctor [--json]                     health checks: config, gateway (incl. virtual_keys/embeddings/http2), website, media, news, scanner, storage
unified sites                               website-model sites (fail-closed where unmapped)
unified media-tools                         179 native media tools
unified media-call <tool> [json]            dispatch one media tool natively
unified scan <host> [ports]                 network scan (default 127.0.0.1; 80,443,8080,8787)
unified news-fetch <url>                    fetch + parse a news feed
unified chat <prompt>                       gateway chat via echo provider
unified dag-demo                            orchestration DAG demo
```

The six native sections: **gateway** (NexaRoute role), **orchestration**
(Matrix role), **website** (MaxRouter role), **media** (Ali Studio core),
**news** (afghanistan-news backend role), **scanner** (mr-scanner core role).

---

## 3. Connect a website — one browser, one tab

**The golden rule, learned on a real machine: a second browser = Security
Verification. Cookie pasting did not work on any site and is deprecated —
you will never be asked to paste a cookie.**

How it works:

- Only **one** browser stays open, with a **persistent dedicated profile**.
- Each site has **one tab** in that browser. Connecting finds and reuses the
  existing tab and its signed-in session; a new tab is created only if none
  exists for that site.
- The profile/session is **persistent** and never reset between connections.
  Disconnecting closes and deletes nothing.
- If a site wants sign-in, a captcha, or security verification, the tool
  only detects and reports it — **you complete it yourself in that same
  tab**. The tool never bypasses verification, solves captchas, or signs in
  automatically.

### Step by step (Windows Chrome/Edge)

A normally-opened Chrome (default profile, no `--remote-debugging-port`)
cannot be attached to later, and new Chrome versions ignore the debug port
for the default profile. So use a **dedicated persistent profile**, opened
once and kept open:

```
"C:\Program Files\Google\Chrome\Application\chrome.exe" --remote-debugging-port=9222 --remote-debugging-address=127.0.0.1 --user-data-dir="%LOCALAPPDATA%\Unified\one-browser-profile" --no-first-run --no-default-browser-check about:blank
```

Edge works the same way with its own path:

```
"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe" --remote-debugging-port=9222 --remote-debugging-address=127.0.0.1 --user-data-dir="%LOCALAPPDATA%\Unified\one-browser-profile" --no-first-run --no-default-browser-check about:blank
```

1. Run that command once (or make it a desktop shortcut target) and **keep
   that window open**. The debug port is bound to `127.0.0.1` only — not
   reachable from the network.
2. In that window, open each site in its own tab and sign in **once**, by
   hand, in that tab. Complete any security verification/captcha there too.
3. From then on the tool attaches to that same browser (port `9222`) and
   reuses the same tabs and sessions. It never opens a second browser.
4. If the browser is closed, reopening with the **same** `--user-data-dir`
   restores the sessions. **Do not delete the profile**, or sign-ins start
   from zero. Do not mix this dedicated browser with your everyday Chrome.

There is also a **companion extension** (`companion/`) for reporting tabs and
page state (ready / needs sign-in / security verification / captcha) from
your already-open everyday Chrome. **Pairing is mandatory:** `unified serve`
starts its loopback endpoint (`127.0.0.1:17321`; `--no-companion` disables,
`--companion-port=N` moves it) and prints a one-time pairing code the first
time — only its hash is stored. Enter that code once in the extension popup.
Unpaired or wrong-code requests get **401**, web origins **403** (live-proven
by curl). Honest limits: the extension alone does not drive chat (no
typing/sending; that needs the CDP path above), rotate/revoke of the pairing
code currently exist only in the `companion-endpoint` developer binary (not
yet a `unified` subcommand or in the v0.1 installer), and installing the
extension in your everyday Chrome/Edge is not proven yet.
See the companion notes in the source tree.

### Which sites work today?

| Site | State |
|---|---|
| ✅ `gemma` | **Guest chat live-proven**, including first attempt on a fresh cold profile (reply `WAVE7-OK`, guest POST 200) |
| ⚠️ `duckai` | Composer/send proven; chat refused with **HTTP 418** on the test browser/network — needs proof on your normal Chrome/Edge + network |
| 🔒 `deepseek` | Login-gated; guest chat fails closed; sign-in is manual in its tab |
| 🔒 `g4f`, `askai`, `t3-chat`, `infinall`, `arena` | **Fail closed** (`BROWSER_MAPPING_REQUIRED`) until mapped from a manual signed-in session — no fake models, selectors never guessed |

Chat through a site via MCP (see §5): tool `website_chat` with
`{"site":"gemma","prompt":"..."}` (optional `debug_port`, default `9222`).

> ⚠️ Honest state: Gemma guest chat and the companion pairing auth are
> live-proven in the build environment, and unmapped sites expose only a
> read-only snapshot (`dispatch_allowed:false`). Real Chrome/Edge attach
> and the companion extension on your Windows machine are **not proven
> yet** — that proof can only happen on your machine.

---

## 4. Gateway — OpenAI / Anthropic examples

Start the gateway (binds `127.0.0.1` only, default port **8787**):

```sh
unified serve --config="$HOME/.local/share/unified/config/unified.json"
curl http://127.0.0.1:8787/health
curl http://127.0.0.1:8787/v1/models
```

**OpenAI shape** — `POST /v1/chat/completions`:

```sh
curl http://127.0.0.1:8787/v1/chat/completions \
  -H 'Content-Type: application/json' \
  -d '{"model":"echo-1","messages":[{"role":"user","content":"salam"}]}'
```

Any OpenAI-compatible client can point at `http://127.0.0.1:8787/v1` and
use model `echo-1` (or a model from a provider you configure).

**Anthropic shape** — `POST /v1/messages`:

```sh
curl http://127.0.0.1:8787/v1/messages \
  -H 'Content-Type: application/json' \
  -d '{"model":"echo-1","max_tokens":256,"messages":[{"role":"user","content":"salam"}]}'
```

Responses name the provider that actually served the request (`x_provider`).
An unknown model, or all providers failing, returns an honest **502** —
never a fabricated answer. Routing is by priority (lower first) with
failover to the next provider serving the same model and a circuit breaker
(opens for 60s after 3 failures).

**Streaming:** add `"stream": true` to either shape and the reply arrives as
incremental SSE (`text/event-stream`), translated chunk by chunk between the
OpenAI and Anthropic dialects (tool calls included) and flushed as upstream
chunks arrive — the first chunk reaches you before the upstream finishes.
Failover is only possible before the first chunk; disconnecting cancels the
upstream request. A usage ledger (`usage.jsonl` beside `bugs.jsonl`) records
provider, fallback chain, tokens and cost per request — never prompt text.

**Admin token + console:** `unified console` serves an English web console at
`http://127.0.0.1:8787/console`. The `/admin/*` API (status, doctor, config,
usage, monitor, …) requires the **per-install admin token**, created on first
run in the data dir as an owner-only file; send it as header
`X-Unified-Token` (or `Authorization: Bearer …`). Get it with
`unified admin-token show`; `unified admin-token rotate` issues a new one and
the old token stops working immediately (live-proven). Without/with a wrong
token, `/admin/*` returns **401**; gateway chat routes stay token-free on
loopback. Never share the token or put it in the config file.

### HTTPS (live-proven)

```sh
# Option A: ephemeral self-signed (clients need curl -k)
unified serve --tls
curl -k https://127.0.0.1:8788/health

# Option B: local CA you can verify properly
unified tls-self-signed
unified serve --tls-cert=.unified/tls/cert.pem --tls-key=.unified/tls/key.pem
curl --cacert .unified/tls/ca.pem https://127.0.0.1:8788/health
```

HTTPS serves the same endpoints on port **8788** (HTTP port + 1, or
`--tls-port=N`). Proven live: all endpoints over HTTPS with `-k` and with
`--cacert` verification, outbound HTTPS to a local upstream verified, and an
invalid certificate rejected. **Not proven yet:** public-internet egress
from the build environment, a real public CA certificate, HTTP/2.
Keep private keys (`key.pem`, `ca-key.pem`) secret; they are written
owner-only on Unix.

**mTLS (optional client certificates):** add
`--tls-client-ca=client-ca.pem --tls-require-client-cert` to the serve
command (or set `tls.client_ca_path` / `tls.require_client_cert` in config)
and HTTPS clients must present a certificate chaining to that CA. Without
`--tls-require-client-cert`, anonymous clients are allowed but an invalid
certificate is still rejected; requiring a cert with no client CA configured
fails loudly instead of serving unchecked. Accept/reject behaviour is proven
in integration tests; it has not been exercised on your machine yet.

### Configure a real provider

Config is JSON: `--config=FILE`, else `./unified.json`, else built-in
defaults (port 8787, one `builtin-echo` provider serving `echo-1`).

```json
{
  "port": 8787,
  "providers": [
    {
      "id": "my-provider",
      "kind": "openai",
      "base_url": "http://127.0.0.1:11434",
      "api_key_env": "MY_PROVIDER_API_KEY",
      "models": ["some-model"],
      "priority": 10,
      "enabled": true
    }
  ],
  "news_feeds": []
}
```

Provider `kind` is `echo`, `openai`, or `anthropic`. The API key is read
from the environment variable named by `api_key_env` — **never put a key in
the config file**.

### Wave 6–8 features, console and doctor

What the wave 6–8 rounds added, with the honest state of each:

| Feature | State |
|---|---|
| Incremental SSE streaming + usage ledger (`usage.jsonl`, cost map) | ✅ live-proven end to end; first chunk before upstream finishes, disconnect cancels upstream |
| Per-install admin token + English console (`/console`) | ✅ live-proven; token in `sessionStorage` only, sent as `X-Unified-Token` |
| mTLS client certificates, companion pairing auth | ✅ proven (integration tests / curl); not yet on the owner's Windows machine |
| Exact response cache + singleflight, PII/secret guardrails, routing strategies, same-priority rotation | ✅ modules tested (rotation live 4/4, default off); some config wiring still pending |
| **Virtual keys** (`sk-…` + team budgets) and **embeddings** (`/v1/embeddings` core) | ⚠️ tested native modules; HTTP ingress wiring is still pending — config + doctor below report the configured state, they do not claim enforcement/serving |
| Monitor issues/trace waterfall, `/metrics`, alert rules (webhook/ntfy/Telegram), prompt versions | ✅ in the one `bugs.jsonl` monitor; alert channels are user-configured only |
| Orchestration HITL resume, budget ledger, episodic/vector memory; news full-text + SimHash clusters; scanner cert-expiry/uptime watch; media subtitle/dub pipeline | ✅ implemented/tested; real dub speech and live publisher extraction unproven |
| **HTTP/2** | ✅ served on the HTTPS listener via ALPN `h2` with `http/1.1` fallback (wave 9) |

The three gateway feature sections are recognised in `unified.json`
(all default **off**; `unified config init` writes them disabled):

```json
{
  "virtual_keys": { "file": ".unified/keys.json", "required": false },
  "embedding_models": [
    { "provider": "my-provider", "model": "nomic-embed-text",
      "kind": "ollama" } ],
  "http2": { "enabled": false }
}
```

Rules: raw keys/secrets never belong in the config (virtual keys live
only as hashes in the keys file, owner-only); an embedding model must
be declared explicitly with its provider — undeclared/chat-only models
fail closed, never guessed; `http2.enabled=true` only records the
request, doctor warns that HTTP/2 is not served yet.

`unified doctor [--json]` (same checks at
`GET /admin/doctor`) now also reports `gateway.virtual_keys`,
`gateway.embeddings` and `gateway.http2`: off-by-default, keys-file
presence/count/permissions/corruption (never raw keys), declared
embedding models and disabled providers, and the honest HTTP/1.1-only
status. Exit codes: `0` all pass, `1` warnings only, `2` failures.
`unified config show` prints the resolved sections with secrets
redacted; `unified config validate` rejects malformed sections and
secrets in them.

---

## 5. MCP usage

`unified mcp` is an MCP server on **stdio** with **192 tools**: 13 unified
tools plus Ali Studio's 179 native media tools (all dispatchable in-process;
**178/179 live-passed** across the wave 4–7 proof runs — only
`remotion-render` remains blocked on the owner's licence declaration, which
is not bypassed; a refusal returns an honest structured error). Wave 7 also
made `caption`, `loudness`, `scene-detect` and `silence-trim` native
(Rust + system ffmpeg, no Python) and proved `ingest` on a CC0 direct file;
site extractors (YouTube etc.) are implemented but not live-proven.

Register it in your MCP host (Magpie / OpenCode / DeepSeek Harness style
config — exact file differs per host) as a stdio server:

```json
{
  "mcpServers": {
    "unified": {
      "command": "unified",
      "args": ["mcp"]
    }
  }
}
```

The 13 unified tools:

| Tool | Arguments | Description |
|---|---|---|
| `unified_status` | — | Status of all six sections |
| `gateway_models` | — | List gateway models |
| `gateway_chat` | `{model, prompt}` | Chat via the gateway (default `echo-1`) |
| `website_sites` | — | Website sites and mapping state |
| `website_chat` | `{site, prompt, debug_port?}` | Website-model chat; fails closed while unmapped |
| `orchestration_verify` | `{result, criteria[]}` | Verify against `contains:` / `min_len:` criteria |
| `memory_remember` | `{category, text, source}` | Store a provenance memory |
| `memory_recall` | `{needle}` | Recall memories containing the needle |
| `news_parse` | `{xml, source}` | Parse RSS/Atom XML into items |
| `news_fetch` | `{url}` | Fetch and parse a feed |
| `scanner_scan` | `{host, ports[]}` | Scan host ports (default 80, 443) |
| `media_doctor` | — | Ali Studio native doctor + tool count |
| `media_tools` | — | Ali Studio native tool catalogue |

Media tools are named `ali-studio/<tool>` (e.g. `ali-studio/probe`) and can
also be called directly from the CLI:

```sh
unified media-call ali-studio/probe '{"input":"in.mp4"}'
```

Raw JSON-RPC smoke test:

```sh
printf '%s\n%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}' \
  '{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}' \
  | unified mcp
```

---

## 6. Bug monitor file

Every failure the tool records goes into **one append-only file**:

```
$UNIFIED_HOME/bugs.jsonl        (default: ./.unified/bugs.jsonl)
```

Each line is one JSON record: `{"ts_ms":..., "section":..., "code":...,
"detail":...}`. Failed MCP tool calls are recorded automatically, and
`unified doctor` reports how many bugs are recorded (`bugs_recorded`).

**When something goes wrong, send that whole file back** — diagnosis should
not depend on describing the error from memory. Do not edit it first; the
exact error codes (e.g. `SITE_REFUSED_HTTP_418`,
`BROWSER_MAPPING_REQUIRED`) are the useful part.

---

## 7. Uninstall — removes everything

```sh
"$HOME/.local/share/unified/uninstall.sh" --yes
```

**Uninstall removes completely everything the tool created:** the binary,
config, data, bug log, memory, TLS certificates, the manifest, and the
uninstaller itself; folders the installer created are removed once empty.
Nothing of `unified` remains in the prefix. Folders/files that existed
before install or belong to other programs are never touched.

Two things to know:

- **Do not keep personal files inside `share/unified`** — that tree is
  removed as a whole. If you edited the config and want to keep it, copy it
  out before uninstalling.
- If you ran the tool **without** `UNIFIED_HOME`, a `.unified/` folder may
  exist in the directory you ran it from; the uninstaller does not delete
  that (it prints the path) — delete it yourself for a fully clean removal.
  The dedicated browser profile (`%LOCALAPPDATA%\Unified\one-browser-profile`
  on Windows) is also yours to delete if you want the signed-in sessions
  gone.

On Windows, uninstalling from Settings → Apps ("unified v0.1") is designed
to remove the binary, config, data/logs/tokens, shortcuts, and its own
registry keys completely — that flow is built but **not yet proven on real
Windows** (see the owner test steps in §1). Copy `data\bugs.jsonl` out
before uninstalling if you hit a problem.

---

## 8. Troubleshooting

| Symptom | What it means | What to do |
|---|---|---|
| **Security Verification / captcha** on a site | The site does not trust this browser session yet — usually because a **second browser** or a fresh profile was used | **Complete it yourself in that same tab**, in the one dedicated browser. Never open a second browser to "try again" — that is what triggers it. The tool will not bypass it |
| Site asks to **sign in** again | Session expired, or the profile was deleted/reset | Sign in once, by hand, in that site's tab in the dedicated browser. Keep the same `--user-data-dir` forever; do not delete the profile |
| Asked to **paste a cookie** | Old instructions | **Cookie pasting is deprecated** — it did not work on any site. Use the signed-in tab in the one browser instead |
| `BROWSER_MAPPING_REQUIRED` | That site has no reviewed selector map yet; the tool **fails closed** on purpose | Nothing to fix on your side — it needs manual mapping from a signed-in session. No fake model is offered |
| `SITE_REFUSED_HTTP_418` (Duck.ai) | Duck.ai refused the chat on that browser/network (proven on the test network) | Try in your normal Chrome/Edge + your network, in the one dedicated browser tab; if it still refuses, send `bugs.jsonl` |
| Tool cannot attach to the browser | Browser was opened normally, without `--remote-debugging-port=9222`, or with the default profile | Close it and reopen with the exact dedicated-profile command in §3, then keep that window open |
| Gateway port already in use | Another `unified serve` (or another program) holds 8787/8788 | Stop the other process, or set another `"port"` in the config |
| `curl https://...` certificate error | Self-signed certificate is not trusted by default | Use `curl -k` for the ephemeral cert, or the local CA flow (`unified tls-self-signed` + `--cacert`) in §4 |
| Model not found / **502** from gateway | Unknown model, or every provider for it failed | Check `GET /v1/models` and `unified doctor`; check the provider config and that its `api_key_env` variable is set |
| `/admin/*` or console returns **401** | Missing/wrong/rotated admin token | `unified admin-token show` and paste the current token into the console; if it may have leaked, `unified admin-token rotate` (old token dies immediately) |
| Companion extension shows unpaired / **401** | Pairing code not entered, or pairing revoked | Enter the one-time code printed by `unified serve` in the extension popup; rotate/revoke currently need the `companion-endpoint` developer binary |
| HTTPS client rejected with mTLS on | No client certificate, or it chains to another CA | Present a cert issued by the configured `tls.client_ca_path` CA, or drop `--tls-require-client-cert` |
| Something else broke | — | Run `unified doctor`, then **send the whole `bugs.jsonl` file** (§6) |

---

## Research notes

Design research behind the sections:
[gateway](research/gateway-patterns.md) ·
[orchestration](research/orchestration-patterns.md) ·
[MCP + browser](research/mcp-browser-patterns.md) ·
[media](research/media-patterns.md) ·
[news + scanner](research/news-scanner-patterns.md) ·
[observability + runtime](research/observability-runtime-patterns.md)

---

*Version: exactly **v0.1** (two numbers) everywhere. Nothing is published —
no push, rename, or release without the owner's explicit approval.*
