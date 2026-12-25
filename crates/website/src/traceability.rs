//! Wave 18 traceability registry (wave 17 audit, wave 18 depth fills): every MaxRouter site, command,
//! and feature mapped to its unified-Rust implementation, test
//! evidence, live tier, and gap owner.
//!
//! Source of truth for the audit: the MaxRouter clone at
//! `~/workspace/projects/repo-unification-review/maxrouter`
//! (v0.3 in development, commit `94f218b`). The human-readable
//! matrix is `docs/traceability-website.md`; this registry is the
//! machine-checked copy — tests pin that all eight sites, all CLI
//! commands, and all seven MCP tools have rows, that no row claims
//! live verification, and that every gap names its owner (code vs
//! Ali's manual sign-in vs host lane vs rejected by design).
//!
//! Honesty rules: a reviewed map is not live acceptance, fixture
//! proof is not a live turn, `live_verified` stays false for every
//! site, and a fail-closed row is a correct outcome — not a gap to
//! paper over by guessing selectors or bypassing a gate.

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum RowStatus {
    /// Implemented in `crates/website` with fixture tests.
    Implemented,
    /// Not byte-exact, but a summarized better/stronger compatible
    /// equivalent with test proof (Ali, wave 17): counts as
    /// complete in the matrix, with the difference documented.
    EquivalentBetter,
    /// Decision logic ported; live wiring or a sub-path missing.
    Partial,
    /// Absent; fillable in code without Ali or a browser.
    MissingCode,
    /// Blocked on Ali's manual sign-in / owner gate decision.
    ManualAli,
    /// Belongs to a host/other crate lane, not `crates/website`.
    HostLane,
    /// Dropped by design (Ali, wave 20): an incompatible,
    /// meaningless, or harmful original part is dropped entirely
    /// and replaced by a compatible stronger equivalent where one
    /// exists (named in `rust_impl`). Dropped rows are documented
    /// here, excluded from the parity denominator, and are NOT
    /// deletion blockers for the original tools.
    RejectedByDesign,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LiveTier {
    /// Fixture/scripted-transport proof only.
    FixtureOnly,
    /// Guest live turn still to prove in the one already-open browser.
    GuestLivePending,
    /// Login-gated; Ali signs in manually first, then live proof.
    LoginManualPending,
    /// Correctly refuses with zero dispatch until mapped/decided.
    FailClosed,
    NotApplicable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GapOwner {
    Code,
    AliManual,
    HostLane,
    ByDesign,
    None,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct TraceRow {
    pub area: &'static str,
    pub item: &'static str,
    pub source: &'static str,
    pub rust_impl: &'static str,
    pub test: &'static str,
    pub status: RowStatus,
    pub live_tier: LiveTier,
    pub owner: GapOwner,
}

use GapOwner as O;
use LiveTier as L;
use RowStatus as S;

const fn row(
    area: &'static str,
    item: &'static str,
    source: &'static str,
    rust_impl: &'static str,
    test: &'static str,
    status: S,
    live_tier: L,
    owner: O,
) -> TraceRow {
    TraceRow { area, item, source, rust_impl, test, status, live_tier, owner }
}

pub const TRACEABILITY: &[TraceRow] = &[
    // --- Sites -------------------------------------------------------
    row("site", "duckai guest chat + radio picker", "sites.mjs, ui.mjs", "maps::builtin_selector_map, website_chat_evidence, drivers descriptor", "maps/lib wave11-16 tests", S::Partial, L::GuestLivePending, O::Code),
    row("site", "gemma guest chat + custom-menu picker", "sites.mjs, ui.mjs", "maps::builtin_selector_map, website_chat_evidence", "maps/lib wave11-16 tests", S::Partial, L::GuestLivePending, O::Code),
    row("site", "deepseek toggle-mode structural driver", "deepseek-driver.mjs", "drivers DEEPSEEK_MODES/toggle/surface/turn verdict; dispatch gated", "drivers deepseek tests", S::Partial, L::LoginManualPending, O::AliManual),
    row("site", "arena candidate Chat+Text/Code driver", "arena-driver.mjs, arena-production.mjs", "drivers arena sections/routing; maps candidate; dispatch always refused", "drivers arena tests", S::Partial, L::LoginManualPending, O::AliManual),
    row("site", "g4f partial map fail-closed", "sites.mjs CANDIDATE_MAPS", "maps::candidate_map + candidate_dispatch_gate", "maps candidate tests", S::Implemented, L::FailClosed, O::Code),
    row("site", "t3-chat partial map fail-closed (hCaptcha stop)", "sites.mjs CANDIDATE_MAPS", "maps::candidate_map + gate; challenge classification", "maps/one_browser tests", S::Implemented, L::FailClosed, O::Code),
    row("site", "askai signup/trial gate fail-closed", "sites.mjs SITE_ENTRY_GATES", "drivers descriptor owner-decision gate; maps gate-only", "drivers/maps tests", S::Implemented, L::FailClosed, O::AliManual),
    row("site", "infinall Terms/verification gate fail-closed", "sites.mjs SITE_ENTRY_GATES", "drivers descriptor owner-decision gate; maps gate-only", "drivers/maps tests", S::Implemented, L::FailClosed, O::AliManual),
    // --- CLI commands --------------------------------------------------
    row("cli", "doctor [--json]", "src/doctor.mjs", "ops::doctor_report + depth::doctor_report_with_probe/classify_browser_probe + parse_cli", "ops wave17 doctor/cli tests", S::Implemented, L::FixtureOnly, O::Code),
    row("cli", "bugs [--json]", "bug-monitor.mjs", "ops::summarize_bug_jsonl + parse_cli", "ops wave17 bug test", S::Implemented, L::FixtureOnly, O::Code),
    row("cli", "bugs export [--json]", "bug-monitor.mjs exportBugMonitor", "depth::export_bugs_to_file atomic private write of sanitized summary", "ops wave17 bug test", S::Implemented, L::FixtureOnly, O::Code),
    row("cli", "connect <site> (browser/guest)", "connection-command.mjs, runtime authorize", "ops::parse_cli/connect args; one_browser::connect_site", "ops/one_browser tests", S::Partial, L::GuestLivePending, O::Code),
    row("cli", "connect --google (manual Path 1)", "connection-command.mjs", "ops parse only; manual sign-in never automated", "ops wave17 cli test", S::Partial, L::LoginManualPending, O::AliManual),
    row("cli", "connect --cookies (own-site Path 2) DROPPED-BY-DESIGN", "cookies.mjs, connection-command.mjs", "dropped: cookie paste never worked and creates a stealable credential; stronger equivalent = signed-in tab in the one already-open browser (validation code kept only to refuse unsafe imports)", "accounts cookie tests", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("cli", "accounts list|add|rename|enable|disable|set-active", "accounts-cli.mjs, account-management.mjs", "accounts::AccountStore + ops::parse_cli", "accounts/ops tests", S::Implemented, L::FixtureOnly, O::Code),
    row("cli", "accounts remove --confirm --keep/--delete-profile", "accounts-cli.mjs", "ops parse + depth::account_profile_disposition marker-proved delete/keep", "ops wave17 cli test", S::Implemented, L::FixtureOnly, O::Code),
    row("cli", "inspect <site> (selector mapping)", "bin/inspect-controls.mjs", "snapshot/browser-use perception + depth::InspectSession read-only loop (no act step)", "snapshot tests", S::Implemented, L::FixtureOnly, O::Code),
    row("cli", "forget <site> <uuid> --confirm", "profiles.mjs removeProfile", "depth::forget_profile marker+containment+confirm deletion", "ops wave17 cli test", S::Implemented, L::NotApplicable, O::Code),
    row("cli", "forget <site> --mapping-profile --confirm", "profiles.mjs", "depth::register_profile/forget_mapping_profile preserved mapping profile", "ops wave17 cli test", S::Implemented, L::NotApplicable, O::Code),
    row("cli", "inspect-arena menu views/summary/clear", "bin/inspect-arena-menus.mjs", "depth::inspect_arena_perception/snapshot + arena_clear_plan (plan only, human confirm)", "depth wave18 tests", S::Implemented, L::LoginManualPending, O::Code),
    // --- MCP tools -------------------------------------------------------
    row("mcp", "maxrouter_sites", "mcp.mjs", "ops::doctor_report site rows + MCP_TOOLS catalogue", "ops wave17 tests", S::Partial, L::FixtureOnly, O::HostLane),
    row("mcp", "maxrouter_models", "mcp.mjs, ui discoverModels", "model_display discovery + identity; live picker read partial", "model_display/identity tests", S::Partial, L::GuestLivePending, O::Code),
    row("mcp", "maxrouter_chat (text-marker tool bridge)", "mcp.mjs, harness.mjs", "WebsiteGateway + AgentToolLoop (gateway shape, not MCP server)", "lib gateway tests", S::Partial, L::GuestLivePending, O::HostLane),
    row("mcp", "maxrouter_close_conversation", "mcp.mjs, conversations.mjs", "depth::ConversationRegistry close (registry only, tab/session preserved) + MCP service", "lib session tests", S::Implemented, L::FixtureOnly, O::Code),
    row("mcp", "maxrouter_model_test L0-L5", "model-tests.mjs", "identity claim + depth::run_model_test_probe (live transport gate-refused on fail-closed sites)", "identity wave17 claim test", S::Implemented, L::GuestLivePending, O::Code),
    row("mcp", "maxrouter_accounts", "mcp.mjs, account-management.mjs", "accounts store + depth::dispatch_mcp_tool service layer (destructive needs CLI confirm)", "accounts/ops tests", S::Implemented, L::FixtureOnly, O::Code),
    row("mcp", "maxrouter_status", "mcp.mjs, checkpoint/stall", "ops::site_status + depth::dispatch_mcp_tool; checkpoint attribution in status output absent", "ops/depth wave18 tests", S::Partial, L::FixtureOnly, O::Code),
    row("mcp", "multiverse_* aliases", "mcp.mjs rename compat", "ops::resolve_mcp_tool alias resolution", "ops wave17 mcp test", S::Implemented, L::FixtureOnly, O::None),
    // --- Hosts -------------------------------------------------------------
    row("host", "Magpie V1 eight providers + 32 account slot exports", "opencode.mjs, index.mjs, provider.mjs", "none in crate (host projection is unified/host lane)", "none", S::HostLane, L::FixtureOnly, O::HostLane),
    row("host", "OpenCode 2.x ./server provider + tool_calls", "opencode2.mjs, plugin.ts", "WebsiteGateway OpenAI/Anthropic shapes as substrate", "lib gateway tests", S::HostLane, L::FixtureOnly, O::HostLane),
    row("host", "DeepSeek Harness native provider routes", "integrations/deepseek-harness", "none in crate", "none", S::HostLane, L::FixtureOnly, O::HostLane),
    row("host", "harness API (connections registry)", "harness.mjs", "depth::save/load_connections registry (secret fields refused) + companion/one_browser", "one_browser tests", S::Implemented, L::FixtureOnly, O::Code),
    row("host", "unified gateway OpenAI/Anthropic website models (capability increase)", "provider.mjs host faces", "better equivalent: WebsiteGateway both protocols, exactly-once sessions, buffered streaming honesty", "lib gateway tests", S::EquivalentBetter, L::GuestLivePending, O::Code),
    // --- Browser core --------------------------------------------------------
    row("browser", "one browser, one tab per site, session preserved", "one-browser.mjs, window-manager.mjs", "one_browser plan/reuse/registry + CDP wire", "one_browser/cdp_wire tests", S::Implemented, L::GuestLivePending, O::Code),
    row("browser", "window/tab budgets, idle eviction, switch queue", "one-browser.mjs, window-manager.mjs", "depth::plan_window LRU idle eviction plan (active/busy/login never evicted) + SwitchQueue", "one_browser tests", S::Implemented, L::FixtureOnly, O::Code),
    row("browser", "isolated profiles per site/account", "profiles.mjs, accounts.mjs", "accounts profile dirs + one_browser profile marker", "accounts/one_browser tests", S::Partial, L::FixtureOnly, O::Code),
    row("browser", "CDP transport (native, loopback only)", "runtime.mjs (Playwright)", "better equivalent: cdp_wire + WsClient native strict RFC6455/HTTP, no JS runtime, loopback-only dial", "cdp_wire/lib tests", S::EquivalentBetter, L::GuestLivePending, O::Code),
    row("browser", "composer fill/settle/send tiers exactly-once", "ui.mjs sendChat", "lib chat path gates + ComposerFillGuard", "lib wave11-16 tests", S::Implemented, L::GuestLivePending, O::Code),
    row("browser", "completion: stop-detach + stable text, busy/error", "ui.mjs, turn-deadline.mjs", "drivers::CompletionTracker + lib poll", "drivers/lib tests", S::Implemented, L::GuestLivePending, O::Code),
    row("browser", "turn-pair alternation proof (opt-in)", "ui.mjs turnMode", "depth::prove_turn_pair opt-in alternation/hash proof", "depth wave18 tests", S::Implemented, L::FixtureOnly, O::Code),
    row("browser", "picker discovery/select exact model", "ui.mjs discoverModels/selectModel", "model_display + drivers parse; live select partial", "model_display/drivers tests", S::Partial, L::GuestLivePending, O::Code),
    row("browser", "network refusal evidence (Duck 418 fail-fast)", "ui.mjs network observer, network-errors.mjs", "lib NetworkEvidence + classify; never resent", "lib wave12/16 tests", S::Implemented, L::GuestLivePending, O::Code),
    row("browser", "navigation failure codes / allowed navigation", "navigation.mjs", "depth::classify_navigation/navigation_failure_code + one_browser allowlist", "one_browser tests", S::Implemented, L::FixtureOnly, O::Code),
    row("browser", "CAPTCHA/login/quota gate detection, human pause", "ui.mjs, human-clearance.mjs, stall.mjs", "accounts gate/quota classifiers + one_browser classify_page", "accounts/one_browser tests", S::Partial, L::LoginManualPending, O::AliManual),
    row("browser", "preflight before dispatch + pacing", "preflight.mjs", "depth::preflight_dispatch gate+page-state+pacing+queue", "lib gate tests", S::Implemented, L::FixtureOnly, O::Code),
    row("browser", "turn deadline / queue timeout / captcha credit", "turn-deadline.mjs", "depth::turn_deadline_budget queue timeout + capped captcha credit", "lib wave16 tests", S::Implemented, L::FixtureOnly, O::Code),
    row("browser", "confirmation page (connect callback)", "confirmation.mjs", "depth::ConfirmationSession one-time token-bound page (no token/credential in HTML)", "companion tests", S::Implemented, L::FixtureOnly, O::Code),
    // --- Agent loop ------------------------------------------------------------
    row("agent", "text-marker tool calls, repair x2, bounds", "tool-calls.mjs", "drivers AgentToolLoop/classify/repair", "drivers agent tests", S::Implemented, L::GuestLivePending, O::Code),
    row("agent", "agent guards: prose claim, marker drift, schema audit", "agent-guards.mjs", "depth::audit_agent_reply prose/drift + audit_tool_schema", "drivers agent tests", S::Implemented, L::FixtureOnly, O::Code),
    row("agent", "tool-result chunking + spill descriptor", "tool-result-chunking.mjs", "depth::chunk_tool_result/ChunkAssembler ack+hash spill descriptor", "drivers bound test", S::Implemented, L::FixtureOnly, O::Code),
    row("agent", "conversation scope, headers agreement, tab reuse", "conversations.mjs", "depth::ConversationRegistry + conversation_scope_agrees headers agreement", "lib gateway tests", S::Implemented, L::FixtureOnly, O::Code),
    row("agent", "durable hash-only checkpoint + resume verify", "checkpoint.mjs", "depth::save/load_checkpoint atomic hash-only durable store, tamper/binding refusal", "drivers snapshot tests", S::Implemented, L::FixtureOnly, O::Code),
    row("agent", "compaction rollover (explicit only)", "compaction.mjs", "depth::plan_compaction/verify_compaction_rollover explicit-only", "lib bound tests", S::Implemented, L::FixtureOnly, O::Code),
    row("agent", "stall pause/resume, explicit provider switch", "stall.mjs", "depth::plan_stall_resume explicit switch only, no auto-retry", "drivers stop tests", S::Implemented, L::FixtureOnly, O::Code),
    // --- Accounts / identity / config -------------------------------------------
    row("accounts", "registry 5/site, labels, enable/active, JSON store", "accounts.mjs", "accounts::AccountStore", "accounts tests", S::Implemented, L::FixtureOnly, O::None),
    row("accounts", "stable account ids, leases, legacy migration", "accounts.mjs, account-routing.mjs", "depth::stable_account_id/migrate_legacy_accounts/LeaseManager", "depth wave18 tests", S::Implemented, L::FixtureOnly, O::Code),
    row("accounts", "account routing: blocked decision, switch plan, pacing", "account-routing.mjs", "depth::route_account active-only, pacing wait, explicit-switch candidates", "accounts state tests", S::Implemented, L::FixtureOnly, O::Code),
    row("accounts", "own-site cookie validation, Google cookies refused", "cookies.mjs", "accounts::validate_cookie_import", "accounts cookie tests", S::Implemented, L::FixtureOnly, O::None),
    row("identity", "scoped ui2 identity, router kind, legacy migration", "model-identity.mjs", "identity::create_model_identity/migrate_legacy_unique", "identity wave17 tests", S::Implemented, L::FixtureOnly, O::None),
    row("identity", "catalogue completeness assessment", "model-identity.mjs assessCatalogueCompleteness", "depth::assess_catalogue_completeness complete/incomplete/unknown verdict", "model_display tests", S::Implemented, L::FixtureOnly, O::Code),
    row("identity", "model-test claims L0-L5 + capability flags", "model-tests.mjs", "identity::ModelTestClaim", "identity wave17 claim test", S::Implemented, L::FixtureOnly, O::None),
    row("identity", "owner tool opt-in (untested, expiring)", "model-tests.mjs", "identity::normalize/active_tool_opt_in + config wiring", "identity/config wave17 tests", S::Implemented, L::FixtureOnly, O::None),
    row("config", "browser.json options allowlist + bounds", "options.mjs, config.mjs", "config::validate/parse/merge/effective_browser", "config wave17 tests", S::Implemented, L::FixtureOnly, O::None),
    row("config", "config trust: symlink/owner/world-writable refusal", "config.mjs, local-text.mjs", "depth::inspect_config_trust/read_trusted_config symlink/mode/owner refusal", "config wave17 dirs test", S::Implemented, L::FixtureOnly, O::Code),
    row("config", "rename compat: dirs, env, routes, headers, markers", "README rename section", "config dirs + mcp aliases + legacy tool marker; headers/routes host lane", "config/ops/drivers tests", S::Partial, L::FixtureOnly, O::HostLane),
    // --- Arena / DeepSeek depth ---------------------------------------------------
    row("arena", "section taxonomy + routing decision", "arena-routing.mjs, sites.mjs", "drivers ArenaSection/route_arena_request", "drivers arena tests", S::Implemented, L::FixtureOnly, O::None),
    row("arena", "evidence capture classification (menus/terms/side-by-side)", "arena-evidence.mjs", "depth::inspect_arena inventory classification menus/terms/side-by-side/login/captcha", "maps candidate tests", S::Implemented, L::LoginManualPending, O::Code),
    row("arena", "lifecycle evaluate/resume", "arena-lifecycle.mjs", "depth::evaluate_arena_lifecycle/verify_arena_resume token-bound", "depth wave18 tests", S::Implemented, L::FixtureOnly, O::Code),
    row("arena", "section switcher/store/wiring", "arena-switcher.mjs, arena-switch-*.mjs", "routing switch decision partial; DOM switch absent (browser-use read-only on arena)", "drivers arena tests", S::Partial, L::LoginManualPending, O::Code),
    row("arena", "production driver locator validation gate", "arena-driver.mjs, arena-production.mjs", "candidate gate refuses all dispatch (stricter)", "maps/drivers tests", S::Partial, L::LoginManualPending, O::AliManual),
    row("deepseek", "toggle classify, catalogue, surface, turn verdict", "deepseek-driver.mjs", "drivers deepseek section", "drivers deepseek tests", S::Implemented, L::FixtureOnly, O::None),
    row("deepseek", "live select/send/fresh-chat in signed-in tab", "deepseek-driver.mjs", "none; dispatch gated pending sign-in", "none", S::ManualAli, L::LoginManualPending, O::AliManual),
    // --- Diagnostics ----------------------------------------------------------------
    row("diagnostics", "bug monitor sanitize/summary, allowlist only", "bug-monitor.mjs, diagnostics.mjs", "ops sanitize/summarize + WebsiteMonitorEvent sink", "ops/lib monitor tests", S::Implemented, L::FixtureOnly, O::Code),
    row("diagnostics", "structural fingerprint + locator proposal validation", "hardening.mjs", "maps drift/health partial; fingerprint absent", "maps drift tests", S::Implemented, L::FixtureOnly, O::Code),
    row("diagnostics", "selector map drift/health tracking", "sites.mjs mappingReport", "maps diff/health/tracker", "maps tests", S::Implemented, L::FixtureOnly, O::None),
    row("diagnostics", "accessibility snapshot (capability increase, read-only)", "n/a (research pattern)", "better equivalent/extra: snapshot module, bounded + sensitive values redacted, no act-by-ref", "snapshot tests", S::EquivalentBetter, L::FixtureOnly, O::None),
    row("diagnostics", "companion endpoint + auth (capability increase)", "n/a (one-browser companion)", "better equivalent/extra: companion_auth/server, loopback + paired token, already-open Chrome without second browser", "companion tests", S::EquivalentBetter, L::FixtureOnly, O::None),
    // --- Rejected by design ------------------------------------------------------------
    row("policy", "API-key / official-API adapter", "README browser-only", "none, refused by config allowlist", "config wave17 test", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("policy", "direct-HTTP protocol replay / token harvesting", "README, ARENA-RUNBOOK", "none; UI/CDP only", "n/a", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("policy", "CAPTCHA solving / login automation / fake accounts", "README CAPTCHA behaviour", "detect + human pause only", "accounts/one_browser tests", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("policy", "Google cookie transplant", "cookies.mjs", "accounts validation refuses Google cookies", "accounts cookie tests", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("policy", "automatic retry/failover/model substitution", "README deliberate limits", "exactly-once refusal paths", "lib/drivers tests", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("policy", "second/fresh browser per site DROPPED-BY-DESIGN", "early MaxRouter launch paths", "dropped: a second browser broke every signed-in site (security verification); stronger equivalent = one already-open browser, one persistent tab per site, companion endpoint", "one_browser/companion tests", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
    row("policy", "guessed selectors for unmapped sites DROPPED-BY-DESIGN", "candidate maps", "dropped: guessing selectors risks typing into wrong controls; stronger equivalent = candidate evidence records + fail-closed dispatch + read-only snapshot until a reviewed map is live-proven", "maps candidate tests", S::RejectedByDesign, L::NotApplicable, O::ByDesign),
];

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Coverage {
    pub rows: usize,
    pub implemented: usize,
    pub equivalent_better: usize,
    pub partial: usize,
    pub missing_code: usize,
    pub manual_ali: usize,
    pub host_lane: usize,
    pub rejected: usize,
    /// (implemented + equivalent_better + 0.5*partial) /
    /// code-owned rows, percent. Exact OR better compatible
    /// equivalent counts complete (Ali, wave 17).
    pub code_parity_percent: f64,
    /// Rows whose live tier still needs a guest turn in the one
    /// browser (code-owned proof, no sign-in needed).
    pub guest_live_pending: usize,
    /// Rows blocked on Ali's manual sign-in / owner decision.
    pub login_manual_pending: usize,
}

pub fn coverage() -> Coverage {
    let count = |status: S| TRACEABILITY.iter().filter(|r| r.status == status).count();
    let implemented = count(S::Implemented);
    let equivalent_better = count(S::EquivalentBetter);
    let partial = count(S::Partial);
    let missing_code = count(S::MissingCode);
    let code_owned = implemented + equivalent_better + partial + missing_code;
    Coverage {
        rows: TRACEABILITY.len(),
        implemented,
        equivalent_better,
        partial,
        missing_code,
        manual_ali: count(S::ManualAli),
        host_lane: count(S::HostLane),
        rejected: count(S::RejectedByDesign),
        code_parity_percent: if code_owned == 0 {
            0.0
        } else {
            (implemented as f64 + equivalent_better as f64 + 0.5 * partial as f64) / code_owned as f64 * 100.0
        },
        guest_live_pending: TRACEABILITY
            .iter()
            .filter(|r| r.live_tier == L::GuestLivePending)
            .count(),
        login_manual_pending: TRACEABILITY
            .iter()
            .filter(|r| r.live_tier == L::LoginManualPending)
            .count(),
    }
}

#[cfg(test)]
mod wave17_tests {
    use super::*;
    use crate::identity::KNOWN_SITE_IDS;
    use crate::ops::MCP_TOOLS;

    #[test]
    fn wave17_every_site_command_and_tool_has_a_row() {
        for site in KNOWN_SITE_IDS {
            assert!(
                TRACEABILITY
                    .iter()
                    .any(|r| r.area == "site" && r.item.starts_with(site)),
                "missing site row {site}"
            );
        }
        for command in [
            "doctor", "bugs", "connect", "accounts", "inspect", "forget",
        ] {
            assert!(
                TRACEABILITY
                    .iter()
                    .any(|r| r.area == "cli" && r.item.starts_with(command)),
                "missing cli row {command}"
            );
        }
        for tool in MCP_TOOLS {
            assert!(
                TRACEABILITY.iter().any(|r| r.item.starts_with(tool.name)),
                "missing mcp row {}",
                tool.name
            );
        }
    }

    #[test]
    fn wave17_no_row_claims_live_and_gaps_have_owners() {
        for r in TRACEABILITY {
            assert!(
                !r.rust_impl.contains("live_verified=true")
                    && !r.test.contains("live proven"),
                "live claim leaked into row {}",
                r.item
            );
            match r.status {
                S::MissingCode => assert_eq!(r.owner, O::Code, "{}", r.item),
                S::ManualAli => assert_eq!(r.owner, O::AliManual, "{}", r.item),
                S::HostLane => assert_eq!(r.owner, O::HostLane, "{}", r.item),
                S::RejectedByDesign => assert_eq!(r.owner, O::ByDesign, "{}", r.item),
                S::Implemented | S::EquivalentBetter | S::Partial => {}
            }
            if r.live_tier == L::FailClosed {
                assert!(
                    matches!(r.status, S::Implemented | S::EquivalentBetter | S::Partial),
                    "fail-closed row must be a working refusal: {}",
                    r.item
                );
            }
        }
        // Wave 20 (Ali): dropped-by-design rows name a stronger
        // equivalent or refusal, are owned ByDesign, and never
        // count as deletion blockers / parity denominator rows.
        let c = coverage();
        assert!(c.rejected >= 8);
        for r in TRACEABILITY.iter().filter(|r| r.status == S::RejectedByDesign) {
            assert_eq!(r.owner, O::ByDesign, "{}", r.item);
            assert_eq!(r.live_tier, L::NotApplicable, "{}", r.item);
        }
        assert!(TRACEABILITY.iter().any(|r| r.item.contains("connect --cookies") && r.status == S::RejectedByDesign));
        // Every site descriptor still reports live_verified=false.
        assert!(crate::drivers::descriptors().iter().all(|d| !d.live_verified));
    }

    #[test]
    fn wave17_coverage_math_is_consistent() {
        let c = coverage();
        assert_eq!(
            c.rows,
            c.implemented + c.equivalent_better + c.partial + c.missing_code + c.manual_ali + c.host_lane + c.rejected
        );
        assert!(c.code_parity_percent > 0.0 && c.code_parity_percent < 100.0);
        println!("wave17 coverage: {c:?}");
    }
}
