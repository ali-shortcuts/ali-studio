> **Final status (2026-12-28):** v0.1 published (PR #5 merged
> `6da1b71`, main CI 5/5 green, empty-body Latest release; Linux
> 24,568,831 B, Windows setup 19,831,937 B unsigned, SBOM 79,863 B,
> SHA256SUMS 296 B). Published is not proven complete — deletion
> verdict remains **NO** until the owner-machine proofs below pass.

# Deletion checklists — wave 21 (per original repo)

Local only, v0.1, no GitHub push. Rule (Ali): a capability counts
complete when exact or a summarized better/stronger compatible
equivalent, with test/live proof named. Original parts that are
incompatible, meaningless, or harmful are **dropped by design**,
replaced by a compatible stronger equivalent where one exists, and
are **never deletion blockers**. A repo may be deleted only when
every non-dropped row is complete **and** its live/manual proof is
done. Verdicts below are exact as of wave-21 integration (local only, no GitHub push).

**Overall verdict: NO repo is deletable yet.** Wave 21 was a
discovery + fix wave over the wave-20 build (UI, CLI/MCP/admin,
live sections, security, agent/brain, plus four clean-room
agent-ext crates: code, web, data, ops). It closed code-level
bugs found live against dist-wave20 — false code-goal completion,
brain first-run hang, thin video brief (now wired through the
unified goal runner into the media pipeline), gateway egress
respellings (now delegated to shared core egress), monitor
self-inflation, and the section bugs in
`evidence/wave21-sections/RESULTS.md` — but every repo still has
at least one genuine live/manual blocker (Ali's machine, accounts,
keys, or sign-ins). No blocker below is a dropped-by-design part.
Wave-21 packages: `dist-wave21/` (see BUILD-REPORT-FA.md wave-21
section for exact sizes/hashes and test counts).

## matrix (private; orchestration + skills + brain role)

- [x] Wave 21: code goals can no longer false-complete
  (edit+test nodes + acceptance gate); brain first predict is
  budgeted/persisted instead of hanging; video brief
  title/script/music wired goal -> media; ext crates
  (code/web/data/ops) integrated as workspace members.

- [x] Agent core: Planner-Actor-Validator, checkpoint/retry fixes
  (wave 20 lane G), specialist roster 24, goal plan/run/status/
  resume/cancel/schedule/takeover in CLI/MCP/web.
- [x] Skills: 2,314 Matrix ids all resolve to executable native
  equivalents (54 strong-token, 2,256 domain-equivalent, 4 proposed
  dropped-by-design); native registry 12,233 (462 hand-written +
  11,771 templated variants — split always quoted).
- [x] Monitor cycle: fault-injection suite vs ground truth, 69
  monitor capabilities; brain scenarios + held-out eval.
- [ ] BLOCKER (Ali): Matrix original never inventoried (private) —
  no parity denominator exists (B-0). Module list or repo access
  needed before any deletion claim.
- [ ] BLOCKER (live): browser/computer/GitHub connectors fail
  closed in core; free-form decomposition needs a connected model;
  kernel-bridge contract not wired into the shipped binary;
  Living Kernel not connected (Ali connects it later).
- Dropped by design (not blockers): 4 unconfirmed proposed skills,
  niche upstream recipe content, external publish/send inside
  skills, fake views/accounts, verification bypass, silent
  irreversible deletion, retry-after-refusal, self-validation.

## maxrouter (website models role)

- [x] Wave 21: website/CLI/MCP surfaces audited live against
  dist-wave20 (`evidence/wave21-cli/`, `evidence/wave21-ui/`);
  code fixes in tree, live sign-in proof still Ali-only below.

- [x] Code parity 88.9% of 72 code-owned rows (52 implemented +
  4 equivalent-better + 16 partial + 0 missing-code); wave-20
  guest fixture checks all_ok, Duck challenge wording now caught
  by banner/accounts/error/page classifiers.
- [ ] BLOCKER (Ali/live): 0 sites live-verified in this crate.
  Guest Duck.ai/Gemma live turn and Arena/DeepSeek sign-in must
  happen in the one already-open browser on Ali's machine/network
  (no browser was open on CDP in this environment; one-browser
  rule forbids launching a second). Duck.ai HTTP 418 is the site's
  refusal: detected, failed fast, never bypassed.
- [ ] BLOCKER (decisions): AskAI/Infinall gate decisions; G4F/T3
  human dialog handling before re-mapping.
- [ ] BLOCKER (host): Magpie/OpenCode/DeepSeek Harness faces and
  full agent proof (read/search/write/run/fix) in-plugin.
- Dropped by design (not blockers): cookie-paste connect,
  second/fresh browser, guessed selectors, CAPTCHA/login bypass,
  Google cookie transplant, direct-HTTP replay/token harvesting,
  API-key adapter, automatic retry/failover/model substitution.

## nexaroute (gateway role)

- [x] Wave 21: all-429 cross-protocol status/Retry-After,
  partial-usage honesty, metrics auth, and egress classification
  (mapped/compatible/NAT64/6to4/Teredo via core egress) fixed
  and regression-tested (`crates/gateway/tests/wave21_gateway.rs`).

- [x] 90/90 feature rows mapped, 0 partial, gap-code 0; wave-20
  live no-key error shapes for native kinds + presets probed and
  replayed in mocks; wrong preset paths and status-only
  classification fixed at the root.
- [ ] BLOCKER (Ali/L2): 0% real-key proof. Every success path
  (OpenAI, Anthropic, Gemini, Azure, Bedrock, Vertex, Ollama
  Cloud, OpenCode, presets) needs Ali's real key/account.
- Dropped by design (not blockers): Voyage/Jina as chat providers
  (embeddings-only surface kept), raw upstream credential-error
  passthrough, status-only classification.

## ali-studio (media role)

- [x] Wave 21: export overwrite:false honoured, subtitle
  gateway SSRF/deadline hardening, agent-video consumes the
  orchestration brief (title/script/music) end to end.

- [x] Dispatch 179/179, real-output path 179/179 (wave-20:
  transcribe-cpp + transcribe-fast executed with user-installed
  whisper engine/model, verified SRT); filter registry 64/64
  native equivalents (loudnorm + vidstabdetect closed wave 20);
  agent-alone video real MP4, QC 100; goal video now produces a
  real file or fails honestly (wave-20 integration).
- [ ] BLOCKER (Ali/machine): whisper engine+model must exist on
  the target machine; fa/ps transcription quality/timing unproven.
- [ ] BLOCKER (live): Blender/Remotion/Resolve/OBS invocation and
  editor acceptance, model-weight inference — unproven/refused as
  labelled.
- Dropped by design (not blockers): Remotion/GPL vid.stab/bundled
  model weights/editor launching (native equivalents shipped).

## afghanistan-news (news role)

- [x] Wave 21: reader ingest/search/settings and push-topic
  validation bugs from live discovery fixed in tree; real push
  delivery still needs Ali phone/HTTPS below.

- [x] 67/72 whole-product rows (wave 19); wave-20 mobile API +
  Web Push (VAPID/RFC 8291, RFC-vector proven) + PWA push client
  built in-crate and wired into the unified binary by integration
  (`/reader/*`, `/v1/mobile/*`, loopback/Origin gate, web-push
  subscriptions persisted owner-only).
- [ ] BLOCKER (Ali/device): real push delivery needs a public
  HTTPS origin, VAPID env vars, and one install + enable tap on
  Ali's phone. FCM real send still needs his Firebase project
  (optional second channel now).
- [ ] BLOCKER (live): native APK/AAB signing (TWA plan only);
  currency/fuel data-provider decision.
- Dropped by design (not blockers): native Android APK codebase
  (installable PWA + optional TWA), FCM-only push (native Web
  Push), Play-Store-only distribution (direct PWA install).

## mr-scanner (scanner role)

- [x] Wave 21: suite/audit TLS probing on non-443 ports and
  header false positives from live discovery fixed in tree;
  public-host proof still environment-blocked below.

- [x] 37/37 in-scope plugins (37/46 traced; 9 excluded by design);
  clean-room suite (IANA 144 protocols / 425 services, JSON only);
  wave-20 APK analyser (manifest/permissions/components/DEX/
  v1-v3 signing structure/ABIs/findings) wired into CLI
  (`unified scanner apk`) and MCP (`scanner_apk`) by integration.
- [ ] BLOCKER (live): real-host public proof is environment-
  blocked here (sandbox proxy); rerun on Ali's machine/network.
  Raw-protocol scanning needs privilege and stays fail-closed.
- Dropped by design (not blockers): cellular/zero-rating stack,
  bypass/injection plugins, Android APK tab (desktop analyser is
  the equivalent), unbounded CIDR/concurrency, committed
  keystore/historical APKs. APK certificate signatures are parsed,
  not cryptographically verified (`signature_verified: false`).

## telegram (seventh section; no original repo to delete)

- [x] Wave 21: telegram section audited live (mock) in
  `evidence/wave21-sections/`; real bot proof still Ali-only.

- [x] 24/25 exact-or-equivalent; wave-20 webhook options/health,
  media albums, sanitized getFile, dashboard webhook/schedule/
  reporting inputs — wired into the binary by integration
  (`/admin/telegram` dashboard snapshot, `/admin/telegram/dashboard`
  HTML, `/api/v1/telegram/dashboard`; webhook live check only with
  `UNIFIED_TELEGRAM_DASHBOARD_LIVE=1` + token configured).
- [ ] BLOCKER (Ali/live): real Telegram 0% proven
  (`real_telegram_proven: false`). Needs Ali's bot + test group,
  token via secure route only, then the manual checklist.
- Dropped by design (not blockers): user-session/MTProto scraping,
  spam/forced adding/artificial engagement, mass/fake reporting,
  token-bearing URLs, auto-ban/auto-approve automation.

## Cross-cutting blockers (all repos)

- Real Windows install/run/complete-uninstall (setup unsigned,
  cross-built; not proven on real Windows).
- Real Chrome/Edge one-browser attach + companion in Ali's profile.
- CI/training workflows not yet run on GitHub (no push in wave 20).
- Final name/version/publishing decisions are Ali's.
