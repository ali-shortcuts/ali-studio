# Audit wave 11 — Lane 14: adversarial security/correctness audit (independent)

Scope: read-only audit of the wave-10 state; this lane edited only this file
and `tests-live/wave11-audit/**`. No code was fixed here; findings are for the
coordinator/other lanes, with file:line at audit time.

**Moving target (important):** other wave-11 lanes were editing during this
audit (2026-12-22 ~05:21–05:26 UTC). `crates/unified/src/wave11_api.rs`,
`crates/engines/`, `crates/skills/` and webchat section code appeared/changed
mid-audit, and line numbers in `crates/unified/src/main.rs` shifted. Findings
below were checked against the code as read; the live probe ran against the
wave-10 release binary (`target/release/unified`, built 04:58 UTC, `v0.1`).
Re-verify line numbers and the new `/api/v1/*` surface at integration.

**Headline:** no unauthenticated remote-code-execution or admin-auth bypass
was found. The loopback Host/Origin gate, per-install admin token, companion
pairing, news SSRF guard and monitor redaction are genuinely strong. The
residual risk concentrates in (a) the documented unauthenticated loopback
gateway, (b) unbounded concurrency/buffers around otherwise-capped paths,
(c) media subprocess trust boundaries, and (d) a few panic-on-hostile-input
spots. Nothing here is Critical; several Mediums should be fixed before any
release that claims hardening.

## Findings by severity

### Medium

**M1. Gateway chat/embeddings/models are unauthenticated on loopback
(known, documented decision — restated with live proof).**
Any local process (including another OS user on a shared machine, or a page
served from any `*.localhost` origin, which the Origin gate accepts) can call
`POST /v1/chat/completions` with no credential and spend the owner's provider
keys / send prompts upstream. Virtual keys only bite when configured
*required*; otherwise a missing or non-`sk-` credential takes the legacy path
(`crates/gateway/src/lib.rs:3182` `authorize_virtual_key`). Live probe:
unauthenticated echo chat → `200`; cross-origin POST → `403`; `Origin: null`
→ `403`; `Origin: http://evil.localhost:9999` passed the gate (failed later
validation, `400`). This is the documented Ali decision (audit-wave10
"Reviewed, no change"), but it is the largest standing exposure and should
stay explicit in release notes, ideally with an opt-in
`require_virtual_keys` default-once-keys-exist behaviour.

**M2. Unbounded connection threads; per-connection caps do not compose.**
Plain, TLS and companion listeners spawn one OS thread per accepted
connection with no concurrency limit (`crates/unified/src/main.rs:752`,
`:703`; `crates/website/src/companion_server.rs:73`). Each plain connection
may buffer 16 MiB; each h2 connection allows 64 streams × 32 MiB buffered
request body (`crates/gateway/src/tls.rs:2355`, `:2359`, `:2531`), and
`serve_h2` has no idle/handshake timeout after the 15 s TLS handshake, so
idle h2 connections pin a thread + tokio runtime indefinitely. The TLS
HTTP/1.1 fallback buffers the chunk-size line without a cap while waiting for
CRLF (`crates/gateway/src/tls.rs` `serve_http11`, chunked branch; 120 s
overall timeout only). Companion command queue is unbounded
(`companion_server.rs:44`, admin-gated producer, so lower risk). A local
process (or many drive-by fetches where Private-Network-Access allows) can
exhaust threads/memory despite every individual cap being correct. Fix:
semaphore/pool on accept, h2 idle timeout, cap chunk-size line, align
transport body cap with the handler's 16 MiB.

**M3. Media tool arguments can name arbitrary executables.**
`ffmpeg`/`ffprobe` resolution accepts an explicit path from tool args
(`crates/media/src/native.rs:136` `resolve_tool`), ingest accepts
`yt_dlp_path`/`yt_dlp`/`binary` (`crates/media/src/ingest.rs:29`), and studio
render accepts an espeak `program` from the project
(`crates/media/src/studio_render.rs` TTS branch). If these tools are ever
reachable by model-generated arguments (MCP/agent loop), that is arbitrary
program execution with the user's privileges, beyond the already-powerful
file read/write the media tools intend. `find_on_path` also honours empty
PATH entries (cwd) and Windows `Command::new("ffmpeg")` searches the current
directory. Fix: tool paths only from operator config/env, never tool args;
require absolute paths outside cwd; keep arg schemas free of binary fields.

**M4. Subprocess output unbounded; ffmpeg path has no timeout.**
`run_timeout` drains stdout/stderr with `read_to_string` and no cap
(`crates/media/src/native.rs:197-207`), so a spewing ffmpeg/yt-dlp (or a
hostile media file making it spew) OOMs the parent. `run_ffmpeg` passes
`timeout: None` (`native.rs:251`), so a hung ffmpeg hangs the caller forever.
Timeout kill only kills the direct child, not its process group, and drain
threads are detached on the timeout path. Fix: capped drain (keep head/tail),
default timeout everywhere, kill process group/tree.

**M5. Panic / unbounded read on hostile upstream or extension input.**
- Telegram transport: `read_to_end` with no size cap and a per-read (not
  total) 35 s timeout — slow-drip unbounded memory
  (`crates/telegram/src/bot_api.rs:197`). Its `dechunk` slices `&str` at
  attacker-chosen byte offsets (`bot_api.rs:215`), panicking on a
  non-char-boundary chunk size. Same dechunk shape in
  `crates/core/src/lib.rs:449` and `crates/gateway/src/tls.rs:2287`
  (gateway one operates on lossy text from its own handler, lower risk).
- Companion report: `signals.visible_text.truncate(6000)`
  (`crates/website/src/companion_server.rs:175`) panics when byte 6000 splits
  a multi-byte character — i.e. exactly for Persian page text from the paired
  extension. Thread dies, report lost. Fix: truncate on char boundary.
- Core lean HTTP client: `TcpStream::connect` with no connect timeout,
  `read_to_string` unbounded, headers interpolated without CRLF validation
  (`crates/core/src/lib.rs:409`). Reachable via orchestration
  `GatewayProvider` and the (currently unwired) alerts engine; ntfy
  Title/Click headers are only ASCII-checked, so CRLF in an event title is
  header injection into the webhook request (`crates/core/src/alerts.rs`
  ntfy branch).

**M6. Installer path validation is string-prefix based.**
Linux uninstaller validates manifest paths with shell `case "$path" in
"$PREFIX"/*)` (`installer/uninstall.sh`), which a manifest entry containing
`..` segments satisfies textually while pointing outside the prefix; the
prefix itself is never canonicalised, and install/uninstall follow symlinked
prefix/app-dir components (`[ -e ]` checks also miss dangling symlinks, after
which `cp` follows the link). The manifest is inside the owned tree, so this
needs a tampered manifest or pre-planted symlink — but the script's own
comment promises "a tampered manifest cannot delete outside it", which is
not currently true. NSIS side: protected-dir check is exact-equality only
(`installer/windows/unified.nsi` `CheckProtectedDir`), the ownership marker
is a plain file anyone can plant next to a copied `unified.exe`, and
`RMDir /r` on a tree containing a junction/reparse point is the classic
delete-through-link risk; reinstall keeps existing config/data (stale-state
surprise, documented). Fix: canonicalise prefix, reject `..`/symlink
components in manifest paths, refuse symlinked app dir, check reparse points
before recursive delete. (Code review only; no destructive probe was run.)

### Low

**L1. Header-gate edge cases.** Duplicate `Host`: first wins
(`header_value` find-first) — live probe: loopback-first + evil-second →
`200`, evil-first → `403`. No downstream proxy exists, so impact is minimal,
but duplicate Host/Origin/token headers should be rejected outright. HTTP/2
requests without `:authority` get a fabricated `Host: 127.0.0.1`
(`crates/gateway/src/tls.rs:2487`), so "every route requires a loopback
Host" is not literally true on h2 (rebinding browsers do send authority, so
this is defence-in-depth, not a bypass). `GET /v1/models` cross-origin is
allowed (no CORS headers, so browsers cannot read it; still an existence/
timing oracle). `*.localhost` origins are trusted (see M1).

**L2. Redaction gaps outside the bug monitor.** The monitor's
`redact_text`/`is_sensitive_key` are strong, but:
- `redact()` in `crates/unified/src/main.rs:2499` `scrub_url` keeps the URL
  **path**, so a token-in-path URL (e.g. `https://host/bot<token>/…`) leaks
  through `/admin/config`-style output; non-URL strings are not scrubbed at
  all (`"Bearer …"`, `token=…` under an innocent key), and bare `key`/`auth`
  are not secret key names there (`main.rs:2528`), unlike the monitor.
- Gateway `sanitize_message` (`crates/gateway/src/errors.rs:300`) covers far
  fewer shapes than the monitor redactor (`token=`, `password`, cookies,
  `ghp_…`, URL query strings survive); upstream error text is echoed to the
  (possibly virtual-key) client through it.
- Monitor `looks_like_secret` (`crates/core/src/bug_monitor.rs:1570`)
  exempts long tokens containing `-`, and a bare Telegram-shaped token
  (`<digits>:<35 chars>`) is not recognised by the monitor redactor (the
  telegram crate's own `redact_token_like` covers its errors; anything else
  recording free text would leak it).
- Outbound URL parse errors echo the full URL including query
  (`crates/gateway/src/tls.rs` `parse_url`); `build_request`
  (`tls.rs:786`) interpolates path/host/headers without CRLF checks, so a
  config base_url or provider key containing CRLF is request-splitting
  toward the provider (operator-supplied, hence Low).

**L3. SSRF guard is strong; residual gaps are exotic.** News fetch validates
scheme/host/port, rejects if *any* DNS answer is blocked, connects to the
validated IP, re-validates redirects, caps body/timeout
(`crates/news/src/fetch.rs:88`, `:145`, `:171`). Gaps: IPv6 forms embedding
IPv4 are not unwrapped except `::ffff:` mapped — NAT64 `64:ff9b::a9fe:a9fe`,
6to4 `2002:…`, Teredo `2001:0:…`, documentation `2001:db8::/32` and discard
`100::/64` pass `check_ip`. Feed URL path / ETag / user-agent are
interpolated into the request without CRLF validation (publisher/operator
input). Alerts Telegram `api_base` may be plain `http://` to any host,
sending the bot token in clear (`crates/core/src/alerts.rs:852`; validation
at `:475` only checks the scheme prefix) — unlike the telegram crate, which
pins https/loopback. Scanner CLI `scan` calls the raw scanner, bypassing the
loopback-only `TargetPolicy` default in `crates/scanner/src/depth.rs:34`
(operator's own CLI, intentional, but the policy claim should not be read as
covering the CLI).

**L4. English-gate bypass surface (gate itself passes — see Verified).**
Binary scanning only fails on Arabic-script *clusters* (≥2 words or ≥7
letters within 512 bytes; UTF-16LE needs ≥3 letters plus a space or Latin
letter). Probe with synthetic files confirmed: two 3-letter Arabic words
>512 bytes apart in a binary → PASS; a 5-letter UTF-16LE word with no
space/Latin → PASS. That is the documented anti-false-positive trade-off,
but "not one letter" is therefore a cluster claim, not a literal one.
`--source` surfaces omit `webchat/`, `companion/` and crate sources,
relying on the dist scan to catch shipped text; the NSIS payload is
compressed and cannot be string-scanned (acknowledged in the gate docstring).
`scan_archive` reads whole members into memory (a hostile archive is a
memory DoS against the gate itself). The XOR+hex `encoded_text` tables
(`crates/core/src/encoded_text.rs`) are an intentional, documented encoding
of fa/ps *data* tables; whether that satisfies the owner's rule in spirit is
Ali's call, not a code bug — flagging so it is a conscious decision.

**L5. Companion/admin token-file edges.** Companion lockout (10 failures →
60 s) is triggerable by any local process that can pass Host/Origin shape,
denying the real extension (availability only). Companion persist uses a
fixed temp name with truncate-and-follow-symlink and mode only on creation
(`crates/website/src/companion_auth.rs` `write_private`/`persist`), and
`load_or_create` races between two processes (last writer wins; the shown
code may be dead). Admin `ensure_private_dir` chmods an existing directory
named `data`/`.unified` following symlinks (`crates/unified/src/main.rs`
`ensure_private_dir`). Windows ACL gap and second-process rotation
divergence remain as already documented in code/audit-wave10. No rate limit
on admin-token guessing (256-bit token; irrelevant).

**L6. Misc correctness/resource notes.**
- `AssetLibrary::scan` is unbounded (entries/depth) and `total_bytes` sums
  with plain `+` (overflow panic in debug, wrap in release)
  (`crates/media/src/studio_assets.rs:59`). Symlinked dirs are not followed
  (good); the root itself may be a symlink.
- Webchat history (including attachment text/base64, capped) persists in
  `localStorage`, and the virtual key is sent to whatever base URL is in
  settings (`webchat/app.js`); markdown rendering escapes before
  `innerHTML` and the calculator is a real parser (no `eval`) — checked, OK.
  CSP allows `connect-src http://127.0.0.1:*` (any local port) — only
  matters if an XSS is ever introduced.
- Config: unknown provider fields are silently ignored (no
  `deny_unknown_fields`), so a raw `api_key` in a provider object is neither
  used nor flagged; top-level raw secrets *are* errors (wave-10 fix).
  Nested secret validation is otherwise top-level only.
- Unsafe deserialization: none found. JSON via serde_json (recursion-limited),
  hand-rolled RSS/OPML parsing with no external entities/DOCTYPE expansion,
  no bincode/yaml/object deserialization in the audited crates. `unsafe` is
  limited to BCryptGenRandom FFI for token entropy (admin + companion +
  virtual keys), fail-closed.

## Verified claims (sample of wave-10 / BUILD-REPORT)

Live probe (`tests-live/wave11-audit/probe_http_gates.py`, wave-10 binary,
scratch config/data): health `200`; evil/missing Host `403`; admin without
token `401`, with token `200`; `/admin%2fconfig`, `/chat/../admin/config`,
`//admin/config`, `/chat/../../etc/passwd` all `404` (no traversal/encoding
bypass; exact-match routing); cross-origin and `null`-origin POST `403`;
oversized Content-Length `413`; chunked `400`; duplicate Content-Length
`400`; userinfo Origin trick `403`; `/metrics` and `/admin/virtual-keys`
without token `401`; admin token absent from `bugs.jsonl`. Admin token file
created `0600` in a `0700` data dir.

Code-verified: 64 KiB header / 16 MiB body caps and single-Content-Length
framing (`main.rs:913`); Origin/Sec-Fetch gate on console/admin **and** every
non-GET route; route/method bucketing and allowlisted admin operation names
(no attacker path in monitor/metrics); LiveState caps + saturating token
arithmetic; admin token bridged in memory, not via environment
(`main.rs` serve, `Gateway::with_admin_token`); MCP 16 MiB line cap with
`-32700`/`-32600` replies (`main.rs:1717`); `config init`/`create_new`,
unique doctor probe, 4 MiB config / 1 KiB token read caps; response-header
CR/LF filtering in buffered and streamed replies; segment-based
`is_secret_key` shared by redaction/validation; 0 Arabic-script characters
in `crates/unified/` at audit time; companion auth (160-bit code, hash-only
storage, constant-time digest compare, Host/Origin/extension binding,
lockout); news SSRF guard as described in L3; webchat assets exact-match
allowlist with CSP/nosniff/no-referrer (`crates/unified/src/wave10.rs:156`).

English gate: `python3 scripts/english-gate.py --all` → **PASS, 0 findings**
(run read-only at audit start; ~43 s). Dist checksums verify
(`dist/SHA256SUMS.txt` and `dist/windows/SHA256SUMS.txt`, `sha256sum -c` OK
from inside each directory).

## False / unproven claims

- **No false claim found** in the sampled wave-10 fixes; each checked item
  above matches the code/binary. Two wave-10 statements need the L1/L4
  qualifiers: "every route requires a loopback Host" (h2 missing-authority
  fabrication) and the English-only "not one letter" (cluster threshold +
  encoded data tables).
- **Unproven here (not re-run):** the 1056-test count (1111 `#[test]`
  attributes exist outside ali-studio at audit time, but wave-11 lanes added
  tests mid-audit and this lane did not run the suite — concurrent edits);
  Windows install/run/uninstall, BCrypt entropy and ACLs; signed-in website
  chat / Duck.ai on Ali's browser+network; real Telegram Bot API; NSIS
  payload contents beyond source+input gating; media 178/179 live tools.
  BUILD-REPORT-FA already labels these unproven; that labelling is accurate.
- The new wave-11 `/api/v1/*` screen APIs, `crates/engines` and
  `crates/skills` were still being written during this audit and are **not**
  covered by the verdicts above, beyond noting `/api/v1/*` is routed through
  the same admin-token gate in `admin_route` as read at 05:23 UTC. They need
  their own audit pass at integration, especially any studio/scanner/news
  mutation endpoints and the engines subprocess runner.

## Suggested fix order for the coordinator

1. M5 panics/unbounded reads (small, exact fixes; Persian-text panic is
   user-visible).
2. M2 accept concurrency + h2 idle timeout (one semaphore + timeouts).
3. M3/M4 media subprocess boundary (config-only tool paths, capped drain,
   timeouts, process-group kill).
4. M6 installer canonicalisation/manifest validation.
5. L2 redaction unification (reuse monitor redactor in `redact()` and
   gateway `sanitize_message`; scrub URL paths).
6. M1 decision: keep documented, or require virtual keys once any exist.
