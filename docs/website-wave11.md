# Website models — wave 11 (agent-brain readiness)

Scope owned by this lane: `crates/website/**`,
`tests-live/wave11-website/**`, this file. Local only, no GitHub,
version stays `v0.1`. English only.

## Proof level (honest)

- **Fixture proof only in this wave.** No CDP browser was already
  reachable in this environment (loopback 9222/9223 probed
  read-only, nothing listening), and the one-browser rule forbids
  launching one: only the one already-open browser, one tab per
  site, session preserved, never a second browser, no verification
  bypass, no fake accounts.
- Live state carried from earlier waves is unchanged and not
  re-claimed here: guest Gemma proven live end to end; Duck.ai
  answers HTTP 418 on this network (the site's own refusal,
  detected and failed fast, never resent or bypassed); the six
  login-gated/unmapped sites fail closed.
- Everything below is proven by adversarial fixture tests
  (scripted transports, synthetic page state, synthetic tab lists),
  not by a live site. A live guest Gemma agent-loop proof still
  needs an already-open CDP browser to reuse.

## Capability count

Checklist of 28 agent-brain capabilities for the website section.
Before wave 11: **20/28** fixture-proven. After wave 11: **28/28**
fixture-proven (live proof remains the subset named above).

Already proven before (20): exact-envelope dispatch; bounded drift
repair; partial replies never final or a call; exactly-once
dispatch and result recording; unknown-outcome (timeout) blocking
with human-confirmed resume; follow-up continuity in the same
conversation; duplicate-request replay; persistent selector-drift
detection; clean model names with internal codes stripped;
quota banner gate; login gate; verification gate; stale-tab
rebind in the same browser; one-browser/no-second-browser;
login sites fail closed; model availability filtering;
repeat-call loop guidance; snapshot/restore continuity;
send-tier ambiguity refusal; foreign-draft composer protection.

Closed in wave 11 (8):

1. **Hard gate signals before typing** — a CAPTCHA frame beside a
   visible composer, an off-site tab, or an HTTP-downgrade tab now
   blocks before anything is typed (`pre_dispatch_gate`). Before,
   gate classification ran only when the composer was missing or
   from banner/error text, so a generic `textarea` on another site
   (or a captcha widget next to the composer) could receive the
   prompt.
2. **Gate re-checks during fill and before send** — the gate is
   re-judged on fresh state before every fill attempt and again
   immediately before the send click; a wall appearing while the
   prompt sits in the composer leaves the draft unsent for Ali.
   Whole-panel banner containers that contain the composer (and
   therefore possibly our own typed prompt quoting a gate phrase)
   no longer count as gate evidence.
3. **Replay cannot re-hand an executed call** — idempotent replay
   compares the full canonical request (not a 64-bit hash a crafted
   collision could forge), retention is size-bounded, and replay
   of a dispatch whose result is already recorded refuses with
   exactly-once 409 and zero transport contact.
4. **Bounded gateway requests** — at most 1024 messages, 1 MB of
   normalized text, and 64 tools per website request; floods
   refuse before any transport contact instead of wedging the tab.
5. **Selector-drift depth** — implausible match counts are drift
   (assistant selector matching thousands of nodes, picker options
   beyond any catalogue, counts over 100k); observation floods and
   unbounded slot names are bounded and never echoed verbatim into
   issues; one observation advances a drift streak by at most one
   (duplicate issues in one poll cannot fake persistence);
   credential-field selectors are never a reviewed chat control,
   and a caller-supplied selector map is validated before use.
6. **Clean names under spoofing** — spoofing characters are
   stripped before internal-code removal, so a zero-width-split
   code cannot reassemble; fullwidth lookalikes fold to ASCII;
   tag/variation-selector/filler characters are stripped;
   discovery processing is capped at 512 rows with truncation
   reported, not processed quadratically.
7. **CDP endpoint and frame safety** — websocket URLs must be
   loopback `ws://` with no userinfo or header-injection
   characters (a poisoned tab list cannot redirect prompts to a
   remote endpoint); handshake status is matched exactly; frame
   and message sizes are capped (16 MiB) so one length header
   cannot force a huge allocation; ping is answered with pong;
   event-buffer eviction preserves Network evidence so a late
   HTTP 418 refusal is not crowded out by page chatter.
8. **Turn and loop integrity** — mid-turn assistant-count drop or
   the tab leaving the site surface fails as
   `BROWSER_CONVERSATION_CHANGED` (unknown outcome, never resent,
   never read as a reply); whitespace/zero-width-only text never
   completes a turn; restored pending calls are re-validated
   against the tool schema (the snapshot hash is a public FNV, not
   a MAC); tool field names cannot forge prompt structure; site
   tab matching requires the real HTTPS surface (no downgrade,
   userinfo, or non-standard port), a downgraded remembered tab
   recovers to the HTTPS tab in the same browser while a sign-in
   tab is still preserved untouched; URL gate markers match whole
   path segments only (`/authors`, `?next=/login` no longer wall a
   usable tab); tab lists are bounded with duplicate ids refused;
   page-signal text/title are bounded before classification.

## Adversarial fixtures added

Partial replies (truncated envelope repairs, then final; streaming
partial then timeout blocks and a late complete reply cannot
resurrect the loop), duplicate sends (replay before result is
idempotent with zero transport; replay after result refuses),
timeouts (unknown outcome blocks automatic retry, human-confirmed
resume re-drives the exact stored turn once), plus the gate,
drift, naming, stale-tab, and CDP cases above. Harness:
`tests-live/wave11-website/run.sh` (CDP presence probe is
read-only and launches nothing).

## Tests

Baseline before wave 11: 190 passed, 1 ignored
(`cargo test -p unified-website`, `CARGO_BUILD_JOBS=2`).
After wave 11: **212 passed, 0 failed, 1 ignored** (22 new
`wave11_*` adversarial fixture tests across `lib.rs`, `drivers.rs`,
`maps.rs`, `model_display.rs`, and `one_browser.rs`).

## Unproven / still open

- Live guest Gemma agent loop (tool call -> host result -> follow-up
  -> final) in a real already-open browser: not run this wave, no
  CDP endpoint was reachable. Fixture-proven only.
- Duck.ai on this network still refuses with HTTP 418; code
  detects and fails fast, it cannot eliminate the site's refusal.
- The six login-gated/unmapped sites remain fail-closed pending
  Ali's manual signed-in mapping; nothing here enables them.
- Pre-dispatch off-site gate assumes the site stays on its own
  host/subdomains; a legitimate cross-host redirect by a guest
  site would now fail closed as a login/off-site stop and need a
  reviewed allowance. Not observed live this wave.
- Assistant-count integrity uses the pre-send baseline; a site
  that legitimately removes/replaces assistant nodes mid-turn
  would fail as conversation-changed (safe, unknown outcome)
  rather than returning a reply. Not observed live this wave.
