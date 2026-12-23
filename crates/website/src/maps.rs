//! Reviewed selector maps transferred verbatim from MaxRouter
//! (`src/browser/sites.mjs`, the source of truth) for the two mapped
//! **guest** sites. No selector here is guessed or invented:
//!
//! - `duckai` — composer/send/newChat/busy/assistant/error/model picker
//!   exactly as in MaxRouter's production map. Its send label drifts
//!   between "Send" (2026-12-16) and "Ask" (2026-12-19); MaxRouter
//!   keeps `button[aria-label="Send"]` in the map and resolves the
//!   drift through candidate tiers in `ui.mjs`
//!   (`resolveSendControl`). The same tiers are implemented natively
//!   in [`crate::website_chat`]; the map selector itself is unchanged.
//! - `gemma` — same, verbatim. No done/error selector exists in
//!   MaxRouter: completion is Stop detaching plus stable text.
//! - `deepseek` — mapped in MaxRouter only through a structural,
//!   login-gated driver with an empty CSS map. There is deliberately
//!   **no** builtin map here: guest chat fails closed and sign-in is
//!   manual, never automated.
//! - `g4f`, `askai`, `t3-chat`, `infinall`, `arena`, `deepseek` —
//!   partial, gate-only, candidate-structural, or structural
//!   login-gated in MaxRouter; fail closed. Their reviewed
//!   candidate/structural evidence IS transferred below as
//!   [`CandidateMap`] records, a type that is deliberately not a
//!   [`SelectorMap`] and has no conversion into one, so recording
//!   the evidence cannot enable dispatch MaxRouter keeps disabled.
//!   [`builtin_selector_map`] still returns `None` for all six and
//!   [`candidate_dispatch_gate`] refuses for all six.

use crate::SelectorMap;

/// Builtin reviewed map for a mapped guest site, if one exists.
/// `None` means fail closed (`BROWSER_MAPPING_REQUIRED`, or
/// login-gated for deepseek) — never guess selectors.
pub fn builtin_selector_map(site_id: &str) -> Option<SelectorMap> {
    match site_id {
        // MaxRouter sites.mjs, duckai selectors (verbatim).
        "duckai" => Some(SelectorMap {
            composer: "textarea[name=\"user-prompt\"]".into(),
            send: "button[aria-label=\"Send\"]".into(),
            new_chat: Some("button:has-text(\"New Chat\")".into()),
            busy: Some("button[aria-label=\"Stop generating\"]".into()),
            assistant: "h3[data-response-heading=\"active\"] ~ div div.space-y-4.whitespace-normal"
                .into(),
            error: Some("p[role=\"alert\"]".into()),
            model_trigger: Some("button[data-testid=\"model-picker-button\"]".into()),
            model_options: Some("button[role=\"menuitemradio\"]".into()),
        }),
        // MaxRouter sites.mjs, gemma selectors (verbatim).
        "gemma" => Some(SelectorMap {
            composer: "textarea".into(),
            send: "button[aria-label=\"Send message\"]".into(),
            new_chat: Some("button[aria-label=\"Start a new chat from the sidebar\"]".into()),
            busy: Some("button[aria-label^=\"Stop\"]".into()),
            // Reasoning uses chat-markdown too; never combine it with
            // final answers (MaxRouter map comment).
            assistant: ".chat-markdown.bg-transparent.text-foreground".into(),
            error: None,
            model_trigger: Some("button[aria-haspopup=\"menu\"]".into()),
            model_options: Some("[role=\"menuitem\"]".into()),
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_mapped_guest_sites_have_builtin_maps() {
        assert!(builtin_selector_map("duckai").is_some());
        assert!(builtin_selector_map("gemma").is_some());
        // DeepSeek is login-gated/structural in MaxRouter: no CSS map.
        for id in ["deepseek", "g4f", "askai", "t3-chat", "infinall", "arena", "nope"] {
            assert!(builtin_selector_map(id).is_none(), "{id}");
        }
    }

    #[test]
    fn duckai_map_matches_maxrouter_verbatim() {
        let m = builtin_selector_map("duckai").unwrap();
        assert_eq!(m.composer, "textarea[name=\"user-prompt\"]");
        assert_eq!(m.send, "button[aria-label=\"Send\"]");
        assert_eq!(m.new_chat.as_deref(), Some("button:has-text(\"New Chat\")"));
        assert_eq!(m.busy.as_deref(), Some("button[aria-label=\"Stop generating\"]"));
        assert_eq!(
            m.assistant,
            "h3[data-response-heading=\"active\"] ~ div div.space-y-4.whitespace-normal"
        );
        assert_eq!(m.error.as_deref(), Some("p[role=\"alert\"]"));
        assert_eq!(m.model_trigger.as_deref(), Some("button[data-testid=\"model-picker-button\"]"));
        assert_eq!(m.model_options.as_deref(), Some("button[role=\"menuitemradio\"]"));
    }

    #[test]
    fn gemma_map_matches_maxrouter_verbatim() {
        let m = builtin_selector_map("gemma").unwrap();
        assert_eq!(m.composer, "textarea");
        assert_eq!(m.send, "button[aria-label=\"Send message\"]");
        assert_eq!(
            m.new_chat.as_deref(),
            Some("button[aria-label=\"Start a new chat from the sidebar\"]")
        );
        assert_eq!(m.busy.as_deref(), Some("button[aria-label^=\"Stop\"]"));
        assert_eq!(m.assistant, ".chat-markdown.bg-transparent.text-foreground");
        assert!(m.error.is_none(), "MaxRouter gemma map has no error selector");
        assert_eq!(m.model_trigger.as_deref(), Some("button[aria-haspopup=\"menu\"]"));
        assert_eq!(m.model_options.as_deref(), Some("[role=\"menuitem\"]"));
    }
}

// ---------------------------------------------------------------------
// Candidate / structural evidence for the six non-guest sites
// (wave 3, lane 2). Transferred from MaxRouter `sites.mjs`
// CANDIDATE_MAPS / SITE_ENTRY_GATES, `arena-driver.mjs`
// ARENA_CANDIDATE_MAP, and `deepseek-driver.mjs` structural scan.
//
// These records are EVIDENCE, not production maps. The type is
// deliberately not [`SelectorMap`] and there is no conversion
// from it: recording a candidate selector here cannot enable
// dispatch, exactly as MaxRouter keeps candidate selectors out of
// its production `selectors` bag. Every candidate is
// `chat_mapped: false`, `dispatch_fail_closed: true`,
// `live_verified: false`; [`candidate_dispatch_gate`] refuses
// for all six sites, signed-in or not, until a reviewed
// production map change plus live proof on Ali's own machine
// lands in a later wave. No selector below is guessed: each is
// copied from the MaxRouter source named above, and slots
// MaxRouter leaves null stay `None` here.
// ---------------------------------------------------------------------

/// How far MaxRouter's evidence for a site actually goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CandidateStatus {
    /// G4F: candidate turn-pair shape, fixture-proven only.
    CandidateFixtureOnly,
    /// T3 Chat: partial candidate; assistant/completion/picker
    /// option semantics unproven.
    CandidatePartial,
    /// AskAI.free / Infinall: entry gate only, no candidate map.
    GateOnlyNoCandidateMap,
    /// Arena: role/accessible-name structural candidate for
    /// Chat+Text / Chat+Code, live plugin proof pending owner
    /// sign-in; chatMapped stays false in MaxRouter.
    CandidateStructural,
    /// DeepSeek: reviewed structural driver, login-gated, empty
    /// CSS map by design; plugin live proof pending owner sign-in.
    StructuralLoginGated,
}

/// One candidate selector slot. `selector: None` is MaxRouter's
/// explicit null: the slot is unproven and must stay unfilled
/// until reviewed evidence exists — never guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct CandidateSelector {
    pub slot: &'static str,
    pub selector: Option<&'static str>,
    pub note: &'static str,
}

/// One structural locator descriptor (role + accessible name /
/// text anchor + scope). Arena and DeepSeek evidence is
/// structural: there is deliberately no CSS selector, class or id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct CandidateLocator {
    pub slot: &'static str,
    /// Locator kind: "role", "text", or "structural".
    pub kind: &'static str,
    pub role: &'static str,
    /// Exact accessible names / name prefixes / text anchors.
    pub names: &'static [&'static str],
    pub scope: &'static str,
    /// "usable-unique", "unique", or "counted" (MaxRouter vocab).
    pub uniqueness: &'static str,
    pub evidence: &'static str,
}

/// A human-only entry gate (MaxRouter SITE_ENTRY_GATES). The
/// driver never clears these: no signup, trial, Terms acceptance,
/// consent click, or verification/CAPTCHA bypass, ever.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct EntryGate {
    pub id: &'static str,
    pub kind: &'static str,
    pub forbidden_actions: &'static [&'static str],
    pub resume: &'static str,
}

/// Candidate evidence record for one non-guest site. Not a
/// production map; see module note above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct CandidateMap {
    pub site: &'static str,
    pub status: CandidateStatus,
    /// Always false in this wave, mirroring MaxRouter.
    pub chat_mapped: bool,
    /// Always true in this wave: dispatch refuses.
    pub dispatch_fail_closed: bool,
    /// Always false: no sign-in site is live-proven here.
    pub live_verified: bool,
    pub evidence: &'static str,
    pub selectors: &'static [CandidateSelector],
    pub locators: &'static [CandidateLocator],
    pub gates: &'static [EntryGate],
    /// Evidence keys that must all exist before a reviewed
    /// production map change may even be proposed.
    pub required_evidence: &'static [&'static str],
    pub driver_rules: &'static [&'static str],
}

const fn sel(slot: &'static str, selector: Option<&'static str>, note: &'static str) -> CandidateSelector {
    CandidateSelector { slot, selector, note }
}

const fn loc(
    slot: &'static str,
    kind: &'static str,
    role: &'static str,
    names: &'static [&'static str],
    scope: &'static str,
    uniqueness: &'static str,
    evidence: &'static str,
) -> CandidateLocator {
    CandidateLocator { slot, kind, role, names, scope, uniqueness, evidence }
}

static CANDIDATE_MAPS: [CandidateMap; 6] = [
    CandidateMap {
        site: "deepseek",
        status: CandidateStatus::StructuralLoginGated,
        chat_mapped: false,
        dispatch_fail_closed: true,
        live_verified: false,
        evidence: "Signed-in cloud evidence 2026-12-21 (website reply + follow-up proven \
                   there; plugin-profile live proof pending owner sign-in): no model \
                   selector, only DeepThink/Search styling-only toggles, Message DeepSeek \
                   composer, unnamed attachment/send, Read aloud + Usage cost done row. \
                   Root redirects to /sign_in signed-out; zero modes on the login wall.",
        // Empty CSS map by design in MaxRouter: generic CSS
        // dispatch can never fire for DeepSeek.
        selectors: &[],
        locators: &[
            loc("composer", "structural", "textbox", &["Message DeepSeek"], "page", "unique",
                "exactly one visible textarea with placeholder Message DeepSeek, editable"),
            loc("deepThinkToggle", "structural", "button", &["DeepThink"], "composer neighbourhood, left of centre", "unique",
                "clickable, exact text, no clickable same-label child; state from computed styling only"),
            loc("searchToggle", "structural", "button", &["Search"], "composer neighbourhood, left of centre", "unique",
                "clickable, exact text, no clickable same-label child; state from computed styling only"),
            loc("unnamedButtons", "structural", "button", &[], "composer neighbourhood, right of centre", "counted",
                "exactly two unnamed 20-72px buttons: attachment + send; any other count fails closed"),
            loc("newChat", "structural", "button", &["New chat"], "sidebar", "usable-unique",
                "exact text or New chat aria-label prefix; sidebar candidate preferred when unique"),
            loc("answerActions", "structural", "button", &["Read aloud", "Usage cost"], "assistant turn", "counted",
                "done requires exactly one new Read aloud + Usage cost pair with stable text, idle busy, empty composer"),
            loc("loginWall", "structural", "form", &["Log in", "Log in with Google", "Login with Apple"], "page", "counted",
                "/sign_in + visible password field + Log in + Google/Apple label + zero composers: manual sign-in stop, zero modes, zero dispatch"),
        ],
        gates: &[EntryGate {
            id: "manual-sign-in",
            kind: "login",
            forbidden_actions: &[
                "fill credentials",
                "click Google/Apple sign-in",
                "solve a challenge",
                "fetch or enter a verification code",
            ],
            resume: "Ali signs in manually in his one browser tab, then listing/dispatch is re-observed",
        }],
        required_evidence: &[
            "owner manual sign-in in the isolated profile",
            "live mode listing in the host gateway",
            "live plugin reply + follow-up proof per toggle mode",
        ],
        driver_rules: &[
            "toggle combinations are the only model entries; never an invented backend model name",
            "toggle state is styling-only: blue is on, neutral is off, red/green/mixed/missing is ambiguous and fails closed with zero dispatch",
            "toggles switch only between messages, one at a time, with before/after styling verification",
            "quota/capacity/verification stops are terminal: never retried, rotated, or evaded",
        ],
    },
    CandidateMap {
        site: "g4f",
        status: CandidateStatus::CandidateFixtureOnly,
        chat_mapped: false,
        dispatch_fail_closed: true,
        live_verified: false,
        evidence: "Cloud 2026-12-20: guest composer, Provider Auto, Model combobox 122 entries \
                   with duplicates and a favorites group, AI dialog blocking; 2026-12-19 \
                   turn structure under section.chat-body. Earlier: zero enabled model \
                   values and one dispatch yielding two assistant messages via provider \
                   fallback. Candidate selectors are NOT production selectors.",
        selectors: &[
            sel("composer", Some("#userInput"), "reviewed partial-map selector, candidate only"),
            sel("send", Some("#sendButton"), "reviewed partial-map selector, candidate only"),
            sel("newChat", Some("button[aria-label=\"Start a new conversation\"]"), "reviewed aria-label, candidate only"),
            sel("busy", Some(".stop_generating:not(.stop_generating-hidden)"), "stop_generating visible only while generating"),
            sel("turnMode", Some("turn-pair"), "fixture-proven mechanism, not enabled for production"),
            sel("turn", Some("section.chat-body > div.message"), "2026-12-19 sibling turn structure, candidate only"),
            sel("turnAnswer", Some(".message:has(> .assistant) .content_inner"), "candidate content_inner discriminated by .assistant child; recording it in a production map would wrongly enable dispatch"),
            sel("modelSelect", Some("#model"), "native select; catalogue must have enabled values before any listing"),
            sel("providerSelect", Some("#provider"), "provider scope, never a model"),
        ],
        locators: &[
            loc("composer", "role", "textbox", &["Message"], "guest chat surface", "usable-unique", "guest composer visible (cloud)"),
            loc("send", "role", "button", &["Send"], "composer neighbourhood", "usable-unique", "reviewed #sendButton"),
            loc("newChat", "role", "button", &["Start a new conversation"], "chat header", "usable-unique", "reviewed aria-label"),
            loc("modelSelect", "role", "combobox", &["Model"], "model panel", "unique", "122 entries incl. duplicates/favorites (cloud snapshot, never hardcoded)"),
            loc("providerSelect", "role", "combobox", &["Provider"], "provider panel", "unique", "Provider set to Auto (cloud); provider options are never models"),
            loc("turn", "role", "group", &["Conversation turns"], "section.chat-body", "counted", "2026-12-19 sibling turn structure"),
            loc("turnAnswer", "role", "group", &["Assistant answer"], "assistant turn only", "counted", "candidate content_inner discriminated by .assistant child"),
            loc("busy", "role", "status", &["Stop generating"], "chat surface", "counted", "stop_generating visible only while generating"),
        ],
        gates: &[EntryGate {
            id: "ai-dialog",
            kind: "dialog",
            forbidden_actions: &["click consent/dialog choices", "force-click through the dialog", "remove the dialog"],
            resume: "human handles the dialog normally in the visible isolated browser, then mapping is re-observed",
        }],
        required_evidence: &[
            "composerSendNewChatStructure",
            "providerScopeReRead",
            "modelCatalogueDuplicatesResolved",
            "exactlyOneAssistantTurn",
            "multiTurnAlternation",
            "busyLifecycle",
            "errorBehaviourObserved",
            "dialogGateObserved",
        ],
        driver_rules: &[
            "Provider Auto is a provider scope value, never a model; re-read the selected provider immediately before any future dispatch and never change it",
            "exact duplicate model rows dedupe only when value and full label match; conflicting duplicates fail ambiguous and no catalogue is advertised",
            "favorites-group rows are the same identity space as the full list, never a second catalogue",
            "two assistant messages from provider fallback refuse ambiguous; provider error text is never an answer and nothing is resent",
            "the AI dialog is a human gate: stop/report, never click consent/dialog choices",
        ],
    },
    CandidateMap {
        site: "askai",
        status: CandidateStatus::GateOnlyNoCandidateMap,
        chat_mapped: false,
        dispatch_fail_closed: true,
        live_verified: false,
        evidence: "Cloud 2026-12-20: Google signup offered, 67 model cards, no composer; \
                   landing hero form is not a composer and cards are not a catalogue. \
                   Stale IDs from an older map were absent live and removed; do not re-add.",
        selectors: &[],
        locators: &[],
        gates: &[EntryGate {
            id: "signup-trial",
            kind: "signup-trial",
            forbidden_actions: &["create an account", "activate the 3-day trial", "accept terms or payment", "click Google signup"],
            resume: "explicit owner decision first; any signup/sign-in is manual by the owner, never a mapping shortcut",
        }],
        required_evidence: &[
            "authenticatedSurfaceObserved",
            "composerSendNewChatStructure",
            "pickerOptionSemantics",
            "modelSelectionProof",
            "completedReplyStructure",
            "multiTurnCounting",
            "busyLifecycle",
            "errorBehaviourObserved",
        ],
        driver_rules: &[
            "no signup, trial activation, terms/payment acceptance or Google-signup click without the explicit owner decision, and then only manually by the owner",
            "model cards and landing links are never a selectable catalogue; no selector is guessed from the landing page",
        ],
    },
    CandidateMap {
        site: "t3-chat",
        status: CandidateStatus::CandidatePartial,
        chat_mapped: false,
        dispatch_fail_closed: true,
        live_verified: false,
        evidence: "Cloud 2026-12-20: signed-in composer and grouped model picker \
                   (Favorites/OpenAI/Anthropic/Google/xAI/DeepSeek/Moonshot/Meta, Show \
                   more), current label GPT-6 Luna; one cloud send ended \
                   HcaptchaRenderTimeoutError + Failed toast, no reply. Assistant/done \
                   and picker option semantics unproven.",
        selectors: &[
            sel("composer", Some("textarea#chat-input"), "reviewed partial-map selector, candidate only"),
            sel("send", Some("button[type=\"submit\"][aria-label=\"Send message\"]"), "reviewed submit aria-label, candidate only"),
            sel("newChat", Some("a:has-text(\"New Chat\")"), "exact text link; New Thread form is ambiguous and unused"),
            sel("busy", Some("button:has-text(\"Cancel message\")"), "busy-only evidence, not a completion proof"),
            sel("error", Some("div[role=\"alert\"]"), "one hCaptcha stack-trace sighting; role-based only"),
            sel("assistant", None, "unproven: no completed reply ever rendered in a probe"),
            sel("done", None, "unproven: completion structure missing"),
            sel("modelTrigger", None, "observed aria-label prefix only; a lone trigger must never be wired"),
            sel("modelOptions", None, "grouped picker observed; element role/disabled/checked unproven"),
            sel("modelIdAttribute", None, "unproven until option semantics exist"),
        ],
        locators: &[
            loc("composer", "role", "textbox", &["Message input"], "chat composer form", "usable-unique", "reviewed textarea#chat-input aria-label"),
            loc("send", "role", "button", &["Send message"], "composer form", "usable-unique", "reviewed submit aria-label"),
            loc("newChat", "role", "link", &["New Chat"], "chat navigation", "usable-unique", "exact text link; New Thread form is ambiguous and unused"),
            loc("modelTrigger", "role", "button", &["Select model"], "composer toolbar", "usable-unique", "observed aria-label prefix incl. current model; option semantics unproven"),
            loc("modelOptions", "role", "option", &["Model options"], "grouped picker only", "counted", "groups + Show more observed (cloud); element role/disabled/checked unproven"),
            loc("busy", "role", "button", &["Cancel message"], "composer form", "counted", "Cancel/Response in progress shape; busy-only evidence"),
            loc("error", "role", "alert", &["Chat error"], "thread surface", "counted", "role=alert hCaptcha stack-trace sighting"),
        ],
        gates: &[
            EntryGate {
                id: "invisible-hcaptcha",
                kind: "challenge",
                forbidden_actions: &["solve or bypass hCaptcha", "rotate session/profile/account", "resend or retry a dispatched turn"],
                resume: "human lets the invisible token flow run in the visible isolated browser; only an explicit new deliberate owner send may follow reconciliation",
            },
            EntryGate {
                id: "rate-limit",
                kind: "rate-limit",
                forbidden_actions: &["rotate session/profile/account", "re-paste cookies to evade the limit", "retry automatically"],
                resume: "wait for normal access to return, then explicit reconnect only",
            },
        ],
        required_evidence: &[
            "composerSendNewChatStructure",
            "groupedPickerComplete",
            "pickerOptionSemantics",
            "modelSelectionProof",
            "completedReplyStructure",
            "multiTurnCounting",
            "busyLifecycle",
            "errorBehaviourObserved",
            "challengeOutcomeObserved",
        ],
        driver_rules: &[
            "grouped picker must be proven complete (Show more expanded or proven absent) before any catalogue is advertised; a partial group list fails incomplete",
            "duplicate selectable identities across groups (incl. Favorites) fail ambiguous; favorites are not a separate catalogue",
            "invisible hCaptcha has no checkbox: stop/report as a challenge, never solve/bypass, never resend the dispatched turn",
            "a Failed toast plus hCaptcha alert with no reply is terminal site-refused/challenge, never a completed answer",
            "current-model label text alone is not selection proof; trigger label must change after a scoped selection",
        ],
    },
    CandidateMap {
        site: "infinall",
        status: CandidateStatus::GateOnlyNoCandidateMap,
        chat_mapped: false,
        dispatch_fail_closed: true,
        live_verified: false,
        evidence: "Cloud 2026-12-20: Continue with Google presented plus Terms/Cloudflare \
                   verifying, no composer/models; isolated-profile button still \
                   not-observed. Email gate + Google GSI iframe observed 2026-12-19 with \
                   no visibly rendered Google button.",
        selectors: &[],
        locators: &[],
        gates: &[
            EntryGate {
                id: "terms",
                kind: "terms",
                forbidden_actions: &["accept Terms", "create an account", "click sign-in controls for the owner"],
                resume: "explicit owner decision first; any Terms acceptance is manual by the owner",
            },
            EntryGate {
                id: "cloudflare-verifying",
                kind: "challenge",
                forbidden_actions: &["bypass Cloudflare verification", "rotate session/profile/account", "automate the verification"],
                resume: "human completes verification normally in the visible isolated browser after the owner decision",
            },
        ],
        required_evidence: &[
            "authenticatedSurfaceObserved",
            "composerSendNewChatStructure",
            "pickerOptionSemantics",
            "modelSelectionProof",
            "completedReplyStructure",
            "multiTurnCounting",
            "busyLifecycle",
            "errorBehaviourObserved",
        ],
        driver_rules: &[
            "no Terms acceptance or Cloudflare-verification bypass without the explicit owner decision, and then only manually by the owner",
            "cloud visibility never moves manualGoogleStatus and never pins a selector; signed-in surface must be captured in the isolated owner profile",
            "cookie entry alone never completes a map or enables chat",
        ],
    },
    CandidateMap {
        site: "arena",
        status: CandidateStatus::CandidateStructural,
        chat_mapped: false,
        dispatch_fail_closed: true,
        live_verified: false,
        evidence: "Signed-in cloud structural evidence 2026-12-20/21 (arena-driver.mjs): \
                   candidate role/accessible-name locators for Chat+Text and Chat+Code \
                   only; live plugin proof pending owner sign-in, chatMapped stays false. \
                   Search/Auto/Image/Video are explicit-only/non-candidate sections; \
                   Side-by-Side attribution unproven. No CSS selector, class or id exists \
                   in the candidate map.",
        selectors: &[],
        locators: &[
            loc("modeTrigger", "role", "combobox", &["Mode", "Chat", "Agent"], "page", "unique",
                "accessible name Mode with value Chat/Agent; a bare Chat button elsewhere is ambiguous and never used"),
            loc("modeOptions", "role", "option", &["Chat", "Agent"], "mode-listbox", "counted",
                "listbox options carry title+description; exact title prefix, unique"),
            loc("modalityTrigger", "role", "button", &["Modality: "], "page", "unique",
                "name prefix Modality:, haspopup dialog; current modality read from trigger name suffix"),
            loc("modalityOptions", "role", "button", &["Video", "Image", "Web Search", "Code", "Text", "Auto"], "modality-dialog", "counted",
                "plain buttons with full title+description; exact title prefix, unique"),
            loc("modelTrigger", "role", "button", &["Model"], "page", "unique",
                "haspopup dialog; routed model read from message attribution, never from this trigger"),
            loc("pickerDialog", "role", "dialog", &["Mention a model"], "page", "unique",
                "@ mention opens the same dialog; Battle Mode is separate and is not Side-by-Side"),
            loc("pickerSearch", "role", "combobox", &["Search models"], "picker-dialog", "unique",
                "searching exact Max Router returns No models found; select from unfiltered list or search Max and match exact option; prefilled search fails closed"),
            loc("pickerFilters", "role", "button", &["Text", "Code", "Image", "Search"], "picker-dialog", "counted",
                "pressed filter scopes the catalogue"),
            loc("pickerOptions", "role", "option", &[], "picker-listbox", "counted",
                "Suggestions listbox of role=option rows with selected state; vendor prefixes inconsistent"),
            loc("composer", "role", "textbox", &["Ask anything", "Ask followup"], "page", "unique",
                "name prefixes; unique editable textbox outside the picker; @ mention state blocks candidate dispatch"),
            loc("send", "role", "button", &["Send message"], "page (draft-non-empty phase)", "unique",
                "only present while the draft is non-empty; never required in an empty composer"),
            loc("busyText", "text", "text", &["Generating..."], "page (generating phase)", "counted",
                "busy shape with visible enabled Stop"),
            loc("stop", "role", "button", &["Stop"], "page (generating phase)", "unique",
                "completion is exactly one assistant increment with Like/Dislike/Copy and an Ask followup composer; surplus/vanished counts fail closed"),
            loc("newChat", "role", "button/link", &["New Chat", "New chat"], "page", "usable-unique",
                "capital-C button in wide sidebar, lowercase-c link in narrow layouts; exactly one visible"),
            loc("answerActions", "role", "button", &["Like", "Dislike", "Copy"], "assistant-message", "counted",
                "per-assistant trio; Copy also exists per user message, so assistant scope holds exactly one trio"),
            loc("termsDialog", "role", "dialog", &["Terms"], "page (first-send phase)", "counted",
                "human choice only; never auto-accepted, clicked through, or resent around; draft retained"),
            loc("error", "role", "alert", &[], "page", "counted", "site error surface"),
        ],
        gates: &[
            EntryGate {
                id: "manual-sign-in",
                kind: "login",
                forbidden_actions: &["automate Google sign-in", "bypass Cloudflare verification", "create a fake account"],
                resume: "Ali signs in manually in his one browser tab (solving any Cloudflare check himself), then candidate locators are validated live",
            },
            EntryGate {
                id: "terms-dialog",
                kind: "terms",
                forbidden_actions: &["auto-accept Terms", "click through the Terms dialog", "resend around the Terms dialog"],
                resume: "human Terms choice in the visible browser; draft retained, nothing resent",
            },
        ],
        required_evidence: &[
            "owner sign-in in the isolated browser on the owner machine",
            "every candidate locator validates uniquely on the current signed-in page",
            "live plugin proof per exact identity (listed, selectable, answers, continues) with no retry or resend",
        ],
        driver_rules: &[
            "only Chat+Text and Chat+Code are candidate sections; Search, Side-by-Side, Auto, Agent and Image/Video never dispatch as agent routes",
            "any ambiguity, drift, Terms dialog, challenge, quota gate or missing control fails closed with zero dispatch",
            "disabled/locked/upgrade picker rows are never selectable; duplicate labels fail ambiguous",
            "side-by-side @ state blocks candidate dispatch; comparison answers fail closed, never merged or voted",
            "an uncertain dispatched turn is recorded uncertain and never resent",
        ],
    },
];

/// Candidate evidence record for a non-guest site, if MaxRouter
/// has one. `None` for the mapped guest sites and unknown ids.
/// Returning a record enables nothing: see
/// [`candidate_dispatch_gate`].
pub fn candidate_map(site_id: &str) -> Option<&'static CandidateMap> {
    CANDIDATE_MAPS.iter().find(|c| c.site == site_id)
}

/// All six candidate/structural evidence records.
pub fn candidate_maps() -> &'static [CandidateMap; 6] {
    &CANDIDATE_MAPS
}

/// The candidate dispatch gate: refuses for every candidate site,
/// whatever the caller claims about sign-in, because no reviewed
/// production map + live proof exists in this Rust tool yet.
/// This is the fail-closed semantics MaxRouter keeps for these
/// sites; a future reviewed map change must replace this gate
/// deliberately, never by recording a candidate selector.
pub fn candidate_dispatch_gate(site_id: &str) -> Result<(), String> {
    match candidate_map(site_id) {
        Some(c) => Err(format!(
            "BROWSER_MAPPING_REQUIRED: {} is {:?} evidence only (chatMapped=false, \
             liveVerified=false); dispatch fails closed pending a reviewed production \
             map and live proof on the owner's machine",
            c.site, c.status
        )),
        None => Err(format!(
            "BROWSER_MAPPING_REQUIRED: {site_id} has no candidate map; refusing to guess selectors"
        )),
    }
}

#[cfg(test)]
mod candidate_tests {
    use super::*;

    #[test]
    fn six_candidate_sites_all_fail_closed() {
        assert_eq!(candidate_maps().len(), 6);
        for id in ["deepseek", "g4f", "askai", "t3-chat", "infinall", "arena"] {
            let c = candidate_map(id).unwrap();
            assert!(!c.chat_mapped, "{id}");
            assert!(c.dispatch_fail_closed, "{id}");
            assert!(!c.live_verified, "{id}");
            assert!(!c.required_evidence.is_empty(), "{id}");
            assert!(!c.driver_rules.is_empty(), "{id}");
            let e = candidate_dispatch_gate(id).unwrap_err();
            assert!(e.contains("BROWSER_MAPPING_REQUIRED"), "{id}: {e}");
            // A candidate record never becomes a builtin map.
            assert!(builtin_selector_map(id).is_none(), "{id}");
        }
        assert!(candidate_map("duckai").is_none());
        assert!(candidate_map("gemma").is_none());
        assert!(candidate_map("nope").is_none());
        assert!(candidate_dispatch_gate("nope").is_err());
    }

    #[test]
    fn gate_only_sites_have_no_selectors_or_locators() {
        for id in ["askai", "infinall"] {
            let c = candidate_map(id).unwrap();
            assert_eq!(c.status, CandidateStatus::GateOnlyNoCandidateMap, "{id}");
            assert!(c.selectors.is_empty(), "{id}");
            assert!(c.locators.is_empty(), "{id}");
            assert!(!c.gates.is_empty(), "{id}");
            assert!(c.gates.iter().all(|g| !g.forbidden_actions.is_empty()), "{id}");
        }
    }

    #[test]
    fn g4f_candidate_selectors_match_maxrouter_but_stay_candidate() {
        let c = candidate_map("g4f").unwrap();
        assert_eq!(c.status, CandidateStatus::CandidateFixtureOnly);
        let get = |slot: &str| {
            c.selectors.iter().find(|s| s.slot == slot).and_then(|s| s.selector)
        };
        assert_eq!(get("composer"), Some("#userInput"));
        assert_eq!(get("send"), Some("#sendButton"));
        assert_eq!(get("turn"), Some("section.chat-body > div.message"));
        assert_eq!(get("turnAnswer"), Some(".message:has(> .assistant) .content_inner"));
        assert_eq!(get("modelSelect"), Some("#model"));
        assert_eq!(get("providerSelect"), Some("#provider"));
    }

    #[test]
    fn t3_unproven_slots_stay_none() {
        let c = candidate_map("t3-chat").unwrap();
        assert_eq!(c.status, CandidateStatus::CandidatePartial);
        for slot in ["assistant", "done", "modelTrigger", "modelOptions", "modelIdAttribute"] {
            let s = c.selectors.iter().find(|s| s.slot == slot).unwrap();
            assert!(s.selector.is_none(), "{slot} must stay unfilled");
        }
        let composer = c.selectors.iter().find(|s| s.slot == "composer").unwrap();
        assert_eq!(composer.selector, Some("textarea#chat-input"));
        assert!(c.gates.iter().any(|g| g.id == "invisible-hcaptcha"));
    }

    #[test]
    fn arena_and_deepseek_are_structural_with_no_css_selectors() {
        for id in ["arena", "deepseek"] {
            let c = candidate_map(id).unwrap();
            assert!(c.selectors.is_empty(), "{id}: no CSS selector map");
            assert!(!c.locators.is_empty(), "{id}");
            for l in c.locators {
                assert!(
                    !l.names.iter().any(|n| n.contains('#') || n.contains('[')),
                    "{id}/{}: structural names only",
                    l.slot
                );
            }
        }
        let arena = candidate_map("arena").unwrap();
        assert_eq!(arena.status, CandidateStatus::CandidateStructural);
        assert!(arena.locators.iter().any(|l| l.slot == "pickerDialog"
            && l.names.contains(&"Mention a model")));
        assert!(arena.locators.iter().any(|l| l.slot == "termsDialog"));
        let deepseek = candidate_map("deepseek").unwrap();
        assert_eq!(deepseek.status, CandidateStatus::StructuralLoginGated);
        assert!(deepseek.locators.iter().any(|l| l.slot == "deepThinkToggle"));
        assert!(deepseek.locators.iter().any(|l| l.slot == "loginWall"));
    }
}

// ---------------------------------------------------------------------
// Wave 4 lane 9: selector map validation, versioning, and drift
// detection. A map is reviewed evidence, not a guess: any deviation
// from the builtin reviewed map, any ambiguous/missing required
// control on the live page, and any unreadable slot fail closed
// (SELECTOR_MAP_DRIFT / unknown). Nothing here invents, repairs, or
// substitutes a selector.
// ---------------------------------------------------------------------

/// Schema version of [`VersionedSelectorMap`] records.
pub const SELECTOR_MAP_SCHEMA_VERSION: u32 = 1;
/// Version of the candidate-evidence records above.
pub const CANDIDATE_MAP_VERSION: u32 = 1;
const MAX_SELECTOR_CHARS: usize = 512;

/// A builtin map plus its version identity. `map_version` bumps only
/// with a reviewed map change; `fingerprint` changes iff any slot
/// selector changes, so drift is detectable without diffing text.
#[derive(Debug, Clone, serde::Serialize)]
pub struct VersionedSelectorMap {
    pub site: &'static str,
    pub schema_version: u32,
    pub map_version: u32,
    /// Source of the reviewed evidence (never a live claim by itself).
    pub evidence_source: &'static str,
    pub fingerprint: String,
    pub map: SelectorMap,
}

/// All eight slots of a map in canonical order.
pub fn selector_map_slots(map: &SelectorMap) -> [(&'static str, Option<&str>); 8] {
    [
        ("composer", Some(map.composer.as_str())),
        ("send", Some(map.send.as_str())),
        ("assistant", Some(map.assistant.as_str())),
        ("new_chat", map.new_chat.as_deref()),
        ("busy", map.busy.as_deref()),
        ("error", map.error.as_deref()),
        ("model_trigger", map.model_trigger.as_deref()),
        ("model_options", map.model_options.as_deref()),
    ]
}

fn fnv1a64_hex(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for byte in part.bytes().chain(std::iter::once(0u8)) {
            hash ^= byte as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    format!("fnv1a64:{hash:016x}")
}

/// Deterministic fingerprint of a selector map (slot order fixed,
/// absent optional slots distinct from empty ones).
pub fn selector_map_fingerprint(map: &SelectorMap) -> String {
    let mut parts: Vec<String> = Vec::new();
    for (slot, selector) in selector_map_slots(map) {
        parts.push(format!("{slot}={}", selector.unwrap_or("<none>")));
    }
    fnv1a64_hex(&parts.iter().map(|s| s.as_str()).collect::<Vec<_>>())
}

/// Versioned builtin map for a mapped guest site; `None` (fail
/// closed) for candidate/gate-only/unknown sites.
pub fn builtin_versioned_map(site_id: &str) -> Option<VersionedSelectorMap> {
    let map = builtin_selector_map(site_id)?;
    let (site, map_version): (&'static str, u32) = match site_id {
        "duckai" => ("duckai", 1),
        "gemma" => ("gemma", 1),
        _ => return None,
    };
    Some(VersionedSelectorMap {
        site,
        schema_version: SELECTOR_MAP_SCHEMA_VERSION,
        map_version,
        evidence_source: "maxrouter src/browser/sites.mjs (reviewed, verbatim)",
        fingerprint: selector_map_fingerprint(&map),
        map,
    })
}

/// Decode CSS escapes (`\77 `, `\p`) so credential-vocabulary checks
/// see the selector the browser would see. Invalid escapes pass
/// through unchanged (the syntax checks below still judge shape).
fn css_unescape(selector: &str) -> String {
    let mut out = String::with_capacity(selector.len());
    let mut chars = selector.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        let mut hex = String::new();
        while hex.len() < 6 {
            match chars.peek() {
                Some(n) if n.is_ascii_hexdigit() => {
                    hex.push(*n);
                    chars.next();
                }
                _ => break,
            }
        }
        if hex.is_empty() {
            if let Some(n) = chars.next() {
                out.push(n);
            }
            continue;
        }
        // One whitespace after a hex escape is its terminator.
        if matches!(chars.peek(), Some(' ' | '\t')) {
            chars.next();
        }
        match u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
            Some(decoded) => out.push(decoded),
            None => out.push_str(&hex),
        }
    }
    out
}

/// Syntax-check one selector: bounded, trimmed, balanced brackets /
/// parens / quotes, no script or markup smuggling, no dangling
/// combinator, never a bare universal selector.
pub fn validate_selector_syntax(slot: &str, selector: &str) -> Result<(), String> {
    let bad = |why: &str| format!("INVALID_SELECTOR: slot {slot}: {why}: {selector:?}");
    if selector.trim() != selector || selector.is_empty() {
        return Err(bad("selector must be non-empty and trimmed"));
    }
    if selector.chars().count() > MAX_SELECTOR_CHARS {
        return Err(bad("selector exceeds length bound"));
    }
    if selector == "*" {
        return Err(bad("bare universal selector is never a reviewed control"));
    }
    let lower = selector.to_ascii_lowercase();
    if lower.contains("javascript:") || lower.contains("<") || lower.contains(">") && lower.contains("</") {
        return Err(bad("markup/script content is not a selector"));
    }
    if selector.chars().any(|c| c.is_control() || matches!(c, ';' | '{' | '}' | '`')) {
        return Err(bad("control or stylesheet characters are not allowed"));
    }
    // A reviewed chat map never targets a credential field: a
    // supplied map pointing the composer at a password input would
    // type the prompt into a sign-in form (wave 11). Wave 13: the
    // check runs on CSS-unescaped text and rejects the credential
    // vocabulary itself, so operator spellings ([type*=pass],
    // [type~=password], [name=password]) and escape spellings
    // ([type="pass\77 ord"]) cannot slip past a literal list. No
    // reviewed chat control needs these words in its selector.
    let unescaped = css_unescape(&lower);
    let compact_lower: String = unescaped.chars().filter(|c| !c.is_whitespace()).collect();
    // Wave 16: the credential vocabulary covers the whole
    // sign-in surface, not only password fields — a composer
    // pointed at a hidden/email/tel/username/OTP field would
    // type the prompt into a sign-in form just the same.
    // Type-attribute spellings are matched as attributes so a
    // class like `.stop_generating-hidden` stays valid.
    let credential_type = ["hidden", "email", "tel"].iter().any(|t| {
        compact_lower.contains(&format!("type={t}"))
            || compact_lower.contains(&format!("type=\"{t}\""))
            || compact_lower.contains(&format!("type='{t}'"))
            || compact_lower.contains(&format!("[type*={t}"))
            || compact_lower.contains(&format!("[type^={t}"))
    });
    if compact_lower.contains("password")
        || compact_lower.contains("passwd")
        || compact_lower.contains("passcode")
        || compact_lower.contains("one-time-code")
        || compact_lower.contains("autocomplete=otp")
        || compact_lower.contains("totp")
        || compact_lower.contains("username")
        || compact_lower.contains("user-name")
        || compact_lower.contains("verification-code")
        || compact_lower.contains("[type*=pass")
        || compact_lower.contains("[type^=pass")
        || credential_type
    {
        return Err(bad("credential fields are never a reviewed chat control"));
    }
    if selector.starts_with(['>', '+', '~']) || selector.ends_with(['>', '+', '~', ',']) {
        return Err(bad("dangling combinator"));
    }
    if selector.contains("[]") || selector.contains("()") {
        return Err(bad("empty attribute/pseudo argument"));
    }
    // Quote-stripped shape checks: a universal selector anywhere
    // ("div *", "*.foo"), adjacent combinators/commas ("div,,span",
    // "div > > span"), a bare "."/"#"/":" with no name, or an
    // attribute with no name/value ("[=x]", "[data-x=]") is never a
    // reviewed control.
    let mut unquoted = String::new();
    let mut quote: Option<char> = None;
    for c in selector.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, c) => unquoted.push(c),
        }
    }
    // '*' as an attribute operator ([href*=x]) is fine; a universal
    // selector compound is not.
    if unquoted
        .char_indices()
        .any(|(i, c)| c == '*' && unquoted[i + 1..].chars().next() != Some('='))
    {
        return Err(bad("universal selector is never a reviewed control"));
    }
    let compact: String = unquoted.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.contains(",,")
        || compact.contains(">>")
        || compact.contains(">+")
        || compact.contains(">~")
        || compact.contains("+>")
        || compact.contains("~>")
        || compact.contains(",>")
        || compact.contains(">,")
    {
        return Err(bad("adjacent combinators"));
    }
    for (i, c) in unquoted.char_indices() {
        if matches!(c, '.' | '#' | ':') {
            let next = unquoted[i + c.len_utf8()..].chars().next();
            if !next.is_some_and(|n| {
                n.is_ascii_alphanumeric() || n == '-' || n == '_' || (c == ':' && n == ':')
            }) {
                return Err(bad("bare class/id/pseudo marker with no name"));
            }
        }
    }
    // On the original text: a quoted value ("[data-x=\"v\"]")
    // strips to "[data-x=]" above and must not false-positive.
    if selector.contains("[=") || selector.contains("=]") {
        return Err(bad("attribute selector with no name or value"));
    }
    let mut brackets = 0i32;
    let mut parens = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for c in selector.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), '\\') => escaped = true,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[') => brackets += 1,
            (None, ']') => brackets -= 1,
            (None, '(') => parens += 1,
            (None, ')') => parens -= 1,
            _ => {}
        }
        if brackets < 0 || parens < 0 {
            return Err(bad("unbalanced brackets/parens"));
        }
    }
    if quote.is_some() || brackets != 0 || parens != 0 {
        return Err(bad("unbalanced brackets/parens/quotes"));
    }
    Ok(())
}

/// Validate a production selector map for `site_id`. Candidate and
/// gate-only sites have no production map to validate: they fail
/// closed here, so validation can never promote candidate evidence.
pub fn validate_selector_map(site_id: &str, map: &SelectorMap) -> Result<(), String> {
    if builtin_selector_map(site_id).is_none() {
        return Err(format!(
            "BROWSER_MAPPING_REQUIRED: {site_id} has no reviewed production \
             selector map; refusing to validate or guess one"
        ));
    }
    for (slot, selector) in selector_map_slots(map) {
        match selector {
            Some(s) => validate_selector_syntax(slot, s)?,
            None if matches!(slot, "composer" | "send" | "assistant") => {
                return Err(format!("INVALID_SELECTOR: slot {slot} is required"));
            }
            None => {}
        }
    }
    // Model picker is a pair: a lone trigger or lone options list
    // must never be wired (MaxRouter t3-chat rule, applied generally).
    if map.model_trigger.is_some() != map.model_options.is_some() {
        return Err(
            "INVALID_SELECTOR: model_trigger and model_options must be present together"
                .into(),
        );
    }
    // One selector, one slot: reuse across slots makes controls
    // indistinguishable (e.g. busy == send would fake completion).
    let present: Vec<(&str, &str)> = selector_map_slots(map)
        .into_iter()
        .filter_map(|(slot, s)| s.map(|s| (slot, s)))
        .collect();
    // Whitespace variants of one selector ("div .x" / "div  .x")
    // are the same control (wave 13); collapse runs before comparing.
    let normalized: Vec<String> = present
        .iter()
        .map(|(_, s)| s.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect();
    for i in 0..present.len() {
        for j in (i + 1)..present.len() {
            if normalized[i] == normalized[j] {
                return Err(format!(
                    "INVALID_SELECTOR: slots {} and {} share selector {:?}",
                    present[i].0, present[j].0, present[i].1
                ));
            }
        }
    }
    Ok(())
}

/// One field-level difference between an expected and observed map.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SelectorDriftKind {
    Changed,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SelectorDrift {
    pub slot: &'static str,
    pub kind: SelectorDriftKind,
    pub expected: Option<String>,
    pub observed: Option<String>,
}

/// Field-level diff of two maps, in canonical slot order.
pub fn diff_selector_maps(expected: &SelectorMap, observed: &SelectorMap) -> Vec<SelectorDrift> {
    let mut drift = Vec::new();
    for ((slot, exp), (_, obs)) in selector_map_slots(expected)
        .into_iter()
        .zip(selector_map_slots(observed))
    {
        if exp == obs {
            continue;
        }
        let kind = match (exp, obs) {
            (None, Some(_)) => SelectorDriftKind::Added,
            (Some(_), None) => SelectorDriftKind::Removed,
            _ => SelectorDriftKind::Changed,
        };
        drift.push(SelectorDrift {
            slot,
            kind,
            expected: exp.map(|s| s.to_string()),
            observed: obs.map(|s| s.to_string()),
        });
    }
    drift
}

/// Fail closed unless `map` is exactly the builtin reviewed map for
/// the site. Any deviation is drift: it is reported by slot, never
/// repaired, substituted, or silently accepted.
pub fn assert_map_matches_builtin(site_id: &str, map: &SelectorMap) -> Result<(), String> {
    validate_selector_map(site_id, map)?;
    let builtin = builtin_selector_map(site_id).expect("validated above");
    let drift = diff_selector_maps(&builtin, map);
    if drift.is_empty() {
        return Ok(());
    }
    let slots: Vec<&str> = drift.iter().map(|d| d.slot).collect();
    Err(format!(
        "SELECTOR_MAP_DRIFT: {site_id} map differs from the reviewed builtin \
         in slot(s) {}; refusing to dispatch on unreviewed selectors",
        slots.join(", ")
    ))
}

/// Live-page observation for one slot: how many *visible* elements
/// the reviewed selector matched. `None` = the read failed/timed
/// out (unknown, never treated as zero or clear).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SlotObservation {
    pub slot: String,
    pub visible_matches: Option<usize>,
}

impl SlotObservation {
    pub fn new(slot: &str, visible_matches: Option<usize>) -> Self {
        Self { slot: slot.to_string(), visible_matches }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MapHealthStatus {
    Healthy,
    Drifted,
    Unknown,
    /// Fatal-looking observation(s) not yet persistent enough to
    /// call drift (hydration transient). Dispatch still blocked.
    TransientDrift,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MapIssueSeverity {
    /// Blocks dispatch.
    Fatal,
    /// Recorded; dispatch may proceed (e.g. collapsed sidebar).
    Warning,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MapHealthIssue {
    pub slot: String,
    pub severity: MapIssueSeverity,
    pub kind: &'static str,
    pub detail: String,
}

/// Health verdict for a builtin map against live observations.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct MapHealth {
    pub site: String,
    pub map_version: u32,
    pub fingerprint: String,
    pub status: MapHealthStatus,
    pub dispatch_allowed: bool,
    pub issues: Vec<MapHealthIssue>,
}

/// What the dispatch path may do with one health verdict (wave 15).
/// Only a Healthy verdict that allows dispatch may type/send.
/// Transient drift and Unknown (unreadable/unobserved slot) may be
/// re-polled while the composer deadline remains — hydration can
/// recover — but they never dispatch, and at the deadline they
/// refuse exactly like persistent drift. Before wave 15 the caller
/// fell through on Unknown (and on a health-evaluation error) and
/// typed anyway: unknown is not clear.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriftGate {
    Allow,
    Retry,
    Refuse,
}

impl MapHealth {
    pub fn gate(&self, before_deadline: bool) -> DriftGate {
        match self.status {
            MapHealthStatus::Healthy if self.dispatch_allowed => DriftGate::Allow,
            MapHealthStatus::TransientDrift | MapHealthStatus::Unknown
                if before_deadline =>
            {
                DriftGate::Retry
            }
            _ => DriftGate::Refuse,
        }
    }
}

/// Evaluate live slot observations against the builtin reviewed map.
///
/// Rules (fail closed, wave-9 semantics): composer must match
/// exactly one visible control; send matching more than one is
/// fatal, matching zero is a warning (known Send/Ask label drift is
/// resolved by the reviewed send tiers at dispatch, which fail
/// closed themselves); busy matching more than one is fatal;
/// assistant and model_options may match any number (turns / open
/// picker); new_chat/model_trigger/error duplicates are warning
/// drift evidence. A missing/unreadable observation for any mapped
/// slot is unknown; observations for unmapped/unknown slots are
/// drift. Absent busy/error/model_options is normal (idle / picker
/// closed); absent new_chat/model_trigger is a warning.
pub fn evaluate_map_health(
    site_id: &str,
    observations: &[SlotObservation],
) -> Result<MapHealth, String> {
    let versioned = builtin_versioned_map(site_id).ok_or_else(|| {
        format!(
            "BROWSER_MAPPING_REQUIRED: {site_id} has no reviewed production \
             map to check health against; refusing to guess selectors"
        )
    })?;
    let mut issues: Vec<MapHealthIssue> = Vec::new();
    let mut issue = |slot: &str, severity: MapIssueSeverity, kind: &'static str, detail: String| {
        issues.push(MapHealthIssue { slot: slot.to_string(), severity, kind, detail });
    };
    // Duplicate or foreign observation entries are drift, not data.
    let mapped: Vec<&str> = selector_map_slots(&versioned.map)
        .into_iter()
        .filter(|(_, s)| s.is_some())
        .map(|(slot, _)| slot)
        .collect();
    // Bounded input (wave 11): a real map has 8 slots. An
    // observation flood, an unbounded slot name echoed into the
    // monitor, or an implausible match count is drift evidence,
    // never data to process quadratically or render verbatim.
    if observations.len() > 32 {
        issue("(observations)", MapIssueSeverity::Fatal, "observation-flood",
            format!("{} observations for an 8-slot map", observations.len()));
    }
    let bounded: &[SlotObservation] = &observations[..observations.len().min(32)];
    for (i, obs) in bounded.iter().enumerate() {
        // Slot names are untrusted: control characters must not ride
        // into monitor/report lines (wave 13).
        let slot_label: String = obs
            .slot
            .chars()
            .take(64)
            .map(|c| if c.is_control() { '?' } else { c })
            .collect();
        if obs.slot.chars().count() > 64 {
            issue(&slot_label, MapIssueSeverity::Fatal, "slot-name-too-long",
                "slot name exceeds the reviewed vocabulary bound".into());
        }
        if bounded[..i].iter().any(|o| o.slot == obs.slot) {
            issue(&slot_label, MapIssueSeverity::Fatal, "duplicate-observation",
                "slot observed more than once".into());
        }
        if !mapped.contains(&obs.slot.as_str()) {
            issue(&slot_label, MapIssueSeverity::Fatal, "unmapped-slot",
                "observation for a slot the reviewed map does not define".into());
        }
        if obs.visible_matches.is_some_and(|n| n > 100_000) {
            issue(&slot_label, MapIssueSeverity::Fatal, "implausible-count",
                "visible match count is not a plausible page observation".into());
        }
    }
    for slot in &mapped {
        let obs = bounded.iter().find(|o| o.slot == *slot);
        let count = match obs {
            None => {
                issue(slot, MapIssueSeverity::Fatal, "unobserved",
                    "mapped slot was not observed; unknown is not clear".into());
                continue;
            }
            Some(o) => match o.visible_matches {
                None => {
                    issue(slot, MapIssueSeverity::Fatal, "unreadable",
                        "slot read failed; unknown is not clear".into());
                    continue;
                }
                Some(n) => n,
            },
        };
        match *slot {
            "composer" => {
                if count != 1 {
                    issue(slot, MapIssueSeverity::Fatal, "required-control-count",
                        format!("expected exactly 1 visible composer, found {count}"));
                }
            }
            "send" => {
                if count > 1 {
                    issue(slot, MapIssueSeverity::Fatal, "required-control-count",
                        format!("expected at most 1 visible send, found {count}"));
                } else if count == 0 {
                    // Known label drift (Duck.ai Send -> Ask): the
                    // reviewed send tiers resolve it at dispatch
                    // time and fail ambiguous/absent there. Absence
                    // of the map selector alone is a warning, not
                    // proof the page drifted beyond the tiers.
                    issue(slot, MapIssueSeverity::Warning, "send-selector-absent",
                        "map send selector matched nothing (label drift tier may resolve it)".into());
                }
            }
            // Assistant turns and picker options are legitimately
            // many; zero is a fresh chat / closed picker. But a
            // selector suddenly matching thousands of nodes (or
            // more picker rows than any catalogue bound) has
            // drifted onto page chrome: extraction would be
            // ambiguous, so dispatch blocks (wave 11).
            "assistant" => {
                if count > 2048 {
                    issue(slot, MapIssueSeverity::Fatal, "ambiguous-control",
                        format!("assistant selector matched {count} visible nodes; drifted onto page chrome"));
                }
            }
            "model_options" => {
                if count > 512 {
                    issue(slot, MapIssueSeverity::Fatal, "ambiguous-control",
                        format!("model_options selector matched {count} visible nodes; beyond any picker catalogue"));
                }
            }
            "busy" => {
                if count > 1 {
                    issue(slot, MapIssueSeverity::Fatal, "ambiguous-control",
                        format!("expected at most 1 visible busy, found {count}"));
                }
            }
            // Duplicate error elements are fatal: gate evidence
            // would be ambiguous (the first match could hide a
            // quota/login wall in the second). new_chat /
            // model_trigger duplicates are warning drift only.
            "error" => {
                if count > 1 {
                    issue(slot, MapIssueSeverity::Fatal, "ambiguous-control",
                        format!("expected at most 1 visible error, found {count}"));
                }
            }
            _ => {
                if count > 1 {
                    issue(slot, MapIssueSeverity::Warning, "ambiguous-control",
                        format!("expected at most 1 visible {slot}, found {count}"));
                } else if count == 0 && matches!(*slot, "new_chat" | "model_trigger") {
                    issue(slot, MapIssueSeverity::Warning, "control-absent",
                        format!("{slot} not visible (collapsed UI or drift)"));
                }
            }
        }
    }
    let has_unknown = issues
        .iter()
        .any(|i| matches!(i.kind, "unobserved" | "unreadable"));
    let has_fatal = issues.iter().any(|i| i.severity == MapIssueSeverity::Fatal);
    let status = if has_fatal && !has_unknown {
        MapHealthStatus::Drifted
    } else if has_unknown {
        MapHealthStatus::Unknown
    } else {
        MapHealthStatus::Healthy
    };
    Ok(MapHealth {
        site: versioned.site.to_string(),
        map_version: versioned.map_version,
        fingerprint: versioned.fingerprint,
        status,
        dispatch_allowed: !has_fatal,
        issues,
    })
}


/// Consecutive-observation drift tracker (wave 9). One fatal
/// observation during hydration is not yet selector drift — the
/// page may still be rendering — but it blocks dispatch while it
/// lasts. The same fatal slot/kind persisting for
/// `drift_after` consecutive observations is declared drift; a
/// clean observation resets every streak (recovery is recognised,
/// not latched). Unknown observations neither advance nor reset a
/// streak: unreadable is not clear and not drift.
#[derive(Debug, Clone)]
pub struct MapHealthTracker {
    drift_after: u32,
    streaks: Vec<(String, &'static str, u32)>,
    observations: u64,
    /// Site the streaks belong to; switching site resets them, so
    /// one site's transient can never complete another's drift.
    site: Option<String>,
}

impl MapHealthTracker {
    pub fn new(drift_after: u32) -> Self {
        Self {
            drift_after: drift_after.max(1),
            streaks: Vec::new(),
            observations: 0,
            site: None,
        }
    }
    pub fn observations(&self) -> u64 {
        self.observations
    }
    /// Current consecutive streak for one slot/kind (0 = none).
    pub fn streak(&self, slot: &str, kind: &str) -> u32 {
        self.streaks
            .iter()
            .find(|(s, k, _)| s == slot && *k == kind)
            .map(|(_, _, n)| *n)
            .unwrap_or(0)
    }
    pub fn observe(
        &mut self,
        site_id: &str,
        observations: &[SlotObservation],
    ) -> Result<MapHealth, String> {
        let mut health = evaluate_map_health(site_id, observations)?;
        if self.site.as_deref() != Some(site_id) {
            self.streaks.clear();
            self.site = Some(site_id.to_string());
        }
        self.observations += 1;
        if health.status == MapHealthStatus::Unknown {
            return Ok(health);
        }
        // One observation advances a streak by at most one, even
        // when several issues name the same slot/kind (wave 11):
        // persistence means consecutive polls, not issue count.
        let mut fatal: Vec<(String, &'static str)> = Vec::new();
        for i in health.issues.iter().filter(|i| i.severity == MapIssueSeverity::Fatal) {
            let entry = (i.slot.clone(), i.kind);
            if !fatal.contains(&entry) {
                fatal.push(entry);
            }
        }
        if fatal.is_empty() {
            self.streaks.clear();
            return Ok(health);
        }
        // Advance present streaks, drop vanished ones.
        self.streaks.retain(|(slot, kind, _)| {
            fatal.iter().any(|(s, k)| s == slot && k == kind)
        });
        for (slot, kind) in &fatal {
            match self.streaks.iter_mut().find(|(s, k, _)| s == slot && k == kind) {
                Some(entry) => entry.2 += 1,
                None => self.streaks.push((slot.clone(), kind, 1)),
            }
        }
        let persistent = self.streaks.iter().any(|(_, _, n)| *n >= self.drift_after);
        if !persistent {
            health.status = MapHealthStatus::TransientDrift;
        }
        health.dispatch_allowed = false;
        Ok(health)
    }
}

/// Fingerprint of a candidate-evidence record, so silent edits to
/// the recorded evidence are detectable. Enables nothing.
pub fn candidate_map_fingerprint(site_id: &str) -> Option<String> {
    let c = candidate_map(site_id)?;
    let mut parts: Vec<String> = vec![
        format!("v{CANDIDATE_MAP_VERSION}"),
        c.site.to_string(),
        format!("{:?}", c.status),
        format!("chat_mapped={} fail_closed={} live={}",
            c.chat_mapped, c.dispatch_fail_closed, c.live_verified),
    ];
    for s in c.selectors {
        parts.push(format!("sel:{}={}", s.slot, s.selector.unwrap_or("<none>")));
    }
    for l in c.locators {
        parts.push(format!("loc:{}:{}:{}", l.slot, l.kind, l.names.join("|")));
    }
    for g in c.gates {
        parts.push(format!("gate:{}:{}", g.id, g.kind));
    }
    Some(fnv1a64_hex(&parts.iter().map(|s| s.as_str()).collect::<Vec<_>>()))
}

/// Self-audit of all six candidate records: fail-closed flags,
/// unique slots, vocabulary, and human-gate completeness. Returns
/// the record count. Any broken invariant is an error, so evidence
/// edits cannot quietly weaken the gate.
pub fn validate_candidate_maps() -> Result<usize, String> {
    let maps = candidate_maps();
    let mut sites: Vec<&str> = Vec::new();
    for c in maps {
        if sites.contains(&c.site) {
            return Err(format!("candidate map duplicate site {}", c.site));
        }
        sites.push(c.site);
        if c.chat_mapped || !c.dispatch_fail_closed || c.live_verified {
            return Err(format!(
                "candidate {}: flags must stay chat_mapped=false, \
                 dispatch_fail_closed=true, live_verified=false",
                c.site
            ));
        }
        if builtin_selector_map(c.site).is_some() {
            return Err(format!("candidate {} also has a builtin map", c.site));
        }
        if c.evidence.trim().is_empty()
            || c.required_evidence.is_empty()
            || c.driver_rules.is_empty()
        {
            return Err(format!("candidate {}: evidence record incomplete", c.site));
        }
        let mut slots: Vec<&str> = Vec::new();
        for s in c.selectors {
            if slots.contains(&s.slot) {
                return Err(format!("candidate {} duplicate selector slot {}", c.site, s.slot));
            }
            slots.push(s.slot);
            if s.note.trim().is_empty() {
                return Err(format!("candidate {}/{}: note required", c.site, s.slot));
            }
            if let Some(sel) = s.selector {
                // Turn-mode tokens (e.g. "turn-pair") are mechanism
                // names, not CSS; validate only selector-shaped ones.
                if sel.contains(['#', '.', '[', '>', ':']) {
                    validate_selector_syntax(s.slot, sel)
                        .map_err(|e| format!("candidate {}: {e}", c.site))?;
                }
            }
        }
        let mut loc_slots: Vec<&str> = Vec::new();
        for l in c.locators {
            if loc_slots.contains(&l.slot) {
                return Err(format!("candidate {} duplicate locator slot {}", c.site, l.slot));
            }
            loc_slots.push(l.slot);
            if !matches!(l.kind, "role" | "text" | "structural")
                || !matches!(l.uniqueness, "usable-unique" | "unique" | "counted")
                || l.scope.trim().is_empty()
                || l.evidence.trim().is_empty()
            {
                return Err(format!("candidate {}/{}: locator vocabulary invalid", c.site, l.slot));
            }
        }
        for g in c.gates {
            if g.forbidden_actions.is_empty() || g.resume.trim().is_empty() {
                return Err(format!("candidate {} gate {} incomplete", c.site, g.id));
            }
        }
        match c.status {
            CandidateStatus::GateOnlyNoCandidateMap
                if !c.selectors.is_empty() || !c.locators.is_empty() =>
            {
                return Err(format!("candidate {}: gate-only site gained selectors", c.site));
            }
            CandidateStatus::CandidateStructural | CandidateStatus::StructuralLoginGated
                if !c.selectors.is_empty() =>
            {
                return Err(format!("candidate {}: structural site gained CSS selectors", c.site));
            }
            _ => {}
        }
    }
    Ok(maps.len())
}

#[cfg(test)]
mod validation_drift_tests {
    use super::*;

    fn healthy_obs(site: &str) -> Vec<SlotObservation> {
        let map = builtin_selector_map(site).unwrap();
        selector_map_slots(&map)
            .into_iter()
            .filter(|(_, s)| s.is_some())
            .map(|(slot, _)| {
                SlotObservation::new(slot, Some(if slot == "assistant" { 2 } else { 1 }))
            })
            .collect()
    }

    #[test]
    fn builtin_maps_validate_and_match_themselves() {
        for site in ["duckai", "gemma"] {
            let map = builtin_selector_map(site).unwrap();
            validate_selector_map(site, &map).unwrap();
            assert_map_matches_builtin(site, &map).unwrap();
            let v = builtin_versioned_map(site).unwrap();
            assert_eq!(v.schema_version, SELECTOR_MAP_SCHEMA_VERSION);
            assert_eq!(v.map_version, 1);
            assert_eq!(v.fingerprint, selector_map_fingerprint(&map));
        }
        assert!(builtin_versioned_map("arena").is_none());
        assert!(builtin_versioned_map("nope").is_none());
    }

    #[test]
    fn candidate_sites_never_validate_as_production() {
        let duck = builtin_selector_map("duckai").unwrap();
        for site in ["deepseek", "g4f", "askai", "t3-chat", "infinall", "arena"] {
            let err = validate_selector_map(site, &duck).unwrap_err();
            assert!(err.contains("BROWSER_MAPPING_REQUIRED"), "{site}: {err}");
            assert!(evaluate_map_health(site, &[]).is_err(), "{site}");
        }
    }

    #[test]
    fn selector_syntax_rejects_smuggling_and_imbalance() {
        for bad in [
            "",
            " textarea",
            "*",
            "button[aria-label=\"Send\"",
            "button:has-text(\"New Chat\")]",
            "javascript:alert(1)",
            "<script>",
            "button; color:red",
            "> button",
            "button >",
            "button[]",
            "div { }",
        ] {
            assert!(validate_selector_syntax("send", bad).is_err(), "{bad:?}");
        }
        for good in [
            "textarea[name=\"user-prompt\"]",
            "button:has-text(\"New Chat\")",
            "section.chat-body > div.message",
            ".stop_generating:not(.stop_generating-hidden)",
        ] {
            validate_selector_syntax("send", good).unwrap();
        }
    }

    #[test]
    fn map_validation_pairing_and_duplicate_slots() {
        let mut map = builtin_selector_map("gemma").unwrap();
        map.model_options = None;
        assert!(validate_selector_map("gemma", &map).unwrap_err().contains("together"));
        let mut map = builtin_selector_map("duckai").unwrap();
        map.busy = Some(map.send.clone());
        assert!(validate_selector_map("duckai", &map).unwrap_err().contains("share selector"));
        let mut map = builtin_selector_map("duckai").unwrap();
        map.composer = String::new();
        assert!(validate_selector_map("duckai", &map).is_err());
    }

    #[test]
    fn drift_diff_and_assert_fail_closed() {
        let builtin = builtin_selector_map("duckai").unwrap();
        // The known Send/Ask label drift is reported, never adopted.
        let mut drifted = builtin.clone();
        drifted.send = "button[aria-label=\"Ask\"]".into();
        let drift = diff_selector_maps(&builtin, &drifted);
        assert_eq!(drift.len(), 1);
        assert_eq!(drift[0].slot, "send");
        assert_eq!(drift[0].kind, SelectorDriftKind::Changed);
        let err = assert_map_matches_builtin("duckai", &drifted).unwrap_err();
        assert!(err.contains("SELECTOR_MAP_DRIFT"), "{err}");
        assert!(err.contains("send"), "{err}");
        assert_ne!(
            selector_map_fingerprint(&builtin),
            selector_map_fingerprint(&drifted)
        );
        // Added/removed optional slots are drift too.
        let mut removed = builtin.clone();
        removed.error = None;
        let drift = diff_selector_maps(&builtin, &removed);
        assert_eq!(drift[0].kind, SelectorDriftKind::Removed);
        let mut gemma = builtin_selector_map("gemma").unwrap();
        gemma.error = Some("p[role=\"alert\"]".into());
        let drift = diff_selector_maps(&builtin_selector_map("gemma").unwrap(), &gemma);
        assert_eq!(drift[0].kind, SelectorDriftKind::Added);
        assert!(assert_map_matches_builtin("gemma", &gemma).is_err());
    }

    #[test]
    fn fingerprint_stable_and_slot_sensitive() {
        let a = builtin_selector_map("gemma").unwrap();
        let b = builtin_selector_map("gemma").unwrap();
        assert_eq!(selector_map_fingerprint(&a), selector_map_fingerprint(&b));
        assert!(selector_map_fingerprint(&a).starts_with("fnv1a64:"));
        assert_ne!(
            selector_map_fingerprint(&a),
            selector_map_fingerprint(&builtin_selector_map("duckai").unwrap())
        );
    }

    #[test]
    fn healthy_page_allows_dispatch() {
        let health = evaluate_map_health("duckai", &healthy_obs("duckai")).unwrap();
        assert_eq!(health.status, MapHealthStatus::Healthy);
        assert!(health.dispatch_allowed);
        assert!(health.issues.is_empty());
        // Fresh chat: zero assistant, idle busy/error, closed picker.
        let mut obs = healthy_obs("gemma");
        for o in &mut obs {
            if matches!(o.slot.as_str(), "assistant" | "busy" | "model_options") {
                o.visible_matches = Some(0);
            }
        }
        let health = evaluate_map_health("gemma", &obs).unwrap();
        assert!(health.dispatch_allowed, "{:?}", health.issues);
    }

    #[test]
    fn missing_or_ambiguous_required_control_is_drift() {
        let mut obs = healthy_obs("duckai");
        obs.iter_mut().find(|o| o.slot == "composer").unwrap().visible_matches = Some(0);
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert_eq!(health.status, MapHealthStatus::Drifted);
        assert!(!health.dispatch_allowed);
        let mut obs = healthy_obs("duckai");
        obs.iter_mut().find(|o| o.slot == "send").unwrap().visible_matches = Some(2);
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert!(!health.dispatch_allowed);
        assert!(health.issues.iter().any(|i| i.slot == "send" && i.severity == MapIssueSeverity::Fatal));
    }

    #[test]
    fn unreadable_or_unobserved_slot_is_unknown_not_clear() {
        let mut obs = healthy_obs("gemma");
        obs.iter_mut().find(|o| o.slot == "composer").unwrap().visible_matches = None;
        let health = evaluate_map_health("gemma", &obs).unwrap();
        assert_eq!(health.status, MapHealthStatus::Unknown);
        assert!(!health.dispatch_allowed);
        let obs: Vec<_> = healthy_obs("gemma")
            .into_iter()
            .filter(|o| o.slot != "send")
            .collect();
        let health = evaluate_map_health("gemma", &obs).unwrap();
        assert_eq!(health.status, MapHealthStatus::Unknown);
        assert!(!health.dispatch_allowed);
    }

    #[test]
    fn foreign_and_duplicate_observations_are_drift() {
        let mut obs = healthy_obs("duckai");
        obs.push(SlotObservation::new("captcha", Some(1)));
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert!(!health.dispatch_allowed);
        assert!(health.issues.iter().any(|i| i.kind == "unmapped-slot"));
        // Gemma has no error slot: observing one is foreign.
        let mut obs = healthy_obs("gemma");
        obs.push(SlotObservation::new("error", Some(0)));
        assert!(!evaluate_map_health("gemma", &obs).unwrap().dispatch_allowed);
        let mut obs = healthy_obs("duckai");
        obs.push(SlotObservation::new("send", Some(1)));
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert!(health.issues.iter().any(|i| i.kind == "duplicate-observation"));
        assert!(!health.dispatch_allowed);
    }

    #[test]
    fn absent_new_chat_is_warning_not_block() {
        let mut obs = healthy_obs("duckai");
        obs.iter_mut().find(|o| o.slot == "new_chat").unwrap().visible_matches = Some(0);
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert_eq!(health.status, MapHealthStatus::Healthy);
        assert!(health.dispatch_allowed);
        assert_eq!(health.issues.len(), 1);
        assert_eq!(health.issues[0].severity, MapIssueSeverity::Warning);
    }

    #[test]
    fn wave9_health_semantics_send_absent_and_picker_open() {
        // Duck.ai Send->Ask label drift: map send absent is a
        // warning; dispatch tiers decide, health does not block.
        let mut obs = healthy_obs("duckai");
        obs.iter_mut().find(|o| o.slot == "send").unwrap().visible_matches = Some(0);
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert!(health.dispatch_allowed, "{:?}", health.issues);
        assert!(health.issues.iter().any(|i| i.kind == "send-selector-absent"
            && i.severity == MapIssueSeverity::Warning));
        // Open model picker: many options is normal, not drift.
        let mut obs = healthy_obs("gemma");
        obs.iter_mut().find(|o| o.slot == "model_options").unwrap().visible_matches = Some(12);
        let health = evaluate_map_health("gemma", &obs).unwrap();
        assert!(health.dispatch_allowed, "{:?}", health.issues);
        // Duplicate busy is still fatal (completion would be faked).
        let mut obs = healthy_obs("gemma");
        obs.iter_mut().find(|o| o.slot == "busy").unwrap().visible_matches = Some(2);
        assert!(!evaluate_map_health("gemma", &obs).unwrap().dispatch_allowed);
    }

    #[test]
    fn wave9_drift_tracker_transient_persistent_and_recovery() {
        let mut tracker = MapHealthTracker::new(3);
        let mut bad = healthy_obs("gemma");
        bad.iter_mut().find(|o| o.slot == "composer").unwrap().visible_matches = Some(2);
        // Hydration transient: blocked, but not yet declared drift.
        for _ in 0..2 {
            let h = tracker.observe("gemma", &bad).unwrap();
            assert_eq!(h.status, MapHealthStatus::TransientDrift);
            assert!(!h.dispatch_allowed);
        }
        assert_eq!(tracker.streak("composer", "required-control-count"), 2);
        // Unknown neither advances nor resets the streak.
        let mut unknown = bad.clone();
        unknown.iter_mut().find(|o| o.slot == "send").unwrap().visible_matches = None;
        assert_eq!(
            tracker.observe("gemma", &unknown).unwrap().status,
            MapHealthStatus::Unknown
        );
        assert_eq!(tracker.streak("composer", "required-control-count"), 2);
        // Third consecutive fatal: persistent drift.
        let h = tracker.observe("gemma", &bad).unwrap();
        assert_eq!(h.status, MapHealthStatus::Drifted);
        assert!(!h.dispatch_allowed);
        // Recovery is recognised and resets streaks.
        let h = tracker.observe("gemma", &healthy_obs("gemma")).unwrap();
        assert_eq!(h.status, MapHealthStatus::Healthy);
        assert!(h.dispatch_allowed);
        assert_eq!(tracker.streak("composer", "required-control-count"), 0);
    }

    #[test]
    fn candidate_records_self_audit_and_fingerprints() {
        assert_eq!(validate_candidate_maps().unwrap(), 6);
        let mut fps = Vec::new();
        for c in candidate_maps() {
            let fp = candidate_map_fingerprint(c.site).unwrap();
            assert!(fp.starts_with("fnv1a64:"), "{}", c.site);
            assert!(!fps.contains(&fp), "fingerprint collision {}", c.site);
            fps.push(fp);
        }
        assert!(candidate_map_fingerprint("duckai").is_none());
        assert!(candidate_map_fingerprint("nope").is_none());
    }
}

#[cfg(test)]
mod wave10_tests {
    use super::*;

    fn healthy_obs(site: &str) -> Vec<SlotObservation> {
        let map = builtin_selector_map(site).unwrap();
        selector_map_slots(&map)
            .into_iter()
            .filter(|(_, s)| s.is_some())
            .map(|(slot, _)| {
                SlotObservation::new(slot, Some(if slot == "assistant" { 2 } else { 1 }))
            })
            .collect()
    }

    #[test]
    fn wave10_selector_syntax_adversarial_shapes() {
        for bad in [
            "div *",
            "*.foo",
            "div,,span",
            "div > > span",
            "div > , span",
            ".",
            "#",
            "div:",
            "[data-x=]",
            "[=x]",
            "button,,",
        ] {
            assert!(validate_selector_syntax("send", bad).is_err(), "{bad:?}");
        }
        for good in [
            "a[href*=\"chat\"]",
            "div::before",
            "button[aria-label=\"Send, now\"]",
            "section > div.message:nth-child(2)",
        ] {
            validate_selector_syntax("send", good).unwrap();
        }
    }

    #[test]
    fn wave10_duplicate_error_slot_is_fatal() {
        let mut obs = healthy_obs("duckai");
        obs.iter_mut().find(|o| o.slot == "error").unwrap().visible_matches = Some(2);
        let health = evaluate_map_health("duckai", &obs).unwrap();
        assert!(!health.dispatch_allowed);
        assert!(health
            .issues
            .iter()
            .any(|i| i.slot == "error" && i.severity == MapIssueSeverity::Fatal));
    }

    #[test]
    fn wave10_tracker_streaks_do_not_cross_sites() {
        let mut tracker = MapHealthTracker::new(3);
        let mut bad_gemma = healthy_obs("gemma");
        bad_gemma
            .iter_mut()
            .find(|o| o.slot == "composer")
            .unwrap()
            .visible_matches = Some(2);
        for _ in 0..2 {
            assert_eq!(
                tracker.observe("gemma", &bad_gemma).unwrap().status,
                MapHealthStatus::TransientDrift
            );
        }
        // Same slot/kind on another site starts its own streak:
        // it must not complete Gemma's drift declaration.
        let mut bad_duck = healthy_obs("duckai");
        bad_duck
            .iter_mut()
            .find(|o| o.slot == "composer")
            .unwrap()
            .visible_matches = Some(2);
        let health = tracker.observe("duckai", &bad_duck).unwrap();
        assert_eq!(health.status, MapHealthStatus::TransientDrift);
        assert_eq!(tracker.streak("composer", "required-control-count"), 1);
        // Recovery on the new site resets cleanly.
        let health = tracker.observe("duckai", &healthy_obs("duckai")).unwrap();
        assert_eq!(health.status, MapHealthStatus::Healthy);
        assert!(health.dispatch_allowed);
    }
}

#[cfg(test)]
mod wave11_tests {
    use super::*;

    fn healthy_obs(site: &str) -> Vec<SlotObservation> {
        let map = builtin_selector_map(site).unwrap();
        selector_map_slots(&map)
            .into_iter()
            .filter(|(_, s)| s.is_some())
            .map(|(slot, _)| {
                SlotObservation::new(slot, Some(if slot == "assistant" { 2 } else { 1 }))
            })
            .collect()
    }

    #[test]
    fn wave11_implausible_counts_are_drift() {
        for (slot, count) in [("assistant", 5000usize), ("model_options", 900), ("composer", 100_001)] {
            let mut obs = healthy_obs("gemma");
            for o in obs.iter_mut() {
                if o.slot == slot {
                    o.visible_matches = Some(count);
                }
            }
            let health = evaluate_map_health("gemma", &obs).unwrap();
            assert!(!health.dispatch_allowed, "{slot}={count}");
            assert_eq!(health.status, MapHealthStatus::Drifted, "{slot}");
        }
        // Plausible long conversation / picker stays healthy.
        let mut obs = healthy_obs("gemma");
        for o in obs.iter_mut() {
            if o.slot == "assistant" {
                o.visible_matches = Some(300);
            }
            if o.slot == "model_options" {
                o.visible_matches = Some(40);
            }
        }
        assert!(evaluate_map_health("gemma", &obs).unwrap().dispatch_allowed);
    }

    #[test]
    fn wave11_observation_flood_and_long_slot_names_bounded() {
        let mut obs = healthy_obs("gemma");
        for i in 0..200 {
            obs.push(SlotObservation::new(&format!("foreign-{i}"), Some(1)));
        }
        obs.push(SlotObservation::new(&"x".repeat(5000), Some(1)));
        let health = evaluate_map_health("gemma", &obs).unwrap();
        assert!(!health.dispatch_allowed);
        assert!(health.issues.iter().any(|i| i.kind == "observation-flood"));
        assert!(health.issues.iter().all(|i| i.slot.chars().count() <= 64));
        assert!(health.issues.len() <= 80, "{}", health.issues.len());
    }

    #[test]
    fn wave11_tracker_streak_advances_once_per_observation() {
        // Duplicate observations of the same fatal slot in ONE poll
        // must not complete the persistence threshold by themselves.
        let mut tracker = MapHealthTracker::new(3);
        let mut obs = healthy_obs("gemma");
        for o in obs.iter_mut() {
            if o.slot == "composer" {
                o.visible_matches = Some(0);
            }
        }
        obs.push(SlotObservation::new("composer", Some(0)));
        obs.push(SlotObservation::new("composer", Some(0)));
        let health = tracker.observe("gemma", &obs).unwrap();
        assert_eq!(health.status, MapHealthStatus::TransientDrift);
        assert!(!health.dispatch_allowed);
        assert_eq!(tracker.streak("composer", "required-control-count"), 1);
    }

    #[test]
    fn wave11_credential_selector_never_reviewed() {
        for bad in [
            "input[type=\"password\"]",
            "input[type=password]",
            "input[autocomplete=\"current-password\"]",
        ] {
            assert!(validate_selector_syntax("composer", bad).is_err(), "{bad}");
        }
        let mut map = builtin_selector_map("gemma").unwrap();
        map.composer = "input[type=\"password\"]".to_string();
        assert!(validate_selector_map("gemma", &map).is_err());
    }

    #[test]
    fn wave13_credential_selector_evasions_and_drift_hygiene() {
        // Operator and CSS-escape spellings of a credential field.
        for bad in [
            "input[type*=pass]",
            "input[type~=password]",
            "input[name=password]",
            "input[type=\"pass\\77 ord\"]",
            "input[autocomplete=\"one-time-code\"]",
            "form:has(> input[type='PASSWORD'])",
        ] {
            assert!(validate_selector_syntax("composer", bad).is_err(), "{bad}");
        }
        // Ordinary reviewed shapes still pass.
        for ok in ["textarea[name=\"user-prompt\"]", "button[aria-label=\"Send\"]"] {
            assert!(validate_selector_syntax("composer", ok).is_ok(), "{ok}");
        }
        // Whitespace-variant duplicate selectors are one control.
        let mut map = builtin_selector_map("gemma").unwrap();
        map.composer = "div .prompt".to_string();
        map.send = "div  .prompt".to_string();
        assert!(validate_selector_map("gemma", &map).is_err());
        // Control characters in an untrusted slot name never reach
        // the issue list verbatim; dispatch still fails closed.
        let mut obs = healthy_obs("gemma");
        obs.push(SlotObservation::new("evil\nslot\rx", Some(1)));
        let health = evaluate_map_health("gemma", &obs).unwrap();
        assert!(!health.dispatch_allowed);
        assert!(health.issues.iter().all(|i| !i.slot.chars().any(|c| c.is_control())));
        // Drift then recovery through the tracker: transient fatal,
        // persistent fatal, clean poll resets to healthy dispatch.
        let mut tracker = MapHealthTracker::new(2);
        let mut drifted = healthy_obs("gemma");
        for o in drifted.iter_mut() {
            if o.slot == "composer" {
                o.visible_matches = Some(0);
            }
        }
        assert_eq!(tracker.observe("gemma", &drifted).unwrap().status,
            MapHealthStatus::TransientDrift);
        // Unknown poll neither advances nor resets the streak.
        let mut unknown = healthy_obs("gemma");
        for o in unknown.iter_mut() {
            if o.slot == "composer" {
                o.visible_matches = None;
            }
        }
        assert_eq!(tracker.observe("gemma", &unknown).unwrap().status,
            MapHealthStatus::Unknown);
        assert_eq!(tracker.observe("gemma", &drifted).unwrap().status,
            MapHealthStatus::Drifted);
        let recovered = tracker.observe("gemma", &healthy_obs("gemma")).unwrap();
        assert_eq!(recovered.status, MapHealthStatus::Healthy);
        assert!(recovered.dispatch_allowed);
        assert_eq!(tracker.streak("composer", "required-control-count"), 0);
    }
}

#[cfg(test)]
mod wave15_tests {
    use super::*;

    fn healthy_obs(site: &str) -> Vec<SlotObservation> {
        let map = builtin_selector_map(site).unwrap();
        selector_map_slots(&map)
            .into_iter()
            .filter(|(_, s)| s.is_some())
            .map(|(slot, _)| {
                SlotObservation::new(slot, Some(if slot == "assistant" { 2 } else { 1 }))
            })
            .collect()
    }

    #[test]
    fn wave15_drift_gate_only_healthy_allows() {
        let healthy = evaluate_map_health("gemma", &healthy_obs("gemma")).unwrap();
        assert_eq!(healthy.gate(true), DriftGate::Allow);
        assert_eq!(healthy.gate(false), DriftGate::Allow);
        // Unknown (unreadable slot): retry before the deadline,
        // refuse at it — never dispatch (the wave-15 hole).
        let mut obs = healthy_obs("gemma");
        obs.iter_mut().find(|o| o.slot == "send").unwrap().visible_matches = None;
        let unknown = evaluate_map_health("gemma", &obs).unwrap();
        assert_eq!(unknown.status, MapHealthStatus::Unknown);
        assert_eq!(unknown.gate(true), DriftGate::Retry);
        assert_eq!(unknown.gate(false), DriftGate::Refuse);
        // Transient drift via the tracker: same retry/refuse split;
        // persistent drift refuses even before the deadline.
        let mut tracker = MapHealthTracker::new(2);
        let mut bad = healthy_obs("duckai");
        bad.iter_mut().find(|o| o.slot == "composer").unwrap().visible_matches = Some(2);
        let transient = tracker.observe("duckai", &bad).unwrap();
        assert_eq!(transient.status, MapHealthStatus::TransientDrift);
        assert_eq!(transient.gate(true), DriftGate::Retry);
        assert_eq!(transient.gate(false), DriftGate::Refuse);
        let drifted = tracker.observe("duckai", &bad).unwrap();
        assert_eq!(drifted.status, MapHealthStatus::Drifted);
        assert_eq!(drifted.gate(true), DriftGate::Refuse);
        // Recovery through the gate: healthy again allows.
        let recovered = tracker.observe("duckai", &healthy_obs("duckai")).unwrap();
        assert_eq!(recovered.gate(false), DriftGate::Allow);
    }
}

#[cfg(test)]
mod wave16_tests {
    use super::*;

    #[test]
    fn wave16_credential_surface_selectors_refused() {
        for bad in [
            "input[type=\"hidden\"]",
            "input[type=email]",
            "input[type='tel']",
            "input[name=\"username\"]",
            "input[autocomplete=\"one-time-code\"]",
            ".totp-input",
            "input[name=\"passcode\"]",
        ] {
            assert!(
                validate_selector_syntax("composer", bad).is_err(),
                "{bad} must be refused"
            );
        }
        // Reviewed controls and candidate evidence stay valid.
        assert!(validate_selector_syntax("composer", "textarea").is_ok());
        assert!(validate_selector_syntax(
            "busy",
            ".stop_generating:not(.stop_generating-hidden)"
        )
        .is_ok());
        assert!(validate_candidate_maps().is_ok());
    }
}
