# Inventory — MaxRouter (original) → unified Rust (Ali Studio)

Wave 18b inventory lane. **Documentation only; no code changed.**
Purpose: exhaustive map of the original MaxRouter so Ali can decide,
with evidence, when the original tool/repo may be deleted. Deletion
checklist is §12 — **not yet satisfied** (see verdict).

## 0. Sources audited & provenance

| Source | State used |
|---|---|
| `~/workspace/projects/maxrouter-v06` (newest local clone) | HEAD `faf0a4e` 2026-12-23 (merge PR #92); package `maxrouter` internal semver `0.6.0` = display **v0.6**; 385 tracked files. **Working tree dirty** (16 files: README/CHANGELOG/docs, both extension manifests, `package.json`/lock, 3 tests) — inventory covers HEAD + those uncommitted edits as present on disk; they are not yet published proof. |
| `~/workspace/projects/repo-unification-review/maxrouter` | `94f218b` (2026-12-21, v0.3-dev) — the older clone `docs/traceability-website.md` was audited against. **Delta warning:** traceability predates existing-browser-default, bug bundle/timeline, ui3 account routes; those rows below are marked `DELTA`. |
| Other local clones (`maxrouter-pr*`, `-71-82`, `-v05-*`, `opencode-multiverse-auth`, …) | Older PR/lane snapshots of the same repo; no feature found there that is absent from v06 HEAD was treated as current. They are deletion candidates only after §12. |
| Unified target | `crates/website` (`unified-website`) + `crates/unified` (CLI/MCP/gateway host) + `companion/` extension skeleton; status per `docs/traceability-website.md` (82 rows, code parity 88.4%, **0 sites live-verified**) cross-checked against crate files. |

Status legend: `Mapped` implemented/equivalent in unified ·
`Partial` code exists, live/host half open · `HostLane` belongs to
unified/host projection, not website crate · `Manual` needs Ali's
sign-in/machine · `Rejected` deliberately not carried over ·
`DELTA` post-traceability original feature, unified mapping unverified.

**Verdict up front: do not delete the original yet.** Live proof is
0/8 sites, host faces (Magpie/OpenCode/DSH) are HostLane, and the
v0.5→v0.6 existing-browser default has no verified unified equivalent.

## 1. Identity, packaging, entry points

| Item | Original | Unified mapping | Status |
|---|---|---|---|
| Name/package | MaxRouter, npm `maxrouter`, formerly `opencode-multiverse-auth`; MIT; Node ≥20; deps `@modelcontextprotocol/sdk`, `playwright-core` | Native Rust `unified-website` in single Ali Studio binary; no Node/Playwright | Mapped (better: native CDP) |
| Version rule | Two-number display (v0.6); 3-part only internal npm semver; release tarball renamed `maxrouter-0.6.tgz` | Same two-number rule project-wide | Mapped |
| `package.json` exports `.` | `./opencode.mjs` — Magpie/OpenCode V1 named providers | Host projection | HostLane |
| exports `./server`, `./opencode2.mjs` | OpenCode 2.x default `{id, setup}` | Host projection / gateway substrate | HostLane |
| exports `./index.mjs` | V1 provider factory + 40 slot/legacy exports (§5) | Host projection | HostLane |
| exports `./plugin` | `dist/plugin.js` TS build of 2.x adapter (`src/plugin.ts`, types `MaxRouterPlugin`, alias `MultiversePlugin`) | n/a native | HostLane |
| exports `./harness` | `src/browser/harness.mjs` + `harness.d.mts` (§7) | `depth.rs` connections registry + gateway | Partial |
| exports `./config` | `dist/config.js` from `src/config.ts` (§8) | `crates/website/src/config.rs` | Mapped |
| exports `./package.json` | metadata incl. `magpie` block (name, icon, summary, `maxConcurrency:1`) | Ali Studio metadata | HostLane |
| `files[]` allowlist | dist, bin (7), src, examples, extension, integrations/deepseek-harness, 16 named docs, `scripts/setup-existing-browser.mjs`; secret-file exclusions (`.env*`, `*.pem/key/p12/pfx`, `id_*`, `*credential*`, `*secret*`, `*.token`, `.npmrc`) | Single binary + companion extension; keep exclusion list as packaging rule | Partial |
| Build | `tsc` (`tsconfig.json`, `tsconfig.dsh.json`), `prepare/prepack/postpack`, `scripts/build-version.mjs` | Cargo workspace | Mapped |

## 2. CLI commands (complete)

Binary names (`package.json bin`): `maxrouter`, `maxrouter-doctor`
(alias), `maxrouter-mcp`, `opencode-multiverse-auth` (legacy),
`opencode-multiverse-auth-doctor` (legacy), `opencode-multiverse-mcp`
(legacy). Unified: `unified` CLI (`sites`, `mcp [--profile=…]`,
`serve`/companion) + `ops::parse_cli` in website crate; a public
`maxrouter`-compatible CLI face is **not** present — decide in §12
whether command-name compatibility is required or superseded.

| Command | Original behaviour | Unified | Status |
|---|---|---|---|
| `doctor [--json]` | Browser found/channel, config, per-site readiness, setup guidance (FA/EN at failure points) | `ops::doctor_report` + `depth::doctor_report_with_probe` | Mapped (fixture) |
| `bugs [--json] [--site <id>]` | Canonical bug-monitor timeline summary, per-site filter | `ops::summarize_bug_jsonl` | Mapped (fixture) |
| `bugs timeline [--site] [--limit n]` | Particle-level events, global order | monitor event sink; CLI face unverified | DELTA/Partial |
| `bugs export [--json]` | Write sanitized summary JSON (`maxrouter-bugs-summary…`) to send with `maxrouter-bugs.jsonl` | `depth::export_bugs_to_file` atomic private write | Mapped |
| `bugs bundle [--json] [--out path]` | ONE shareable `maxrouter-bug-bundle.json`: sanitized summary+events, per-site diagnostics, site status, version/commit | No bundle equivalent found | DELTA |
| `connect <site> [--google\|--cookies] [--account slot]` | Interactive desktop/terminal connect; default = tab in already-open Chrome/Edge, background signed-in detection, auto model discovery, no Confirm tab/second window; `--google` manual Continue-with-Google Path 1; `--cookies` own-site JSON-file Path 2 (legacy CLI route) | `ops::parse_cli` + `one_browser::connect_site`; companion endpoint for already-open Chrome | Partial + Manual |
| `accounts list [site] [--json]` | Up to 5 accounts/site | `accounts::AccountStore` | Mapped |
| `accounts add <site> [--label] [--disabled] [--json]` | Create slot (label never an email) | AccountStore | Mapped |
| `accounts rename <site> <slot> <label> [--json]` | Rename | AccountStore | Mapped |
| `accounts enable\|disable\|set-active <site> <slot> [--json]` | Slot state; no rotation/failover | AccountStore | Mapped |
| `accounts remove <site> <slot> --confirm (--keep-profile\|--delete-profile) [--json]` | Profile disposition explicit; active/in-use refuses | `depth::account_profile_disposition` marker-proved | Mapped |
| `inspect <site>` | Read-only selector-mapping inspection, graphical desktop | snapshot/browser-use perception + `depth::InspectSession` (no act step) | Mapped (fixture) |
| `existing-browser setup [--extension-id id] [--browser chrome\|edge]` | One-time extension + native-host registration; FA/EN guidance | Companion pairing (`companion-endpoint pair rotate\|revoke\|status`, `unified serve`) — different mechanism | DELTA/Partial |
| `existing-browser ping` | Bridge reachability via extension+native messaging | Companion poll/report | DELTA/Partial |
| `existing-browser open <site>` | Open/focus site tab in already-open browser | `CompanionCommand::open_site` | Partial |
| `existing-browser state <site>` | Tab/site state (ready/login-required/manual-verification/…) + plain FA/EN next step | `one_browser::classify_page`, companion report | Partial |
| `forget <site> <profile-uuid> --confirm` | Delete isolated profile | `depth::forget_profile` marker+containment+confirm | Mapped |
| `forget <site> --mapping-profile --confirm` | Delete preserved mapping profile | `depth::forget_mapping_profile` | Mapped |
| `--help` / no args | Command list above | `unified` help | Partial |

Standalone bins (not in `bin` map): `bin/inspect-controls.mjs`
(read-only control inventory, labels reduced to hints, format tag
`multiverse-controls-v2`), `bin/inspect-arena-menus.mjs` (read-only
Arena menus; tags `multiverse-arena-model-inventory-v1` /
`multiverse-arena-menu-snapshot-v1`; unified: `depth::inspect_arena_*`
+ clear **plan only** — Mapped/Partial), `bin/maxrouter-native-host.mjs`
(Chrome native-messaging host: length-prefixed messages ⇄ token/HMAC
local IPC socket/pipe, no network listener — unified companion uses
loopback HTTP + pairing token instead: DELTA, equivalent-or-better to
be proven), `bin/multiverse-mcp.mjs` + `bin/opencode-multiverse-auth.mjs`
(legacy-name shims — keep-or-drop decision §12).

npm scripts: `build`, `prepare`, `prepack`, `postpack`,
`prepublishOnly`, `typecheck`, `typecheck:dsh`, `test:unit`
(build+bun test), `test:browser` (node --test), `test`, `check`,
`doctor`, `inspect:arena`, `acceptance:opencode`,
`acceptance:matrix`. Unified: Cargo build/test + examples
`wave17_traceability_check`, `wave18_depth_check`,
`browser_use_fixture_check`, `wave14/15/16_guest_check`.

## 3. Sites (exactly eight; no ninth without owner decision)

Browser-only policy for all: visible local browser UI only; no API
adapter/key, no direct-HTTP replay, no CAPTCHA/login automation, no
fake accounts, no auto-retry/failover/model substitution, discovery
never creates a chat, only actually selectable UI models listed.

| Site id | Label / URL | Auth | Original driver state | Unified | Status |
|---|---|---|---|---|---|
| `duckai` | Duck.ai — https://duck.ai/ | guest | Discovery/chat wired; radio picker; HTTP 418 fail-fast, never resent | `maps::builtin_selector_map`, drivers descriptor | Partial, guest-live pending |
| `g4f` | G4F Chat — https://g4f.dev/chat/ | guest (signed-in unobserved) | Partial candidate map, fail-closed; provider-select scoping | `maps::candidate_map` + dispatch gate | Mapped (fail-closed) |
| `askai` | AskAI.free — https://askai.free/ | signup/trial gate | Gate-only, fail-closed | gate descriptor | Mapped (fail-closed), owner gate decision open |
| `t3-chat` | T3 Chat — https://t3.chat/ | guest, hCaptcha stop | Partial candidate map, fail-closed | candidate map + challenge classify | Mapped (fail-closed) |
| `gemma` | Gemma AI — https://gemmaai.online/chat | guest | Discovery/chat wired; custom-menu picker | builtin map | Partial, guest-live pending |
| `infinall` | Infinall — https://app.infinall.ai/ | login; cookie domains `app.infinall.ai`,`infinall.ai`; primary cookie `refresh_token` | Terms/verification gate, fail-closed | gate descriptor | Mapped (fail-closed), owner gate decision open |
| `arena` | Arena — https://arena.ai/ | login; cookie family `arena-auth-prod*` | Candidate Chat+Text/Code driver, dispatch gated; router labels (Auto/Agent/Max Router/`*-max`) orchestrator-chosen, owner-choice only | drivers arena sections/routing; candidate map; dispatch refused | Partial + Manual sign-in |
| `deepseek` | DeepSeek Chat — https://chat.deepseek.com/ | login, no guest; domains `chat.deepseek.com`,`deepseek.com` | Structural toggle driver: DeepThink/Search styling-only, 4 toggle-combination modes, no invented model names; Terms/quota/China-data warnings; explicit opt-in | drivers `DEEPSEEK_MODES`/toggle/surface/verdict; dispatch gated | Partial + Manual sign-in |

Existing-browser content-script ops (discover/select/chat/follow-up)
exist only for Duck.ai/Gemma/Arena/DeepSeek; other four open tab and
fail closed. Unified browser-use policy mirrors this (read-only for
login-gated/unmapped, arena included) — live turn unproven both sides
in unified.

## 4. Routes & wire surfaces

| Route/surface | Original | Unified | Status |
|---|---|---|---|
| Provider route slot 1 | `maxrouter-<site>` ×8 (legacy eight) | Gateway website models; route-name compat unverified | HostLane |
| Provider route slots 2–5 | `maxrouter-<site>--<accountId>` (ui3- model ids) | Account store exists; route projection absent | DELTA/HostLane |
| Legacy provider routes | `multiverse-<site>`, bare site ids, `deepseek-chat` host id (collision avoidance) | Rename-compat partial (dirs/env/markers yes; headers/routes host lane) | Partial |
| Dummy base + chat path | `https://multiverse-browser.invalid/v1`, only `POST /v1/chat/completions` accepted by in-process fetch bridge | `WebsiteGateway` OpenAI + Anthropic shapes (capability increase), buffered-streaming honesty (`x-maxrouter-streaming: buffered`, `x-maxrouter-native-streaming: false`) | Equivalent-better, HostLane wiring |
| Conversation headers | Emit `x-maxrouter-conversation-id` / `x-maxrouter-agent-scope` only; legacy `x-multiverse-*` read-accepted, both present must agree exactly, emit strips both spellings any casing | `depth::conversation_scope_agrees` | Mapped (fixture) |
| Model ids | `ui2-…` scoped (site/mode/modality/provider/kind), `ui3-…` account-bound, legacy migration once with verifiable scope, exact site-label display names | `identity.rs` ui2 + migration; ui3 unverified | Partial |
| Tool-call envelope | `[[MAXROUTER_TOOL_CALL]]…` + exact legacy `[[MULTIVERSE_TOOL_CALL]]`; mixed pairs malformed, never execute; sequential text-marker bridge, never native/parallel | drivers `AgentToolLoop` classify/repair | Mapped (fixture) |
| Tool-result chunks | `[[MAXROUTER_TOOL_RESULT_ACK/MISSING]]` + legacy `MULTIVERSE_` dual-accepted; chunk/spill descriptor | `depth::chunk_tool_result`/`ChunkAssembler` ack+hash | Mapped |
| Confirmation page | Nonce-protected loopback helper (cookie fallback / connect callback), one-time | `depth::ConfirmationSession` token-bound, no token/credential in HTML | Mapped |
| Extension bridge | MV3 `extension/` (background+content), permissions `nativeMessaging`,`tabs` only; 8 host permissions; ops `ping`, `open-site`/`open-tab`, `site-state`, `discover-models`, `chat-turn`; states ready/login-required/manual-sign-in/manual-verification/challenge/loading/not-open/unknown; no cookies/debugger/scripting/webRequest | `companion/` extension + `companion_server` loopback `http://127.0.0.1:17321/api/companion/`, `x-companion-token` pairing, poll/report `CompanionCommand`/`CompanionReport` | DELTA — different transport, needs live equivalence proof |
| `integrations/browser-extension/` | Earlier/alternate extension (background, manifest, policy.js, README) | Superseded by companion/ | Verify no unique behaviour before deletion |
| Local IPC | Native host ⇄ CLI/provider socket/pipe, nonce+HMAC both directions, token never sent | Companion token header; hash-only auth file `companion-auth.json` (0600) | Partial |

## 5. Host faces & exports

| Face | Original | Unified | Status |
|---|---|---|---|
| Magpie / OpenCode V1 | 8 legacy exports `DuckAIPlugin, G4FPlugin, AskAIPlugin, T3ChatPlugin, GemmaPlugin, InfinallAuthPlugin, ArenaAuthPlugin, DeepSeekChatPlugin` + 32 account-slot exports `<Site>Account<2-5>Plugin` + `accountSitePlugins/accountSlotPlugin/legacySitePlugin/projectModelRecords/SITES/defineBrowserProvider/buildInfo/banner` | none in website crate | HostLane |
| OpenCode 2.x | `./server` `{id, setup}`, `setup/pluginsOf/wrapFetch/optionsFor/modelsFrom/credentialOf`; provider transform/reload hooks; tool_calls downgrade after ≥2 marker failures; sentinel headers for invalid session/agent; stall form + checkpoint id; compaction host-local never website turn | Gateway substrate only | HostLane |
| Auth methods (exactly two host entries) | 1) Connect website (existing-browser tab default; isolated profile on `existingBrowser:false`/account slot; guest where allowed; manual Google inside) 2) Paste own site cookies (masked prompt inline, validated before any launch; empty nonce helper fallback; unreachable in existing-browser default) + provider actions `refresh-models`, `list-conversations`, `close-conversation`, `discovery-status` | Connect parse + cookie validation only; host prompt flow absent | Partial + HostLane |
| DeepSeek Harness | `integrations/deepseek-harness` Cordis plugin `maxrouter-browser-llm`, inject `llm`, default 8 `maxrouter-<site>` providers (+ per-account routes), `MaxRouterBrowserAdapter` (`providerInfo/providerRetryPolicy/resolveModel/listModels/chat`), alias `MultiverseBrowserAdapter`, `apply(ctx,config)` | none | HostLane |
| Claude Code | MCP example only (`examples/claude-code-mcp.json`, `scripts/claude-code-smoke.mjs`); no primary-model claim | Unified MCP profiles core/website/media/all | Partial |
| Local harness | §7 | gateway + registry | Partial |

## 6. MCP tools (stdio, local only; no HTTP serving)

Server name `maxrouter`; 7 tools + `multiverse_*` aliases for each
(rename compat). Unified: `ops::MCP_TOOLS` catalogue +
`depth::dispatch_mcp_tool` service layer; unified binary MCP exposes
`website_sites/website_chat/website_snapshot/browser_use_probe` etc.
— **tool-name compatibility (`maxrouter_*`) is not the unified face**;
decide keep-alias vs supersede in §12.

| Tool | Inputs (required*) | Behaviour | Unified | Status |
|---|---|---|---|---|
| `maxrouter_sites` | — | 8 sites offline, capability flags (`nativeTools:false`, `nativeStreaming:false`, `toolBridge:text-marker-sequential`), `lastDiscoveryError`, `discoveryState`, accounts list (no email/cookie/profile ref) | doctor site rows + catalogue | Partial (transport HostLane) |
| `maxrouter_models` | `site*`, account, auth, mode, modality, provider | Actual selectable UI models, opens browser, sends no chat; tested flags exact-identity only; `toolOptIn` labelling; explicit `tool_call` per row | model_display + identity; live picker partial | Partial |
| `maxrouter_chat` | `site*, model*, conversationId*, agent*, messages*` (≤200), tools ≤128, toolChoice, parallelToolCalls (accepted, always sequential), account | One website-UI turn; ≤1 toolCall returned for host execution; unoffered/malformed call refused; guardDecision/guardEscalations sanitized; no attachments/retry/failover | WebsiteGateway + AgentToolLoop (not MCP server) | Partial/HostLane |
| `maxrouter_close_conversation` | `site*, conversationId*, agent*`, account | Close managed local tab only; website history untouched | `depth::ConversationRegistry` close (registry only) | Mapped |
| `maxrouter_model_test` | `site*, model*, auth*`, account, mode, modality, provider, `upTo` 0–5 (default 1, dispatch-free) xor `level` | L0 Listed→L5 Coding loop, no tier skipping, fresh-nonce, hash/count evidence, claims in `model-test-claims.json`, blocked=inconclusive | identity claim + `depth::run_model_test_probe` (fail-closed transport refused) | Mapped (fixture) |
| `maxrouter_accounts` | `action*` list/add/rename/enable/disable/set-active/remove/connect, site, account (stable id), label ≤40, enabled, confirm, profileDisposition retain/delete, method browser/google/cookies/cookie-paste | Remove needs confirm+disposition; connect launches nothing, returns exact CLI/host next step; no rotation | AccountStore + dispatch (destructive needs CLI confirm) | Mapped |
| `maxrouter_status` | `site*`, account, conversationId, agent, model, auth, mode, modality, provider | Read-only checkpoint/stall (attributed only with conversationId+agent, else aggregates), discovery error/state, capability/tested flags; opens no browser, resumes nothing | `ops::site_status` + dispatch; checkpoint attribution absent | Partial |

Echo/test helper name `maxrouter_model_test_echo` appears in
test/harness surface only, not a registered MCP tool.

## 7. Harness API (`maxrouter/harness`)

`BrowserHarness` methods: `listSites, connection, models, chat,
modelTest, status, closeConversation, accounts, dispose`,
`exportModelTestClaims`, discovery state/error accessors,
`createAccountBrowserHarness(options)`, `MAX_HARNESS_CALLS=32`,
`TOOL_BRIDGE`, `MODEL_TEST_TIERS`; connections registry
`connections.json` (+legacy file) via
`connectionsFile/legacyConnectionsFile/readHarnessConnections/
rememberConnection/forgetConnection`. Unified: connections registry
in `depth.rs` (secret fields refused) — Mapped; full harness method
parity Partial/HostLane.

## 8. Configuration, env, on-disk state

`browser.json` per site (`BrowserSiteOptions`, allowlist + bounds,
unknown keys refused): `selectors{composer,send,newChat,assistant,
busy,done,error,modelSelect,providerSelect,modelTrigger,modelOptions,
modelIdAttribute,turnMode,turn,turnAnswer,turnExclude,doneScope}`,
`channel: chrome|msedge|chromium` (exact spellings, never silently
substituted), `executablePath` (absolute, trusted, overrides channel),
`timeoutMs`, `turnTimeoutMs`, `maxConversations`,
`conversationIdleMs`, `captchaWaitMs`, `catalogueScope{mode:Chat,
modality:Text|Code}` (Arena only), `existingBrowser` (absent/true =
already-open browser default; false = isolated opt-in — note stale
comment in `src/config.ts` says absent/false keeps isolated; AGENTS.md
owner revision 2026-12-22 wins), `toolOptIns[{modelId,
acknowledged:"enable tools (untested)",issuedAt,expiresAt}|{modelId,
revoked:true}]`. No endpoint/credential/solver options exist.
Unified `config.rs` validates same allowlist/bounds/channel/
catalogueScope; config-trust (symlink/owner/world-writable refusal)
in `depth::inspect_config_trust`. Status Mapped (fixture).

Env: `MAXROUTER_CONFIG_DIR`, `MAXROUTER_BROWSER_DIR`,
`MAXROUTER_BUG_MONITOR`, `MAXROUTER_HOST_KIND` (+ legacy
`MULTIVERSE_CONFIG_DIR`, `MULTIVERSE_BROWSER_DIR` dual-read);
review-only `MULTIVERSE_*_REVIEW`, `MULTIVERSE_TEST_CHROMIUM`,
`MAXROUTER_ACCEPTANCE_DOUBLE_TEMP_COPY_ONLY`. Error/marker constants
`MAXROUTER_BROWSER_*`, `MAXROUTER_TOOL*` are not env config.
Unified: config-dir resolution mapped; env-name compat Partial.

On-disk (private, owner-only where supported): config dir (new +
legacy dual-read, writes to new), isolated browser profiles per
site/account + preserved mapping profile, `connections.json`,
account registry JSON, `model-test-claims.json`, hash-only bounded
checkpoints (schema-strict; only plaintext: bounded model id, pending
tool name, workspace branch; TTL/count/size bounds; corrupt/expired
never trusted/reset), bug monitor `maxrouter-bugs.jsonl` + summary +
bundle, existing-browser token/IPC state (never in package/logs).
Unified equivalents exist for registry/claims/checkpoint/monitor;
profile-dir layout compatibility with existing user profiles is
**unproven** — migration test required before deletion (§12).

Cookie system (`cookies.mjs`, `SITE_COOKIE_MAP`): map-first
recognition; paste shapes name=value, `Cookie:`/`Set-Cookie:` headers,
curl `-b`, JSON array/wrapper/single/object-map, Netscape, DevTools
tab rows; domain-less rows = selected site; bare value only for exact
reviewed primary (Infinall `refresh_token`; Arena `arena-auth-prod*`
family; others unknown, never invented); Google/other-site/partitioned/
expired rows dropped; validated before launch; applied once to
preserved isolated profile; never persisted/logged/exported; post-import
background discovery, guest sites recorded `signed-in-unproven`,
login-wall failure = precise zero-dispatch error. Unified:
`accounts::validate_cookie_import` validation only — import-into-profile
execution Partial/Manual.

## 9. Feature modules (all 61 `src/` files)

Grouped; every tracked source file named. Unified column = crate module.

| Original files | Feature | Unified | Status |
|---|---|---|---|
| `src/plugin.ts`, `src/config.ts`, `src/core/version.mjs`, `src/doctor.mjs` | TS entries, version/banner, doctor | config.rs, ops.rs | Mapped/HostLane |
| `browser/sites.mjs`, `ui.mjs`, `navigation.mjs`, `network-errors.mjs` | Site registry/maps/candidate maps/entry gates, composer fill/settle/send tiers, picker discover/select, completion stop-detach+stable text, turn-pair, navigation codes, network refusal (418) evidence | maps.rs, drivers.rs, lib.rs, depth.rs | Partial (live) |
| `browser/runtime.mjs`, `cdp-launch.mjs`, `browser-executable.mjs`, `one-browser.mjs`, `window-manager.mjs`, `profiles.mjs` | Playwright-core runtime, browser discovery/channel, one-browser/one-tab-per-site, window/tab budgets, idle eviction, switch queue, isolated profiles | one_browser.rs, cdp_wire.rs (native, better), accounts.rs | Partial (launch wiring/live) |
| `browser/existing-browser.mjs`, `existing-browser-setup.mjs`, `existing-browser-guidance.mjs`, `human-clearance.mjs` | Extension+native-host bridge, setup, FA/EN guidance, human CAPTCHA/login pause + bounded signed-in watch | companion_auth/server, one_browser.rs | DELTA/Partial |
| `browser/provider.mjs`, `host-accounts.mjs`, `connection-command.mjs`, `connection-store.mjs`, `confirmation.mjs` | Host provider/auth faces, account-bound entries, connect flow, connection store, nonce confirmation/helper page | lib.rs gateway, depth.rs ConfirmationSession | Partial/HostLane |
| `browser/accounts.mjs`, `account-management.mjs`, `accounts-cli.mjs`, `account-routing.mjs` | 5/site registry, stable ids, leases, legacy migration, routing/pacing/explicit switch, CLI | accounts.rs, depth.rs | Mapped (fixture) |
| `browser/cookies.mjs` | §8 cookie map/parser/import | accounts.rs validation | Partial |
| `browser/model-identity.mjs`, `model-tests.mjs`, `claim-store.mjs` | ui2/ui3 identity, router-kind honesty, catalogue completeness, L0–L5 claims, owner tool opt-ins | identity.rs, depth.rs | Mapped (ui3 Partial) |
| `browser/tool-calls.mjs`, `tool-result-chunking.mjs`, `agent-guards.mjs`, `request-body.mjs` | Text-marker bridge, repair ×2, bounds, chunk/spill, prose/drift/schema guards, request validation | drivers.rs, depth.rs | Mapped (fixture) |
| `browser/conversations.mjs`, `checkpoint.mjs`, `compaction.mjs`, `stall.mjs`, `turn-deadline.mjs`, `preflight.mjs` | Conversation scope/tab reuse, hash-only checkpoint/resume-verify, explicit compaction, stall pause/resume, deadlines/queue/captcha credit, preflight+pacing | depth.rs, lib.rs | Mapped (fixture) |
| `browser/arena-driver.mjs`, `arena-production.mjs`, `arena-routing.mjs`, `arena-switcher.mjs`, `arena-switch-store.mjs`, `arena-switch-wiring.mjs`, `arena-lifecycle.mjs`, `arena-evidence.mjs` | Arena sections/routing/switcher/lifecycle/evidence (menus, terms, side-by-side), production locator gate | drivers.rs, depth.rs; DOM switcher absent (read-only) | Partial + Manual |
| `browser/deepseek-driver.mjs` | Toggle classify/catalogue/surface/turn verdict | drivers.rs | Mapped logic; live Manual |
| `browser/config.mjs`, `options.mjs`, `local-text.mjs` | Config dirs/merge/trust, option allowlist/bounds, local text handling | config.rs, depth.rs | Mapped |
| `browser/bug-monitor.mjs`, `bug-bundle.mjs`, `diagnostics.mjs`, `hardening.mjs`, `cli-errors.mjs` | Particle monitor sanitize/allowlist, bundle, diagnostics, structural fingerprint/locator-proposal validation, coded CLI errors | ops.rs, maps.rs drift/health, snapshot.rs (extra) | Partial (bundle DELTA) |
| `browser/mcp.mjs`, `harness.mjs` (+`harness.d.mts`) | §6/§7 | ops.rs, depth.rs, unified MCP | Partial/HostLane |

Capability increases in unified with no original counterpart:
dual-protocol gateway, native CDP (no JS runtime), read-only AX
snapshot (`website_snapshot`), companion endpoint, browser-use loop
with site policy. Rejected by design both sides: API-key/official-API
adapter, direct-HTTP replay/token harvesting, CAPTCHA solving/login
automation/fake accounts, Google cookie transplant, automatic
retry/failover/model substitution.

## 10. Docs, examples, scripts, CI, tests (original)

Root docs: README, CHANGELOG, CONTRIBUTING, SECURITY, AGENTS
(policy); `docs/` (26 files): ACCEPTANCE-MATRIX, ACCOUNTS, ARENA-PUBLIC-CATALOGUE,
ARENA-RUNBOOK, BROWSER-MAPPING, BUG-BUNDLE, COMPLETION-PLAN, COOKIES,
DEEPSEEK-CHAT, DIAGNOSTICS, EXISTING-BROWSER,
HANDOFF-2026-12-22-OWNER-CHANGES, HARDENING-PATTERNS, HOSTS-AND-AGENTS,
INSTALL-DEEPSEEK-HARNESS, INSTALL-MAGPIE, INSTALL-OPENCODE,
ONE-BROWSER, OSS-HARNESS-RESEARCH, PUBLIC-UI-REVIEW, QUICKSTART-FA
(only FA doc, owner exception), READINESS, SESSIONS,
SEVEN-SITE-COMPLETION-AUDIT, SINGLE-TAB-MODEL-TESTS, TESTING.
Unified equivalents: `docs/traceability-website.md`,
`website-wave11/16.md`, `browser-use.md`, user guides — **original
install/runbook/cookie/Arena/DeepSeek docs have no full unified
replacement yet**; archive or port before deletion.

Examples (10): `browser.json`, `plugin-options.json`,
`opencode-provider.jsonc`, `opencode-mcp.json`, `claude-code-mcp.json`,
`deepseek-harness-{provider,mcp,coding}.cordis.yml`, `harness.mjs`,
`smoke.mjs`. Scripts (18): acceptance-matrix-report,
browser-network-summary, build-version, claude-code-smoke,
dsh-acceptance, opencode-acceptance, package-smoke, release-ci-gate,
review-{access-gates,duckai-diagnostic,duckai-ui,gemma-bridge,
gemma-second-model,guest-dom,live-flow,public-ui},
setup-existing-browser, simulator-report. CI (`.github/workflows`):
ci, codeql, dependency-review, release (24 required checks gate,
two-number tarball rename, empty release body rule). Tests: 229 files
(176 `test/browser`, 18 fixtures, simulator acceptance matrix with
`liveProof:false`, bug-hunter, host-lane/rename/version/language/
package/invariants suites). Unified test parity is fixture-level;
original simulator/acceptance-matrix and review scripts have no
unified equivalent — port or explicitly retire.

## 11. Gap summary (what still blocks deletion)

1. **Live proof 0/8** in unified; Duck.ai/Gemma guest turn, Arena/
   DeepSeek signed-in locator validation + turn, on Ali's machine in
   the one already-open browser — Manual.
2. **HostLane faces absent**: Magpie V1 8+32 exports, OpenCode 2.x
   `./server`, DSH Cordis adapter, `maxrouter_*` MCP server transport
   + name compat, provider-route (`maxrouter-<site>[--account]`, ui3)
   projection.
3. **DELTA features unverified in unified**: existing-browser default
   flow end-to-end (extension+native-host vs companion transport),
   `bugs timeline`, `bugs bundle`, ui3 account routes, FA/EN guidance
   at setup/doctor/ping failure points.
4. **State migration unproven**: existing profiles/config/claims/
   checkpoints/accounts from original installs readable by unified
   without orphaning sessions.
5. **Docs/examples/scripts/CI** not fully ported (§10); v0.6 working
   tree dirty/unpublished — decide publish-or-abandon before archiving.
6. Fail-closed sites (G4F/T3/AskAI/Infinall) match original behaviour,
   but AskAI/Infinall owner gate decisions and G4F/T3 human-dialog
   re-mapping remain open in both.

## 12. Deletion checklist (all must be checked, with evidence)

- [ ] Ali explicitly approves deletion (capabilities complete, per his
      2026-12-23 rule) — not inferred from this inventory.
- [ ] Live proof: Duck.ai + Gemma guest turns in unified on Ali's
      browser/network; Arena + DeepSeek manual sign-in, locator
      validation, one real turn each; L-tier claims recorded honestly.
- [ ] Full agent proof via website model in unified: read/search,
      write/edit, run tests, see error, self-fix, multi-step.
- [ ] Host faces decided: Magpie/OpenCode/DSH/`maxrouter_*` MCP either
      implemented in unified/host lane or explicitly retired by Ali.
- [ ] Existing-browser default proven equivalent (one tab, no second
      browser, background discovery, precise setup guidance FA/EN) or
      companion flow accepted by Ali as replacement.
- [ ] `bugs timeline` + `bugs bundle` implemented or retired.
- [ ] Migration test: real original config/profiles/accounts/claims
      imported or safely coexisted; no session orphaned; uninstall of
      original leaves unified working.
- [ ] Docs ported/archived: install guides, COOKIES, ARENA-RUNBOOK,
      DEEPSEEK-CHAT, EXISTING-BROWSER, QUICKSTART-FA, BUG-BUNDLE.
- [ ] v0.6 dirty tree resolved (published or consciously discarded);
      final original release/tag archived; repo archived read-only
      before any hard delete; local lane clones pruned only after.
- [ ] No other project depends on `maxrouter` package/exports
      (grep unified + OMNIX + host configs); npm/GitHub deprecation
      notice if published anywhere.
- [ ] Rollback path kept until Ali's own machine proves unified build
      (install → connect → chat → agent loop) end-to-end.

Until every box is checked: **keep original repo and v0.5/v0.6
artefacts; unified website section is a strong fixture-proven
equivalent, not yet a proven replacement.**
