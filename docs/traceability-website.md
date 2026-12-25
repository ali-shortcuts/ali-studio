# Traceability — website (MaxRouter → unified Rust)

Wave 18 lane WEBSITE (wave 17 audit; wave 18 depth fills in `crates/website/src/depth.rs`). Source audited: MaxRouter clone
`~/workspace/projects/repo-unification-review/maxrouter` at commit
`94f218b` (v0.3 in development; README: latest release 0.2). Target:
`crates/website` in `~/workspace/projects/unified-rust`. Machine-checked
copy of this matrix: `crates/website/src/traceability.rs`
(`TRACEABILITY`, `coverage()`); tests pin that every site, CLI command
and MCP tool has a row and that no row claims live verification.
Harness (no browser, no network):
`cargo run -j2 -p unified-website --example wave17_traceability_check`;
wave-18 fixture proof: `cargo run -j2 -p unified-website --example wave18_depth_check`.

## Completion rule (Ali, wave 17)

Completion = **exact implementation OR a summarized better/stronger
compatible equivalent**, with test/live proof documented per row.
`EquivalentBetter` rows name the difference and why it is stronger
(native CDP instead of Playwright/JS, read-only AX snapshot, companion
endpoint for the already-open Chrome, dual-protocol gateway). Capability
increases are welcome; honesty is not negotiable: a reviewed map is not
live acceptance, fixture proof is not a live turn, and
`live_verified=false` for every site until a real turn in the one
already-open browser proves it. One-browser rule throughout: never a
second browser, never login/CAPTCHA bypass, never fake accounts,
fail-closed with zero dispatch where unmapped/gated.

## Dropped by design (Ali, wave 20)

An original part that is incompatible, meaningless, or harmful is
dropped entirely and replaced by a compatible stronger equivalent
where one exists. Such rows are documented as
`RejectedByDesign` / dropped-by-design, excluded from the parity
denominator, and are **not deletion blockers** for the original
tools. Website examples: cookie-paste connect (never worked,
stealable credential → signed-in tab in the one browser),
second/fresh browser per site (broke signed-in sites → one
browser, persistent tab per site, companion endpoint), guessed
selectors (→ candidate evidence + fail-closed + read-only
snapshot), CAPTCHA/login bypass, Google cookie transplant,
direct-HTTP replay/token harvesting, API-key adapter, and
automatic retry/failover/model substitution (→ exactly-once
refusal). Genuine capability gaps (guest live turns, manual
sign-in proof) remain blockers and are listed as such.

## Score

- Rows: **84** — implemented 52, equivalent-better 4,
  partial 16, missing-code 0, manual-Ali 1,
  host-lane 3, rejected/dropped-by-design 8 (wave 20: cookie-paste
  reclassified from partial; second-browser and guessed-selector
  rows added).
- **Code parity: 88.9%** = (implemented + equivalent-better +
  0.5×partial) / code-owned rows (72). Manual/host/dropped rows
  are excluded from the denominator and are not deletion blockers.
- Live tiers: fixture-only 47, guest-live-pending 14,
  login-manual-pending 9, fail-closed 4, not-applicable 10.
  **Live proof in this crate: still 0 sites `live_verified`** —
  wave 18 is fixture proof only; no browser was launched and no
  live turn is claimed.

## Gap owners (remaining)

- **Code:** no missing-code rows remain. Remaining partials are
  live/host-bound halves: guest site turns + picker select,
  connect execution, MCP sites/models/chat/status transport and
  checkpoint attribution, isolated-profile launch wiring, gate
  detection depth, rename headers/routes, arena DOM switcher and
  production locator validation.
- **Ali manual:** DeepSeek + Arena sign-in in the one browser
  (then live locator validation before any dispatch);
  AskAI/Infinall owner gate decisions; G4F/T3 human dialog
  handling before re-mapping; guest Duck.ai/Gemma live turn on
  his network/browser for live proof.
- **Host lane:** Magpie V1 exports + 32 slot exports, OpenCode
  2.x server face, DeepSeek Harness routes, MCP server transport.
- **Rejected by design:** API-key/official-API adapter,
  direct-HTTP replay/token harvesting, CAPTCHA solving/login
  automation/fake accounts, Google cookie transplant, automatic
  retry/failover/model substitution.

## What wave 18 filled (code, fixture-tested)

New module `crates/website/src/depth.rs` (+ `lib.rs` wiring,
`examples/wave18_depth_check.rs`), 9 wave-18 tests:

- All 9 missing rows: `forget_profile`/`forget_mapping_profile`
  (marker + canonical containment + confirm; unmarked/symlink
  dirs never deleted), `inspect_arena_perception/snapshot` +
  clear plan (plan only), `prove_turn_pair`, `ConfirmationSession`
  (one-time token-bound page, no token/credential in HTML),
  `chunk_tool_result`/`ChunkAssembler` spill with acks+hashes,
  explicit-only compaction plan/verify, arena lifecycle
  evaluate/resume tokens, stable account ids + leases + legacy
  migration.
- Partial halves: doctor browser-probe classification, bugs
  export atomic file write, window planner/LRU eviction plan +
  switch queue, config trust (symlink/mode/owner), catalogue
  completeness verdict, agent guards (prose/drift/schema),
  durable hash-only checkpoint store, L0-L5 probe runner
  (live transport refused pre-call on fail-closed sites),
  preflight/pacing/deadline, navigation codes, structural
  fingerprint + locator-proposal validation, harness
  connections registry, account routing/pacing, MCP service
  layer, conversation close registry, stall resume planning,
  read-only inspect loop, accounts-remove profile disposition.
- Browser-use integration: perceptions feed arena inventory,
  fingerprint and locator validation; `browser_use_site_policy`
  is read-only for login-gated/unmapped sites (arena included),
  host-pinned, zero blind retries; guest sites keep
  confirm-risky. Fixture proof runs the browser-use loop on the
  local fixture page under that policy shape.
- Honesty: eviction/clear/switch are plans, not executions;
  closing a conversation never closes the tab; blocked probe
  evidence is never a pass; `live_verified=false` everywhere.

## What wave 17 filled (code, fixture-tested)

- `identity.rs` — scoped `ui2-` identity, router-label honesty,
  placeholder refusal, legacy migration, L0–L5 claims, owner
  tool opt-ins.
- `config.rs` — `browser.json` allowlist/bounds, channel rules,
  Arena-only `catalogueScope`, config-dir resolution, merge
  semantics.
- `ops.rs` — CLI parser, MCP catalogue, offline doctor/status,
  bug-monitor sanitize + JSONL summary.
- `traceability.rs` — this registry + coverage math + honesty
  tests.

## Matrix

| Area | Item | MaxRouter source | Rust impl / equivalent | Test | Status | Live tier | Owner |
|---|---|---|---|---|---|---|---|

| site | duckai guest chat + radio picker | sites.mjs, ui.mjs | maps::builtin_selector_map, website_chat_evidence, drivers descriptor | maps/lib wave11-16 tests | Partial | GuestLivePending | Code |
| site | gemma guest chat + custom-menu picker | sites.mjs, ui.mjs | maps::builtin_selector_map, website_chat_evidence | maps/lib wave11-16 tests | Partial | GuestLivePending | Code |
| site | deepseek toggle-mode structural driver | deepseek-driver.mjs | drivers DEEPSEEK_MODES/toggle/surface/turn verdict; dispatch gated | drivers deepseek tests | Partial | LoginManualPending | AliManual |
| site | arena candidate Chat+Text/Code driver | arena-driver.mjs, arena-production.mjs | drivers arena sections/routing; maps candidate; dispatch always refused | drivers arena tests | Partial | LoginManualPending | AliManual |
| site | g4f partial map fail-closed | sites.mjs CANDIDATE_MAPS | maps::candidate_map + candidate_dispatch_gate | maps candidate tests | Implemented | FailClosed | Code |
| site | t3-chat partial map fail-closed (hCaptcha stop) | sites.mjs CANDIDATE_MAPS | maps::candidate_map + gate; challenge classification | maps/one_browser tests | Implemented | FailClosed | Code |
| site | askai signup/trial gate fail-closed | sites.mjs SITE_ENTRY_GATES | drivers descriptor owner-decision gate; maps gate-only | drivers/maps tests | Implemented | FailClosed | AliManual |
| site | infinall Terms/verification gate fail-closed | sites.mjs SITE_ENTRY_GATES | drivers descriptor owner-decision gate; maps gate-only | drivers/maps tests | Implemented | FailClosed | AliManual |
| cli | doctor [--json] | src/doctor.mjs | ops::doctor_report + depth::doctor_report_with_probe/classify_browser_probe + parse_cli | ops wave17 doctor/cli tests | Implemented | FixtureOnly | Code |
| cli | bugs [--json] | bug-monitor.mjs | ops::summarize_bug_jsonl + parse_cli | ops wave17 bug test | Implemented | FixtureOnly | Code |
| cli | bugs export [--json] | bug-monitor.mjs exportBugMonitor | depth::export_bugs_to_file atomic private write of sanitized summary | ops wave17 bug test | Implemented | FixtureOnly | Code |
| cli | connect <site> (browser/guest) | connection-command.mjs, runtime authorize | ops::parse_cli/connect args; one_browser::connect_site | ops/one_browser tests | Partial | GuestLivePending | Code |
| cli | connect --google (manual Path 1) | connection-command.mjs | ops parse only; manual sign-in never automated | ops wave17 cli test | Partial | LoginManualPending | AliManual |
| cli | connect --cookies (own-site Path 2) DROPPED-BY-DESIGN | cookies.mjs, connection-command.mjs | dropped: cookie paste never worked, stealable credential; stronger equivalent = signed-in tab in the one already-open browser | accounts cookie tests | RejectedByDesign | NotApplicable | ByDesign |
| cli | accounts list\|add\|rename\|enable\|disable\|set-active | accounts-cli.mjs, account-management.mjs | accounts::AccountStore + ops::parse_cli | accounts/ops tests | Implemented | FixtureOnly | Code |
| cli | accounts remove --confirm --keep/--delete-profile | accounts-cli.mjs | ops parse + depth::account_profile_disposition marker-proved delete/keep | ops wave17 cli test | Implemented | FixtureOnly | Code |
| cli | inspect <site> (selector mapping) | bin/inspect-controls.mjs | snapshot/browser-use perception + depth::InspectSession read-only loop (no act step) | snapshot tests | Implemented | FixtureOnly | Code |
| cli | forget <site> <uuid> --confirm | profiles.mjs removeProfile | depth::forget_profile marker+containment+confirm deletion | ops wave17 cli test | Implemented | NotApplicable | Code |
| cli | forget <site> --mapping-profile --confirm | profiles.mjs | depth::register_profile/forget_mapping_profile preserved mapping profile | ops wave17 cli test | Implemented | NotApplicable | Code |
| cli | inspect-arena menu views/summary/clear | bin/inspect-arena-menus.mjs | depth::inspect_arena_perception/snapshot + arena_clear_plan (plan only, human confirm) | depth wave18 tests | Implemented | LoginManualPending | Code |
| mcp | maxrouter_sites | mcp.mjs | ops::doctor_report site rows + MCP_TOOLS catalogue | ops wave17 tests | Partial | FixtureOnly | HostLane |
| mcp | maxrouter_models | mcp.mjs, ui discoverModels | model_display discovery + identity; live picker read partial | model_display/identity tests | Partial | GuestLivePending | Code |
| mcp | maxrouter_chat (text-marker tool bridge) | mcp.mjs, harness.mjs | WebsiteGateway + AgentToolLoop (gateway shape, not MCP server) | lib gateway tests | Partial | GuestLivePending | HostLane |
| mcp | maxrouter_close_conversation | mcp.mjs, conversations.mjs | depth::ConversationRegistry close (registry only, tab/session preserved) + MCP service | lib session tests | Implemented | FixtureOnly | Code |
| mcp | maxrouter_model_test L0-L5 | model-tests.mjs | identity claim + depth::run_model_test_probe (live transport gate-refused on fail-closed sites) | identity wave17 claim test | Implemented | GuestLivePending | Code |
| mcp | maxrouter_accounts | mcp.mjs, account-management.mjs | accounts store + depth::dispatch_mcp_tool service layer (destructive needs CLI confirm) | accounts/ops tests | Implemented | FixtureOnly | Code |
| mcp | maxrouter_status | mcp.mjs, checkpoint/stall | ops::site_status + depth::dispatch_mcp_tool; checkpoint attribution in status output absent | ops/depth wave18 tests | Partial | FixtureOnly | Code |
| mcp | multiverse_* aliases | mcp.mjs rename compat | ops::resolve_mcp_tool alias resolution | ops wave17 mcp test | Implemented | FixtureOnly | None |
| host | Magpie V1 eight providers + 32 account slot exports | opencode.mjs, index.mjs, provider.mjs | none in crate (host projection is unified/host lane) | none | HostLane | FixtureOnly | HostLane |
| host | OpenCode 2.x ./server provider + tool_calls | opencode2.mjs, plugin.ts | WebsiteGateway OpenAI/Anthropic shapes as substrate | lib gateway tests | HostLane | FixtureOnly | HostLane |
| host | DeepSeek Harness native provider routes | integrations/deepseek-harness | none in crate | none | HostLane | FixtureOnly | HostLane |
| host | harness API (connections registry) | harness.mjs | depth::save/load_connections registry (secret fields refused) + companion/one_browser | one_browser tests | Implemented | FixtureOnly | Code |
| host | unified gateway OpenAI/Anthropic website models (capability increase) | provider.mjs host faces | better equivalent: WebsiteGateway both protocols, exactly-once sessions, buffered streaming honesty | lib gateway tests | EquivalentBetter | GuestLivePending | Code |
| browser | one browser, one tab per site, session preserved | one-browser.mjs, window-manager.mjs | one_browser plan/reuse/registry + CDP wire | one_browser/cdp_wire tests | Implemented | GuestLivePending | Code |
| browser | window/tab budgets, idle eviction, switch queue | one-browser.mjs, window-manager.mjs | depth::plan_window LRU idle eviction plan (active/busy/login never evicted) + SwitchQueue | one_browser tests | Implemented | FixtureOnly | Code |
| browser | isolated profiles per site/account | profiles.mjs, accounts.mjs | accounts profile dirs + one_browser profile marker | accounts/one_browser tests | Partial | FixtureOnly | Code |
| browser | CDP transport (native, loopback only) | runtime.mjs (Playwright) | better equivalent: cdp_wire + WsClient native strict RFC6455/HTTP, no JS runtime, loopback-only dial | cdp_wire/lib tests | EquivalentBetter | GuestLivePending | Code |
| browser | composer fill/settle/send tiers exactly-once | ui.mjs sendChat | lib chat path gates + ComposerFillGuard | lib wave11-16 tests | Implemented | GuestLivePending | Code |
| browser | completion: stop-detach + stable text, busy/error | ui.mjs, turn-deadline.mjs | drivers::CompletionTracker + lib poll | drivers/lib tests | Implemented | GuestLivePending | Code |
| browser | turn-pair alternation proof (opt-in) | ui.mjs turnMode | depth::prove_turn_pair opt-in alternation/hash proof | depth wave18 tests | Implemented | FixtureOnly | Code |
| browser | picker discovery/select exact model | ui.mjs discoverModels/selectModel | model_display + drivers parse; live select partial | model_display/drivers tests | Partial | GuestLivePending | Code |
| browser | network refusal evidence (Duck 418 fail-fast) | ui.mjs network observer, network-errors.mjs | lib NetworkEvidence + classify; never resent | lib wave12/16 tests | Implemented | GuestLivePending | Code |
| browser | navigation failure codes / allowed navigation | navigation.mjs | depth::classify_navigation/navigation_failure_code + one_browser allowlist | one_browser tests | Implemented | FixtureOnly | Code |
| browser | CAPTCHA/login/quota gate detection, human pause | ui.mjs, human-clearance.mjs, stall.mjs | accounts gate/quota classifiers + one_browser classify_page | accounts/one_browser tests | Partial | LoginManualPending | AliManual |
| browser | preflight before dispatch + pacing | preflight.mjs | depth::preflight_dispatch gate+page-state+pacing+queue | lib gate tests | Implemented | FixtureOnly | Code |
| browser | turn deadline / queue timeout / captcha credit | turn-deadline.mjs | depth::turn_deadline_budget queue timeout + capped captcha credit | lib wave16 tests | Implemented | FixtureOnly | Code |
| browser | confirmation page (connect callback) | confirmation.mjs | depth::ConfirmationSession one-time token-bound page (no token/credential in HTML) | companion tests | Implemented | FixtureOnly | Code |
| agent | text-marker tool calls, repair x2, bounds | tool-calls.mjs | drivers AgentToolLoop/classify/repair | drivers agent tests | Implemented | GuestLivePending | Code |
| agent | agent guards: prose claim, marker drift, schema audit | agent-guards.mjs | depth::audit_agent_reply prose/drift + audit_tool_schema | drivers agent tests | Implemented | FixtureOnly | Code |
| agent | tool-result chunking + spill descriptor | tool-result-chunking.mjs | depth::chunk_tool_result/ChunkAssembler ack+hash spill descriptor | drivers bound test | Implemented | FixtureOnly | Code |
| agent | conversation scope, headers agreement, tab reuse | conversations.mjs | depth::ConversationRegistry + conversation_scope_agrees headers agreement | lib gateway tests | Implemented | FixtureOnly | Code |
| agent | durable hash-only checkpoint + resume verify | checkpoint.mjs | depth::save/load_checkpoint atomic hash-only durable store, tamper/binding refusal | drivers snapshot tests | Implemented | FixtureOnly | Code |
| agent | compaction rollover (explicit only) | compaction.mjs | depth::plan_compaction/verify_compaction_rollover explicit-only | lib bound tests | Implemented | FixtureOnly | Code |
| agent | stall pause/resume, explicit provider switch | stall.mjs | depth::plan_stall_resume explicit switch only, no auto-retry | drivers stop tests | Implemented | FixtureOnly | Code |
| accounts | registry 5/site, labels, enable/active, JSON store | accounts.mjs | accounts::AccountStore | accounts tests | Implemented | FixtureOnly | None |
| accounts | stable account ids, leases, legacy migration | accounts.mjs, account-routing.mjs | depth::stable_account_id/migrate_legacy_accounts/LeaseManager | depth wave18 tests | Implemented | FixtureOnly | Code |
| accounts | account routing: blocked decision, switch plan, pacing | account-routing.mjs | depth::route_account active-only, pacing wait, explicit-switch candidates | accounts state tests | Implemented | FixtureOnly | Code |
| accounts | own-site cookie validation, Google cookies refused | cookies.mjs | accounts::validate_cookie_import | accounts cookie tests | Implemented | FixtureOnly | None |
| identity | scoped ui2 identity, router kind, legacy migration | model-identity.mjs | identity::create_model_identity/migrate_legacy_unique | identity wave17 tests | Implemented | FixtureOnly | None |
| identity | catalogue completeness assessment | model-identity.mjs assessCatalogueCompleteness | depth::assess_catalogue_completeness complete/incomplete/unknown verdict | model_display tests | Implemented | FixtureOnly | Code |
| identity | model-test claims L0-L5 + capability flags | model-tests.mjs | identity::ModelTestClaim | identity wave17 claim test | Implemented | FixtureOnly | None |
| identity | owner tool opt-in (untested, expiring) | model-tests.mjs | identity::normalize/active_tool_opt_in + config wiring | identity/config wave17 tests | Implemented | FixtureOnly | None |
| config | browser.json options allowlist + bounds | options.mjs, config.mjs | config::validate/parse/merge/effective_browser | config wave17 tests | Implemented | FixtureOnly | None |
| config | config trust: symlink/owner/world-writable refusal | config.mjs, local-text.mjs | depth::inspect_config_trust/read_trusted_config symlink/mode/owner refusal | config wave17 dirs test | Implemented | FixtureOnly | Code |
| config | rename compat: dirs, env, routes, headers, markers | README rename section | config dirs + mcp aliases + legacy tool marker; headers/routes host lane | config/ops/drivers tests | Partial | FixtureOnly | HostLane |
| arena | section taxonomy + routing decision | arena-routing.mjs, sites.mjs | drivers ArenaSection/route_arena_request | drivers arena tests | Implemented | FixtureOnly | None |
| arena | evidence capture classification (menus/terms/side-by-side) | arena-evidence.mjs | depth::inspect_arena inventory classification menus/terms/side-by-side/login/captcha | maps candidate tests | Implemented | LoginManualPending | Code |
| arena | lifecycle evaluate/resume | arena-lifecycle.mjs | depth::evaluate_arena_lifecycle/verify_arena_resume token-bound | depth wave18 tests | Implemented | FixtureOnly | Code |
| arena | section switcher/store/wiring | arena-switcher.mjs, arena-switch-*.mjs | routing switch decision partial; DOM switch absent (browser-use read-only on arena) | drivers arena tests | Partial | LoginManualPending | Code |
| arena | production driver locator validation gate | arena-driver.mjs, arena-production.mjs | candidate gate refuses all dispatch (stricter) | maps/drivers tests | Partial | LoginManualPending | AliManual |
| deepseek | toggle classify, catalogue, surface, turn verdict | deepseek-driver.mjs | drivers deepseek section | drivers deepseek tests | Implemented | FixtureOnly | None |
| deepseek | live select/send/fresh-chat in signed-in tab | deepseek-driver.mjs | none; dispatch gated pending sign-in | none | ManualAli | LoginManualPending | AliManual |
| diagnostics | bug monitor sanitize/summary, allowlist only | bug-monitor.mjs, diagnostics.mjs | ops sanitize/summarize + WebsiteMonitorEvent sink | ops/lib monitor tests | Implemented | FixtureOnly | Code |
| diagnostics | structural fingerprint + locator proposal validation | hardening.mjs | maps drift/health partial; fingerprint absent | maps drift tests | Implemented | FixtureOnly | Code |
| diagnostics | selector map drift/health tracking | sites.mjs mappingReport | maps diff/health/tracker | maps tests | Implemented | FixtureOnly | None |
| diagnostics | accessibility snapshot (capability increase, read-only) | n/a (research pattern) | better equivalent/extra: snapshot module, bounded + sensitive values redacted, no act-by-ref | snapshot tests | EquivalentBetter | FixtureOnly | None |
| diagnostics | companion endpoint + auth (capability increase) | n/a (one-browser companion) | better equivalent/extra: companion_auth/server, loopback + paired token, already-open Chrome without second browser | companion tests | EquivalentBetter | FixtureOnly | None |
| policy | API-key / official-API adapter | README browser-only | none, refused by config allowlist | config wave17 test | RejectedByDesign | NotApplicable | ByDesign |
| policy | direct-HTTP protocol replay / token harvesting | README, ARENA-RUNBOOK | none; UI/CDP only | n/a | RejectedByDesign | NotApplicable | ByDesign |
| policy | CAPTCHA solving / login automation / fake accounts | README CAPTCHA behaviour | detect + human pause only | accounts/one_browser tests | RejectedByDesign | NotApplicable | ByDesign |
| policy | Google cookie transplant | cookies.mjs | accounts validation refuses Google cookies | accounts cookie tests | RejectedByDesign | NotApplicable | ByDesign |
| policy | automatic retry/failover/model substitution | README deliberate limits | exactly-once refusal paths | lib/drivers tests | RejectedByDesign | NotApplicable | ByDesign |
| policy | second/fresh browser per site DROPPED-BY-DESIGN | early MaxRouter launch paths | dropped: second browser broke signed-in sites; stronger equivalent = one already-open browser, persistent tab per site, companion endpoint | one_browser/companion tests | RejectedByDesign | NotApplicable | ByDesign |
| policy | guessed selectors for unmapped sites DROPPED-BY-DESIGN | candidate maps | dropped: wrong-control risk; stronger equivalent = candidate evidence + fail-closed dispatch + read-only snapshot | maps candidate tests | RejectedByDesign | NotApplicable | ByDesign |

## Remaining live proof (Ali's machine, one browser)

1. Duck.ai guest turn in the already-open browser (tab reuse, picker,
   Send/Ask drift, stop-detach + stable text; HTTP 418 refused exactly,
   never resent/bypassed).
2. Gemma guest turn + follow-up in the same browser/profile.
3. DeepSeek/Arena: Ali signs in manually, then live locator validation
   before any dispatch; only then can a row move to live-proven.
4. G4F/T3 reviewed mapping after human dialog handling; AskAI/Infinall
   owner gate decision.

## Wave 19 depth fills (fixture-proven, `crates/website/src/depth.rs` only)

No matrix status flips: every partial below keeps its live/host
half, so code parity stays **88.4%** and `live_verified=false`
for every site. What closed is each locally fillable half:

- **Picker** (duckai/gemma rows): `parse_picker_options`
  (radio/menuitem/option roles, selected state from element
  states only), `plan_picker_select` (exact label only;
  absent/ambiguous/disabled/gated/unmapped-picker refuse, no
  substitution), `verify_picker_selection` (exactly one selected,
  exact match). Live select in the tab remains Ali-machine proof.
- **Gate detection depth**: `classify_gate` — captcha / login
  (password field) / quota / rate-limit / signup-trial / terms /
  human-dialog / owner-decision classification from bounded
  structural signals, with wait-human vs refuse-owner-decision
  actions; askai/infinall always owner-decision. Detection only,
  never bypass.
- **Locator validation** (arena production gate):
  `validate_locator_set` — named proposals, all-or-nothing,
  bound to the structural fingerprint (stale surface refuses),
  duplicate name/ref refusal; a valid set on a gated site is
  evidence only (`dispatch_allowed=false`).
- **Connect execution fixture**: `execute_connect` state machine
  over a `ConnectTransport` trait + `FixtureConnectTransport`
  (tab reuse/session preserved, allowed-navigation check, gate
  page states → wait-human); Google/cookie modes manual-only with
  the transport untouched; second browser identity refuses
  (`ONE_BROWSER_VIOLATION`); live transport on a fail-closed site
  refuses before any call. Live connect remains host/Ali proof.
- **MCP transport types**: JSON-RPC 2.0 message contract
  (`handle_mcp_jsonrpc`: initialize/ping/tools/list/tools/call,
  notifications silent, batches refused, ids preserved, tool
  refusals as `isError` content) over the existing service layer,
  plus `mcp_status_with_checkpoint` (checkpoint attribution:
  binding-verified site/conversation/tools/steps, no content
  exposed). Stdio/HTTP transport wiring remains host lane.
- **Isolated profiles**: `plan_isolated_profile` (marker-required
  profile dir + launch args); account isolation refuses execution
  under the one-browser rule, mapping profiles are read-only
  evidence plans.
- **Rename compat**: `resolve_legacy_header` /
  `resolve_legacy_route` (multiverse→maxrouter headers/routes,
  unknown/traversal refuse) for the host lane to wire.
- **Arena switcher**: `plan_arena_section_switch` (unique
  validated section control, plan-only, dispatch stays closed
  until manual sign-in + live locator validation).
- Tests: depth wave19 6/6 targeted (`-j2`); see lane report.
  Remaining owners unchanged: Ali manual (sign-ins, gate
  decisions, guest live turns), host lane (Magpie/OpenCode/
  DeepSeek Harness faces, MCP transport wiring).
