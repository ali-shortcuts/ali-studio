> **Final status (2026-12-28):** v0.1 published — PR #5 merged
> (`6da1b71`), main CI 5/5 green, release replaced with empty body,
> Latest. Wave-21 live Linux proof and bug-hunt cycles 1-53 included;
> 5,037 tests green at freeze. The wave-20 tables below are the
> historical traceability record. Deletion verdict remains **NO**:
> real Windows/Chrome, signed-in sites, real Telegram, real provider
> key, and phone notification are still unproven.

# Traceability index — wave 20 (integration lane)

One page over the per-section matrices. Completion rule (Ali,
wave 17): a capability counts complete when it is **exact or a
summarized better/stronger compatible equivalent**, with test
and/or live proof named. Percentages are always of the
denominator stated in the section matrix — they are not
comparable across sections and must never be averaged into a
single "percent complete" for the whole tool. Dropped-by-design
rule (Ali): original parts that are incompatible, meaningless,
or harmful are dropped entirely, replaced by a compatible
stronger equivalent where one exists, documented, and are
**never deletion blockers**.

**Deletion verdict: NO — no repo is deletable yet.** Wave 20
wired the last coordinator seams (scanner APK CLI/MCP, news
mobile/PWA routes in the unified binary, telegram dashboard
inputs, goal video producing a real file or failing honestly)
and closed lane depth (gateway real-provider no-key shapes,
website guest fixtures, media transcribe/loudnorm/vidstab real
outputs, Matrix skills 2,314 mapped, monitor 69), but every
section still has named live/manual gaps needing Ali's
machine, accounts, keys, sign-ins, or decisions. Per-repo
checklists with exact blockers:
[deletion-checklists-wave20.md](deletion-checklists-wave20.md)
(matrix, maxrouter, nexaroute, ali-studio, afghanistan-news,
mr-scanner, telegram). No blocker there is a dropped-by-design
part.

## Per-section score (wave 20)

| Section | Matrix / lane report | Exact-or-equivalent | Tests (wave 20) | Live tier honestly claimed |
|---|---|---:|---:|---|
| Gateway (NexaRoute role) | [traceability-gateway.md](traceability-gateway.md), [gateway-wave20-real-providers.md](gateway-wave20-real-providers.md) | **90/90 mapped = 100%**, 0 partial, gap-code 0; wave-20 live no-key error shapes probed, preset path/classification bugs fixed at root | 473 | L1 local only; **L2 = 0** (no real provider key) |
| Orchestration / agent core (Matrix role) | [traceability-orchestration.md](traceability-orchestration.md), [matrix-skills-wave20-lane-g.md](matrix-skills-wave20-lane-g.md), [monitor-brain-wave20.md](monitor-brain-wave20.md) | Known areas **6/6**; **Matrix parity % not computable** (private original never inventoried, B-0); Matrix skills **2,314/2,314 resolve** (54 strong-token, 2,256 domain-equivalent, 4 proposed dropped-by-design; 2,310 executable equivalents); 24-specialist roster; checkpoint/retry fixes | 275 (+ brain 21, training 16) | Agent-core + specialists live e2e on fixture workspace; browser/computer/GitHub connectors fail closed; **0 L2** |
| Website models (MaxRouter role) | [traceability-website.md](traceability-website.md), `evidence/wave20-website/` | **Code parity 88.9%** of 72 code-owned rows (84 rows total: 52 implemented + 4 equivalent-better + 16 partial + **0 missing-code** + 1 manual + 3 host + 8 dropped-by-design) | 316 (+1 ignored) | **0 sites live-verified** (`live_verified:false` all); guest fixture checks all_ok; live proof blocked: no browser open on CDP and the one-browser rule forbids launching a second |
| Media / Ali Studio core | [traceability-media.md](traceability-media.md), `evidence/wave20-media/RESULTS.md` | Dispatch **179/179 = 100%**, real-output path **179/179** (transcribe-cpp/fast executed real with user-local whisper toolchains, verified SRT; fa/ps unproven); filter registry **64/64 native equivalents** (loudnorm + vidstabdetect real outputs wave 20); 7 dropped-by-design rows, `deletion_blocker=false` | media 128 (+1 ignored), ali-studio 2,466, engines 72 (+3 ignored) | Goal video integration proof: real MP4 3,639,458 bytes, 15.0 s, 1080x1920, QC 100 (`evidence/wave20-integration/goal-video.json`); Blender/editor acceptance/model-weight inference unproven |
| News (afghanistan-news role) | [traceability-news.md](traceability-news.md), `crates/news/docs/WAVE20-NEWS-MOBILE-PUSH.md` | **67/72 = 93%** whole product (wave 19); wave-20 mobile API `/v1/mobile/*`, Web Push (VAPID RFC 8292 + RFC 8291 encryption byte-verified), PWA service worker v3 + push client — **wired into the unified binary** by integration (`/reader/*` public with loopback/Origin gate, web-push subscriptions persisted owner-only 0600, VAPID/FCM env fail-closed 503) | 175 (+2 ignored) | Live bundled sources HEALTHY (wave 19); real push needs public HTTPS + VAPID env + Ali phone tap; FCM needs his Firebase project; APK/AAB signing TWA-plan only |
| Scanner (mr-scanner role) | [traceability-scanner-telegram.md](traceability-scanner-telegram.md), [scanner-apk-wave20.md](scanner-apk-wave20.md) | **37/37 = 100% of in-scope** (37/46 traced; 9 excluded by design); IANA 144 assigned protocols / 425 services, JSON only; wave-20 pure-Rust APK analyser (schema `unified-scanner-apk/1`) **wired into CLI `unified scanner apk` and MCP `scanner_apk`**; signatures parsed, not cryptographically verified (`signature_verified:false`) | 131 (+1 ignored) | Loopback suite `all_ok:true`; APK CLI smoke on synthetic APK: schema/is_apk/manifest correct, missing file exits 1 honestly; public-host proof environment-blocked (sandbox proxy), not claimed; raw protocols privilege-gated fail-closed |
| Telegram | [traceability-scanner-telegram.md](traceability-scanner-telegram.md), [telegram-wave20.md](telegram-wave20.md) | **24/25 = 96%** exact-or-equivalent; wave-20 webhook options/health, media albums, sanitized getFile; dashboard webhook/schedule/report-case inputs **wired into the binary** (`/admin/telegram` snapshot, `/admin/telegram/dashboard` HTML, `/api/v1/telegram/dashboard`; live webhook check only with token + `UNIFIED_TELEGRAM_DASHBOARD_LIVE=1`, absent section explained honestly) | 111 | Mock-proven only; **real Telegram 0%** (`real_telegram_proven: false`) |
| Core / skills / brain / frontend | [traceability-core.md](traceability-core.md), [monitor-brain-wave20.md](monitor-brain-wave20.md) | Skills **12,233/12,233 native, descriptor-only 0** (462 hand-written + 11,771 templated variants — never quote the headline without this split); monitor **69 capabilities** (fault-injection cycle vs ground truth); MCP **54 listed tools / 19 core** (scanner_apk added wave 20); SIGPIPE reset to default (pipe smoke: exit 141, no panic) | core 156 (+1 ignored, +5 doc ignored), skills 41, unified 76 | Brain **405,098 parameters**, held-out v10 0.9766 synthetic; v9 distant-vocabulary weak 0.5833; real-user-language accuracy unproven |
| Kernel bridge (Living Kernel contract) | [living-kernel-integration.md](living-kernel-integration.md), `crates/kernel-bridge/README.md` | Versioned API, traits, manifest validation, lifecycle; **not yet wired into the shipped binary** | 17 | Contract + reference implementations only; Living Kernel not connected |

## Wave-20 integration result (this lane)

- **Wiring done locally:** scanner APK CLI + MCP `scanner_apk`
  (core tools 18 -> 19, listed tools 53 -> 54); news
  `/reader/*` + `/v1/mobile/*` routes in the unified binary
  (public reader data, loopback Host + cross-site Origin gate,
  admin token only for admin/screen APIs); telegram dashboard
  inputs from live local state (store, analytics, schedule
  file, report cases; webhook only on explicit live opt-in);
  goal video: a video objective plans `produce_video`, pauses
  for approval, and completes **only** when a real MP4 exists
  with verified bytes — otherwise the goal is `failed` with
  the exact error, never completed. News stale-fixture test
  fixed at root (fixed clock at fixture date; the 72 h stale
  window had legitimately expired). SIGPIPE + website
  traceability compile verified; English gate PASS.
- **Tests: 4,474 passed, 0 failed, 14 ignored** (incl. 5
  doc-test ignored) across the whole workspace, 15 packages,
  nothing excluded, sharded per package at `-j2` offline under
  shared-machine load. Per package: ali-studio 2,466, gateway
  473, website 316, orchestration 275, news 175, core 156,
  scanner 131, media 128, telegram 111, unified 76, engines
  72, skills 41, agent-brain 21, kernel-bridge 17,
  agent-training 16. Honest note: ali-studio
  `timeline_pro::base_mask_and_invert` failed once in the
  full shard under heavy shared load and passed on isolated
  rerun (23.7 s); counted as passed only after that rerun.
  Four unified count/route assertions were updated for the
  wave-20 wiring (19 core tools, 35 screen routes, loudnorm
  now native) and re-run green.
- **Live smokes (debug binary):** goal video real MP4 (above);
  scanner APK CLI + MCP `tools/list` = 54 incl. `scanner_apk`;
  serve `/health`, `/reader/`, `/reader/manifest.webmanifest`,
  `/reader/service-worker.js`, `/v1/mobile/bootstrap`,
  `/v1/mobile/health` = 200 without token;
  `/admin/telegram/dashboard` and `/api/v1/telegram/dashboard`
  = 401 without token (gate correct); SIGPIPE pipe exit 141,
  no panic.
- **Packages in `dist-wave20/`** (release `dist/` and
  `dist-wave19/` untouched): Linux tarball 23,128,259 bytes,
  SHA256
  `1dd15ce8f7aa2101ef55f38ebaecc9563df517d5c7d2e46c877cda556c7c93e7`;
  Windows setup 18,651,600 bytes, SHA256
  `273648ab8911bf52fc7e34d3189c3beff4a5a8cd020de99c732469641e77fd8a`
  (raw `windows/unified.exe` 79,025,664 bytes, SHA256
  `7dcf9bfcd743826296cdb4b9288a63b6aeb2379fb511fd083bfc17ed2f495bbf`);
  SBOM 77,758 bytes (124 components), SHA256
  `03f5c8e5e4ff51c5b5a106c4a83d5a70c4ab49350050c6726ad90a239fcc587d`.
  `release/verify-release.sh dist-wave20` **PASS (0 failures,
  0 warnings)** — first run failed on a literal private-key
  header in the scanner APK detection needles; fixed at root
  (needles assembled at runtime, both binaries byte-scanned
  0 matches) and both packages rebuilt.
  `packaging/audit-install.sh` **PASS** (installed doctor
  28 checks: 15 pass / 13 warn / 0 fail, gateway + MCP
  54 tools from installed location, uninstall zero residue,
  foreign files preserved). English gate `--source` and
  artifacts PASS, 0 findings. Windows setup is unsigned and
  **not proven on real Windows**.
- **No GitHub push/release in wave 20** (explicit instruction).

## Remaining gaps by owner

### Code / host lane (fillable locally, no Ali needed)

- Gateway: buffered SSE snapshot instead of held-open stream;
  peer-merge HA instead of Postgres/Redis control plane.
- Website: 16 partial halves are live/host-bound; host faces
  (Magpie/OpenCode/DeepSeek Harness) are host-lane.
- Media: transcribe needs whisper engine + model on target
  machine; editor acceptance, Blender invocation, model-weight
  inference unproven/refused as labelled.
- News: FCM registry is process-local (no persistence shape
  in the news crate yet); native APK/AAB signing.
- Scanner: real-host (non-loopback) proof; raw protocols
  privilege-gated fail-closed; APK signature crypto-verify.
- Telegram: approval stays non-automatable by design.
- Orchestration: free-form decomposition without a connected
  model; browser/computer/GitHub live connectors fail closed;
  kernel-bridge not wired into the binary.
- Brain: v9 routing weak; synthetic data only; training/CI
  workflows not yet run on GitHub machines.

### Ali (only he can close these)

- Matrix inventory (module list or repo access) — B-0;
  Living Kernel connection when he is ready.
- Real Windows install/run/complete-uninstall (setup
  unsigned); real Chrome/Edge one-browser attach + companion.
- Website guest turns + Arena/DeepSeek sign-ins in the one
  browser; AskAI/Infinall decisions; G4F/T3 human dialogs.
  Duck.ai HTTP 418 is the site's refusal — detected, failed
  fast, never bypassed.
- Real Telegram bot + test group (token via secure route
  only, never chat), then the manual checklist.
- Real provider API key (gateway L2); public HTTPS + VAPID +
  phone tap (news push) and/or Firebase project (FCM);
  currency/fuel provider decision; whisper/Blender on his
  machine.
- Final name, version, and publishing decisions.

## NOT-complete list (do not delete originals yet)

1. Website code parity 88.9%, **0 sites live-verified**.
2. Gateway 90/90 mapped, **0% L2** (no real key proof).
3. Media 179/179 real-output (transcribe needs user
   engine+model; fa/ps unproven); Blender/editor/model
   inference unproven; dropped-by-design parts are not
   blockers.
4. News 67/72; mobile/PWA/WebPush wired, real push + FCM +
   APK signing unproven.
5. Scanner 37/37 in-scope + APK analyser wired; real-host
   proof loopback-only here, raw protocols fail-closed,
   APK signatures not crypto-verified.
6. Telegram 24/25 mock-proven, **0% real-Telegram proven**.
7. Matrix denominator unknown (B-0); live connectors fail
   closed; kernel-bridge not wired into the binary.
8. Skills 12,233 native but 96.2% templated variants;
   brain accuracy synthetic-only, v9 routing weak.
9. Real Windows / real Chrome / signed-in sites unproven;
   Windows setup unsigned; CI/training not run on GitHub.

## Wave-21 integration result (local, no GitHub push)

Discovery lanes audited the wave-20 build live (UI 142
screenshots, CLI/MCP/admin, live sections, security, agent) and
fix lanes closed the code-level findings in tree; four clean-room
agent-ext crates (code/web/data/ops, research in
`docs/research-wave21/`) joined the workspace (19 members).
Integration wiring done in this lane:

- **Video brief end to end:** orchestration `video_brief`
  (title/script/music) is embedded in the unified goal plan's
  `produce_video` instruction, stored on the goal, returned by
  goal plan, and passed structurally as
  `AgentVideoRequest.brief` by the unified goal runner; the
  media pipeline consumes it (explicit fields win) and the goal
  report carries brief + rendered title/music label.
- **Core egress adopted by gateway:** gateway classification and
  DNS pinning delegate to `unified_core::egress` (unwraps
  mapped/compatible/NAT64 well-known+local-use/6to4/Teredo;
  owned pin set, mixed answers refused whole). Gateway-local
  inet_aton host parsing stays (URL spellings). The transport
  pin registry in `tls.rs` remains — removing it needs the
  dialer to take pins as a parameter; not claimed done.
- **Integration root-cause fixes:** brain gated replay no longer
  keeps a correction it did not learn; subtitle gateway
  WouldBlock/TimedOut classify as timeout; stale wave-15/10
  assertions updated to wave-21 semantics (exit-2 usage observed,
  folded headers refused, companion/list shared operation,
  precise 400s).

Tests/packages: see BUILD-REPORT-FA.md wave-21 section and
`evidence/wave21-integration/`. Deletion verdict unchanged:
**NO repo deletable yet** — see
[deletion-checklists-wave21.md](deletion-checklists-wave21.md).
Live/manual blockers above are unchanged (Ali machine/accounts/
keys/sign-ins); wave 21 closed code bugs, not live proof.
