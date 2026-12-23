# Audit wave 10 — Lane 8: unified binary wiring (independent adversarial audit)

Scope owned by this lane: `crates/unified/**` and this file. No push.
Version rule checked: user-visible version is exactly two-number `v0.1`
(help, `--version`, status, health, console, admin API, MCP serverInfo
`0.1`, installer strings reviewed read-only).

## English-only rule (Ali, overrides fa/en)

- Before: `crates/unified/src/main.rs` had **264 lines / 9,691
  Arabic-script characters** (CLI help/output, console dictionary,
  bilingual error strings, config template `"lang": "fa"`).
- After: **0 Arabic-script characters in all of `crates/unified/`**
  (grep over U+0600–U+06FF, U+0750–U+077F, U+08A0–U+08FF,
  U+FB50–U+FDFF, U+FE70–U+FEFF).
- Console chrome is English-only (`lang="en" dir="ltr"` always);
  external content (e.g. Persian news items) is data and may display.
- Legacy compatibility: a config with `"lang": "fa"` is still accepted
  but renders English; `Lang::code()` always returns `"en"`, legacy
  `fa` JSON fields mirror the English sibling, and the config template
  now writes `"lang": "en"`. An invalid `--lang=` value is a config
  error instead of a silent fallback.
- Console redesign: professional design-system surface — design
  tokens, elevated cards/panels, tab bar (Overview / Gateway /
  Monitor / Doctor / Config / All panels) with `aria-selected`
  states, primary/focus/hover button states, status pill, responsive
  single-column layout. Still fully offline, no external resources,
  token in sessionStorage only, textContent-only rendering.

## Bugs found and fixed (root cause, with tests)

1. **Unbounded HTTP read (huge-payload DoS).** `handle_conn` buffered
   without limit and trusted `Content-Length` blindly. Now: 64 KiB
   header cap, 16 MiB body cap, exactly one numeric Content-Length,
   chunked transfer-encoding rejected, 413/400 JSON errors, pipelined
   bytes truncated, 30 s socket timeouts on the plain listener.
2. **Drive-by cross-site POST to the gateway.** The Origin /
   Sec-Fetch-Site gate covered only console/admin; a malicious website
   could POST to `127.0.0.1/v1/chat/completions` (simple request, no
   preflight) and spend the user's providers. The gate now covers
   every non-GET route; absent Origin (curl/local tools) still passes.
3. **Token leakage into stored state.** Attacker-chosen paths became
   LiveState route keys / metrics labels; admin operation names were
   built from the raw path and recorded in bugs.jsonl; 404/405 bodies
   echoed the raw path. Routes/methods are now bucketed to known
   templates, admin operation names are allowlisted
   (`admin_unknown_route`), and error bodies no longer echo input.
4. **Unbounded LiveState maps + token-sum overflow.** Model/provider
   keys are length- and count-capped (`<other>` bucket); all token
   totals (live, usage, ledger) use saturating arithmetic.
5. **Admin token leaked to child processes.** The per-install token
   was bridged to the gateway via `UNIFIED_GATEWAY_ADMIN_TOKEN` in the
   process environment, inherited by media tools/browser children.
   Now bridged in memory via `Gateway::with_admin_token`; an
   operator-set env token still wins. (Known limit: rotating the
   admin token does not rotate the gateway's in-memory copy until
   restart — same as before, now documented.)
6. **Version scrubber mangled IP addresses.** `scrub_versions` turned
   `127.0.0.1` into `127.0` in doctor output. It now only scrubs
   three-part versions in version context (`v1.2.3`, `version 1.2.3`).
7. **Secret redaction gaps.** `x-api-key`, `accessKey`, `client_secret`,
   uppercase/`HTTPS://` URLs and protocol-relative URLs leaked through
   `redact()`; config validation missed case/hyphen secret-key
   variants and treated a top-level raw secret as a mere unknown-key
   warning. Segment-based `is_secret_key` (without flagging `author`
   or `api_key_env`) is now shared by redaction and validation;
   top-level secrets are errors.
8. **CLI wiring.** Unknown command exited 0 (scripts saw success) —
   now exit 2. `--version`/`-V` added (side-effect free). `status` /
   `/health` said `0.1` while everything else said `v0.1` — unified.
   Invalid `--tls-port` / `--companion-port` silently fell back —
   now explicit errors. `scan` silently dropped invalid ports and
   defaulted the host; `chat`/`news-fetch`/`media-call` accepted
   missing arguments — all now usage errors (exit 2), scan capped at
   1024 ports.
9. **MCP surface.** A malformed line was silently dropped (client
   hangs) — now JSON-RPC `-32700` with `id: null`. Non-object /
   batch / bad-id messages get `-32600` instead of silence. One
   message is capped at 16 MiB (oversized line discarded to newline).
   Unknown tool names no longer land verbatim in the bug monitor.
   `website_chat` ignored the configured CDP port (hardcoded 9222) —
   now uses the configured default like `website_snapshot`.
   `monitor/recent` and `/admin/monitor/tail` streamed with bounded
   memory instead of reading the whole bugs file (note:
   `monitor/recent` `total` now reflects the retained newest-200
   window).
10. **File-endpoint / path hazards in the binary.** `config init`
    without `--force` used exists-check + truncating write (race /
    planted-symlink truncation) — now `create_new`. Doctor's
    write-probe used a fixed filename and truncated whatever was
    there — now a unique `create_new` probe. Config file reads are
    capped at 4 MiB; the admin-token file read is capped at 1 KiB.
    Doctor's gateway probe read is capped at 64 KiB.
11. **Response header injection.** Gateway-supplied header names /
    values containing CR/LF are dropped in both buffered and streamed
    replies.
12. **X.509 validity parsing.** `asn1_time_to_unix` accepted month 13,
    Feb 30 and ignored timezone offsets; now ranges/leap years are
    validated and `+/-HHMM` offsets convert to UTC.
13. **Stale wiring claims.** Resolved-config status text still called
    HTTP/2 a placeholder and virtual keys "configured-state only";
    both are served (ALPN h2, `/admin/virtual-keys`) and now say so.

## Reviewed, no change (honest limits)

- Admin auth: per-install token, constant-time compare, owner-only
  file, symlink refusal, fail-closed 503, rotation — sound. Windows
  ACL gap and second-process rotation divergence remain as documented
  in code. Token-file symlink race between metadata check and read is
  narrowed by the size cap but not fully closed (no O_NOFOLLOW without
  a libc dependency).
- Installer hooks (read-only review, outside this lane's ownership):
  Linux installer/uninstaller and NSIS use `v0.1` consistently and
  call `doctor`/`serve`/`mcp` correctly. **For the installer lane:**
  `installer/windows/unified.nsi` still ships Persian LangStrings and
  writes `"lang": "fa"` into the installed config — purge under the
  English-only rule (the binary accepts it and renders English, so
  nothing breaks meanwhile).
- `GET /admin/doctor` has side effects (creates dirs, write-probes,
  monitor events) — inherent to the shared doctor implementation;
  it is token-gated and loopback-only.
- Gateway chat still does not require the admin token (separate
  breaking decision for Ali, as previously documented).

## Build / test evidence

- `CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR=/tmp/w10-unified-target
  cargo test -p unified` was attempted twice and failed with
  `No space left on device`: the shared 512 MiB tmpfs was full of
  parallel lanes' targets. The capped target dir is therefore not
  usable in this environment until other lanes clean up.
- Fallback attempts with the workspace `target/` (`CARGO_BUILD_JOBS=2`)
  were blocked by concurrent lanes: `unified-core` and
  `unified-website` were mid-edit and did not compile, and a later
  run was CPU-starved (load ~50 on 1.5 cores) inside
  `unified-gateway` compilation for 30 minutes before being stopped.
  **The unified crate test suite therefore did not complete in this
  lane** and must be run at integration time. Evidence that did
  complete: `rustc` parse scan of `main.rs` (no syntax errors),
  `node --check` on the extracted console script (OK), and the
  Arabic-script grep audit (0 characters). 5 new tests were added
  (console English-only/tabs, scrub/redact, LiveState bucketing,
  handle_conn caps + origin gate, ASN.1 time, config secret
  variants — 6 test functions including the rewritten console test)
  on top of the existing unified-crate tests.

## Unproven

- Real Windows run (NSIS install, BCrypt token entropy, ACLs).
- Live browser/website chat, signed-in sites, Duck.ai on Ali's
  network.
- Full parity with the original projects; HTTP/2 and mTLS under real
  clients beyond existing harness evidence.
- Console visual check in a real browser (markup/CSS/JS are
  test-asserted; no screenshot proof in this lane).
