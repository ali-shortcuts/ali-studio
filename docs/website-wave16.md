# Website models — wave 16 (native CDP/driver/drift/gates deepening)

Scope owned by this lane: `crates/website/**`, this file. Local
only, no GitHub, version stays `v0.1`. English only.

## Proof level (honest)

- **Fixture proof only in this wave; guest chat remains
  unproven live.** No CDP browser was already open in this
  environment (no Chrome/Edge process, no CDP port listening,
  probed read-only), and the one-browser rule forbids launching
  one: only the one already-open browser, one tab per site,
  session preserved, never a second browser, no login/CAPTCHA
  bypass, no fake accounts.
- Live state carried from earlier waves is unchanged and not
  re-claimed here: guest Gemma was proven live end to end in an
  earlier wave; Duck.ai answers HTTP 418 on this network (the
  site's own refusal, detected and failed fast, never resent or
  bypassed); the six login-gated/unmapped sites fail closed.
  `live_verified` stays `false` for every site.
- Everything below is proven by fixture tests (scripted
  transports, synthetic page state, synthetic tab lists, wire
  fixtures), not by a live site. Harness:
  `cargo run -j2 -p unified-website --example wave16_guest_check`
  (opens no browser, makes no network request).

## What deepened

1. **Native CDP wire layer** (`crates/website/src/cdp_wire.rs`,
   new, no external crates):
   - OS entropy (`/dev/urandom`, Windows `BCryptGenRandom`) for
     the WebSocket handshake key, per-frame masks, and agent
     frame codes. The old fixed mask, fixed handshake key, and
     FNV+nanosecond frame code were predictable.
   - SHA-1 `Sec-WebSocket-Accept` verification with exact `101`
     status and upgrade tokens (the old prefix check even
     matched status `1010`, and any local service returning
     `101` was trusted as the browser).
   - Strict RFC 6455 frame decoder: RSV bits, unknown opcodes,
     masked server frames, non-minimal length encodings,
     fragmented/oversized control frames, broken fragmentation,
     binary frames, and non-UTF-8 messages fail closed.
   - One strict HTTP/1.1 parser for every CDP HTTP call,
     replacing two duplicated `&str` dechunkers that could panic
     on a chunk boundary inside a UTF-8 sequence, silently
     truncate on chunk extensions, and panic truncating a body
     at a non-char-boundary. Conflicting `Content-Length` and
     `Transfer-Encoding` + `Content-Length` smuggling shapes
     are refused; head/body are bounded; payloads are strict
     UTF-8.
   - `WsClient::call` has an overall 60 s deadline and an
     event-flood cap (the per-read timeout alone let a
     drip-feeding endpoint wedge a turn forever); late/duplicate
     responses are never buffered as network evidence.
2. **One-browser tab discipline**:
   - `website_chat_evidence` no longer discovers the *first*
     page target and navigates it (that could hijack whatever
     tab Ali had open, including a sign-in tab). It plans the
     site's one tab exactly like the gateway transport: reuse
     the site tab without navigating, create only when none
     exists in that same browser.
   - `create_tab` only creates reviewed site URLs (never
     `javascript:`/`file:`/arbitrary), only falls back PUT→GET
     on method refusal (404/405/501) so a created-but-errored
     PUT cannot spawn a duplicate tab, and validates the
     returned target (bounds + loopback websocket).
   - `tab_matches_site` authority is exactly `host` or
     `host:443` with a DNS-shaped host: `duck.ai:443:443`,
     trailing-space, backslash, and control smuggling no longer
     match. `sanitize_url` strips controls/whitespace and caps
     length. Browser identity must start with a real
     Chromium-family prefix (`NotChromeEvil/1.0` is refused)
     and its websocket URL must be loopback.
3. **Gates and drift**:
   - Pre-dispatch gate names an ambiguous (multi) composer
     before typing; state reads are bounded (assistant text
     262144 chars with an explicit truncated flag, error/title/
     URL/banner actions capped) and an over-bound reply fails
     `BROWSER_ANSWER_TOO_LARGE` instead of truncating into a
     "complete" answer.
   - Fill/settle-verify require the exact prompt, not a
     substring of a larger composer value (a duplicated prompt
     must not send). Send candidates are counted per tier, not
     collected (bounded summary, exact ambiguity counts), the
     composer must be unique, and dialog/nav/header/aside
     chrome is never the send control. Exactly one enabled
     candidate in the best tier is clicked, exactly once.
   - Selector validation refuses the whole credential surface
     (hidden/email/tel type attributes, username, passcode,
     TOTP, verification-code), not only password fields.
   - Completion tracker: a done marker while busy/Stop is
     visible is contradictory evidence and never completes.
   - Banner gate classification bounds action-label evidence
     (16 labels, capped) and short-circuits long text by byte
     length.
4. **Exactly-once and gateway bounds**:
   - Flood bounds are judged before normalization allocates
     (1024 messages, 256 content parts, duplicate tool names
     refused, tool schemas ≤ 256 KB, role/tool-id shapes,
     conversation-id controls refused, content recursion
     bounded).
   - Oversized transport replies (> 1 MB) block as unknown
     outcome, never truncated into a final answer or tool
     call, never auto-resent.
   - Session registry is capped at 256; existing sessions are
     never evicted, only a new conversation beyond the cap is
     refused with zero transport contact.
   - Restored loop snapshots must carry a minted call-id shape
     (`call_<8 hex>_<seq>`, seq == steps), bounded counters,
     and well-formed history hashes.
   - `ChatOptions` timeouts are clamped (composer 5–300 s,
     reply 10–900 s); prompts are bounded at 1 MB on every
     entry path.
5. **Clean model names and monitor hygiene**:
   - Secret-shaped labels (API-key prefixes, GitHub/AWS/Slack/
     Google credential shapes, JWTs, long opaque tokens) never
     render as model names; label cleaning input is bounded.
   - Monitor events carry bounded single-line tokens only:
     no prompt/reply/tool text, no cookies, no secrets, even
     for hostile caller-supplied ids. Network evidence methods
     are known tokens only, URLs are sanitized, and a site
     refusal on a chat-API subdomain counts while suffix
     look-alikes never do.
   - Accessibility snapshot is bounded (20k AX nodes, depth
     128, 5k returned nodes), duplicate node ids keep the
     first, sensitive field values (password/OTP/secret/API
     key/token/credential) are redacted, and URL/title are
     sanitized inside the builder.

## Tests

Baseline before wave 16: 227 passed, 0 failed, 1 ignored
(`cargo test -p unified-website`, `CARGO_BUILD_JOBS=2`; the
shared `/tmp` tmpfs was full in this environment, so temp files
were redirected under the crate target dir — an environment
issue, not a test failure).

After wave 16: **247 passed, 0 failed, 1 ignored** (20 new
fixture tests), plus the `wave16_guest_check` example harness
(29 checks, all ok, no browser, no network).

## Remaining live proof (Ali's machine, one browser)

- Duck.ai guest turn in the one already-open browser (tab
  reuse, picker, send tiers incl. Send/Ask drift, stop-detach
  + stable text; HTTP 418 observed/refused exactly, never
  resent/bypassed).
- Gemma guest turn + follow-up in the same browser/profile.
- Real DOM drift check of the two builtin maps against current
  pages.
- DeepSeek/Arena manual sign-in by Ali, then live locator
  validation before any dispatch; G4F/T3 reviewed mapping;
  AskAI/Infinall owner gate decision.
