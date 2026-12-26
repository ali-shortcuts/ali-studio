//! Operator surface parity (wave 17): CLI command parsing, the MCP
//! tool catalogue, the offline doctor/status report, and bug-monitor
//! event sanitizing/summary.
//!
//! Mirrors MaxRouter `bin/opencode-multiverse-auth.mjs` (commands
//! `doctor`, `bugs [export]`, `connect`, `accounts …`, `inspect`,
//! `forget`), `src/browser/accounts-cli.mjs`,
//! `src/browser/connection-command.mjs`, `src/browser/mcp.mjs`
//! (seven `maxrouter_*` tools plus `multiverse_*` aliases),
//! `src/doctor.mjs`, and `src/browser/bug-monitor.mjs`.
//!
//! Everything here is pure/offline: parsing never launches a
//! browser, doctor never opens one, and bug events are allowlist-
//! only (stage/timing/code/counts — never prompt, reply, cookie,
//! credential, email, profile path, or account UUID). Execution of
//! a parsed command stays with the host lane that owns the one
//! browser; connect/inspect still require Ali's interactive
//! terminal and manual sign-in.

use crate::accounts::AccountStore;
use crate::drivers::{descriptor, descriptors, dispatch_gate, AccessKind, MappingStatus};
use crate::identity::KNOWN_SITE_IDS;
use serde::Serialize;
use std::collections::BTreeMap;

// --- CLI parsing ------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ConnectMode {
    Browser,
    Google,
    Cookies,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "command", rename_all = "kebab-case")]
pub enum CliCommand {
    Help,
    Doctor { json: bool },
    Bugs { export: bool, json: bool },
    Connect {
        site: String,
        mode: ConnectMode,
        /// Account slot 1..=5 or stable account UUID (host/MCP
        /// selector); never a label or email.
        account: Option<String>,
    },
    Accounts {
        action: String,
        site: Option<String>,
        slot: Option<u8>,
        label: Option<String>,
        disabled: bool,
        confirm: bool,
        profile_disposition: Option<String>,
        json: bool,
    },
    Inspect { site: String },
    ForgetProfile { site: String, profile_uuid: String },
    ForgetMappingProfile { site: String },
}

fn usage(detail: impl Into<String>) -> String {
    format!("USAGE_ERROR: {}", detail.into())
}

/// Bounded, control-free echo of untrusted input for error text:
/// a typed command/model must not inject log lines or unbounded
/// text into errors and monitor records.
fn safe_echo(value: &str) -> String {
    let cleaned: String = value
        .chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .take(80)
        .collect();
    if value.chars().count() > 80 {
        format!("{cleaned}...")
    } else {
        cleaned
    }
}

fn checked_site(value: Option<&str>) -> Result<String, String> {
    match value {
        Some(site) if KNOWN_SITE_IDS.contains(&site) => Ok(site.to_string()),
        _ => Err(usage(format!(
            "site must be one of: {}",
            KNOWN_SITE_IDS.join(", ")
        ))),
    }
}

fn checked_slot(value: Option<&str>) -> Result<u8, String> {
    match value {
        Some(s) if s.len() == 1 && ('1'..='5').contains(&s.chars().next().unwrap()) => {
            Ok(s.parse().unwrap())
        }
        _ => Err(usage("account slot must be 1-5 (see: maxrouter accounts list)")),
    }
}

fn is_uuid_v4(value: &str) -> bool {
    let parts: Vec<&str> = value.split('-').collect();
    parts.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| {
                part.len() == *len && part.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
            })
        && parts[2].starts_with('4')
        && matches!(parts[3].chars().next(), Some('8' | '9' | 'a' | 'b'))
}

/// Parse `connect` flags: one explicit mode, never a fallback
/// chain; duplicate/unknown flags refuse.
pub fn parse_connect_args(args: &[&str]) -> Result<(ConnectMode, Option<String>), String> {
    let mut mode = ConnectMode::Browser;
    let mut mode_seen = false;
    let mut account: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i] {
            "--google" | "--cookies" => {
                if mode_seen {
                    return Err(usage("connect takes one of --google / --cookies"));
                }
                mode_seen = true;
                mode = if args[i] == "--google" {
                    ConnectMode::Google
                } else {
                    ConnectMode::Cookies
                };
            }
            "--account" => {
                if account.is_some() || i + 1 >= args.len() {
                    return Err(usage("connect --account needs one slot or account id"));
                }
                let value = args[i + 1];
                let slot_ok = value.len() == 1 && ('1'..='5').contains(&value.chars().next().unwrap());
                if !slot_ok && !is_uuid_v4(value) {
                    return Err(usage("connect --account must be a slot 1-5 or account id"));
                }
                account = Some(value.to_string());
                i += 1;
            }
            _ => return Err(usage("unknown connect flag")),
        }
        i += 1;
    }
    Ok((mode, account))
}

fn parse_accounts_args(args: &[&str]) -> Result<CliCommand, String> {
    let Some((action, rest)) = args.split_first() else {
        return Err(usage("accounts needs a subcommand: list|add|rename|enable|disable|set-active|remove"));
    };
    let (rest, json) = match rest.split_last() {
        Some((last, head)) if *last == "--json" => (head, true),
        _ => (rest, false),
    };
    if rest.contains(&"--json") {
        return Err(usage("--json goes last"));
    }
    let base = |action: &str| CliCommand::Accounts {
        action: action.to_string(),
        site: None,
        slot: None,
        label: None,
        disabled: false,
        confirm: false,
        profile_disposition: None,
        json,
    };
    match *action {
        "list" => {
            if rest.len() > 1 {
                return Err(usage("accounts list takes at most one site"));
            }
            let mut cmd = base("list");
            if let CliCommand::Accounts { site, .. } = &mut cmd {
                *site = rest.first().map(|s| checked_site(Some(s))).transpose()?;
            }
            Ok(cmd)
        }
        "add" => {
            let site = checked_site(rest.first().copied())?;
            let mut label = None;
            let mut disabled = false;
            let flags = &rest[1..];
            let mut i = 0;
            while i < flags.len() {
                match flags[i] {
                    // A label value that looks like a flag means
                    // the value was forgotten; never swallow the
                    // next flag as the label.
                    "--label"
                        if label.is_none()
                            && i + 1 < flags.len()
                            && !flags[i + 1].starts_with("--") =>
                    {
                        label = Some(flags[i + 1].to_string());
                        i += 1;
                    }
                    "--disabled" if !disabled => disabled = true,
                    _ => return Err(usage("accounts add accepts --label <label> and --disabled")),
                }
                i += 1;
            }
            Ok(CliCommand::Accounts {
                action: "add".into(),
                site: Some(site),
                slot: None,
                label,
                disabled,
                confirm: false,
                profile_disposition: None,
                json,
            })
        }
        "rename" => {
            let site = checked_site(rest.first().copied())?;
            let slot = checked_slot(rest.get(1).copied())?;
            let label_parts = &rest[2.min(rest.len())..];
            if label_parts.is_empty() || label_parts.iter().any(|p| p.starts_with("--")) {
                return Err(usage("accounts rename needs a label"));
            }
            Ok(CliCommand::Accounts {
                action: "rename".into(),
                site: Some(site),
                slot: Some(slot),
                label: Some(label_parts.join(" ")),
                disabled: false,
                confirm: false,
                profile_disposition: None,
                json,
            })
        }
        "enable" | "disable" | "set-active" => {
            if rest.len() != 2 {
                return Err(usage(format!("accounts {action} needs <site-id> <slot>")));
            }
            Ok(CliCommand::Accounts {
                action: action.to_string(),
                site: Some(checked_site(Some(rest[0]))?),
                slot: Some(checked_slot(Some(rest[1]))?),
                label: None,
                disabled: false,
                confirm: false,
                profile_disposition: None,
                json,
            })
        }
        "remove" => {
            let site = checked_site(rest.first().copied())?;
            let slot = checked_slot(rest.get(1).copied())?;
            let flags = &rest[2.min(rest.len())..];
            // Duplicated destructive flags are a malformed
            // command, not emphasis.
            for flag in ["--confirm", "--keep-profile", "--delete-profile"] {
                if flags.iter().filter(|f| **f == flag).count() > 1 {
                    return Err(usage(format!("accounts remove takes {flag} once")));
                }
            }
            let confirm = flags.contains(&"--confirm");
            let keep = flags.contains(&"--keep-profile");
            let delete = flags.contains(&"--delete-profile");
            if flags
                .iter()
                .any(|f| !matches!(*f, "--confirm" | "--keep-profile" | "--delete-profile"))
                || keep == delete
            {
                return Err(usage(
                    "accounts remove needs exactly one of --keep-profile / --delete-profile",
                ));
            }
            if !confirm {
                return Err(usage("accounts remove needs --confirm"));
            }
            Ok(CliCommand::Accounts {
                action: "remove".into(),
                site: Some(site),
                slot: Some(slot),
                label: None,
                disabled: false,
                confirm,
                profile_disposition: Some(if delete { "delete" } else { "retain" }.into()),
                json,
            })
        }
        other => Err(usage(format!(
            "unknown accounts subcommand: {}",
            safe_echo(other)
        ))),
    }
}

/// Parse the whole MaxRouter CLI surface. Unknown or malformed
/// commands refuse; nothing here executes.
pub fn parse_cli(args: &[&str]) -> Result<CliCommand, String> {
    let Some((command, rest)) = args.split_first() else {
        return Ok(CliCommand::Help);
    };
    match *command {
        "help" | "--help" | "-h" if rest.is_empty() => Ok(CliCommand::Help),
        "doctor" => match rest {
            [] => Ok(CliCommand::Doctor { json: false }),
            ["--json"] => Ok(CliCommand::Doctor { json: true }),
            _ => Err(usage("doctor takes only [--json]")),
        },
        "bugs" => match rest {
            [] => Ok(CliCommand::Bugs { export: false, json: false }),
            ["--json"] => Ok(CliCommand::Bugs { export: false, json: true }),
            ["export"] => Ok(CliCommand::Bugs { export: true, json: false }),
            ["export", "--json"] => Ok(CliCommand::Bugs { export: true, json: true }),
            _ => Err(usage("bugs takes [export] [--json]")),
        },
        "connect" => {
            let site = checked_site(rest.first().copied())?;
            let (mode, account) = parse_connect_args(&rest[1..])?;
            Ok(CliCommand::Connect { site, mode, account })
        }
        "accounts" => parse_accounts_args(rest),
        "inspect" => {
            if rest.len() != 1 {
                return Err(usage("inspect needs exactly one site-id"));
            }
            Ok(CliCommand::Inspect { site: checked_site(Some(rest[0]))? })
        }
        "forget" => {
            let site = checked_site(rest.first().copied())?;
            match &rest[1..] {
                ["--mapping-profile", "--confirm"] => {
                    Ok(CliCommand::ForgetMappingProfile { site })
                }
                [uuid, "--confirm"] if is_uuid_v4(uuid) => Ok(CliCommand::ForgetProfile {
                    site,
                    profile_uuid: uuid.to_string(),
                }),
                _ => Err(usage(
                    "forget needs <site-id> <profile-uuid> --confirm or \
                     <site-id> --mapping-profile --confirm",
                )),
            }
        }
        other => Err(usage(format!(
            "unknown or malformed command: {}",
            safe_echo(other)
        ))),
    }
}

// --- MCP tool catalogue ------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct McpTool {
    pub name: &'static str,
    pub required: &'static [&'static str],
    pub read_only: bool,
    pub destructive: bool,
    pub open_world: bool,
}

/// The seven primary tools; `multiverse_*` aliases carry identical
/// schemas. The server itself executes no local tool.
pub const MCP_TOOLS: [McpTool; 7] = [
    McpTool { name: "maxrouter_sites", required: &[], read_only: true, destructive: false, open_world: false },
    McpTool { name: "maxrouter_models", required: &["site"], read_only: false, destructive: false, open_world: true },
    McpTool { name: "maxrouter_chat", required: &["site", "model", "conversationId", "agent", "messages"], read_only: false, destructive: false, open_world: true },
    McpTool { name: "maxrouter_close_conversation", required: &["site", "conversationId", "agent"], read_only: false, destructive: false, open_world: false },
    McpTool { name: "maxrouter_model_test", required: &["site", "model", "auth"], read_only: false, destructive: false, open_world: true },
    McpTool { name: "maxrouter_accounts", required: &["action"], read_only: false, destructive: true, open_world: false },
    McpTool { name: "maxrouter_status", required: &["site"], read_only: true, destructive: false, open_world: false },
];

/// Resolve a primary or legacy alias name to the primary tool.
pub fn resolve_mcp_tool(name: &str) -> Option<&'static McpTool> {
    let primary = match name.strip_prefix("multiverse_") {
        Some(rest) => format!("maxrouter_{rest}"),
        None => name.to_string(),
    };
    MCP_TOOLS.iter().find(|tool| tool.name == primary)
}

// --- Offline doctor / status -------------------------------------------

fn next_step(site_id: &str) -> &'static str {
    match site_id {
        "duckai" | "gemma" => {
            "guest: open the site's one tab in the already-open browser and run one live turn"
        }
        "deepseek" | "arena" => {
            "Ali signs in manually in the one browser, then locators are validated live before any dispatch"
        }
        "g4f" | "t3-chat" => {
            "reviewed mapping still missing; human handles any first-visit dialog, then mapping is re-observed"
        }
        "askai" | "infinall" => {
            "owner gate decision first (signup/trial/Terms); nothing is created or accepted automatically"
        }
        _ => "unknown site",
    }
}

/// Offline doctor report: per-site map/access/dispatchability with
/// precise fail-closed codes, redacted account slots, and the exact
/// next step. Opens no browser; `live_verified` is false for every
/// site and mapping presence is not live acceptance.
pub fn doctor_report(
    config_error: Option<&str>,
    accounts: Option<&AccountStore>,
    bug_summary: Option<&BugSummary>,
) -> serde_json::Value {
    let sites: Vec<serde_json::Value> = descriptors()
        .iter()
        .map(|d| {
            let gate = dispatch_gate(d.id, false);
            let account_rows: Vec<serde_json::Value> = accounts
                .and_then(|store| store.accounts(d.id).ok())
                .map(|slots| {
                    slots
                        .iter()
                        .map(|slot| {
                            serde_json::json!({
                                "slot": slot.slot,
                                "label": slot.label,
                                "enabled": slot.enabled,
                                "active": accounts
                                    .and_then(|s| s.active_account(d.id).ok().flatten())
                                    .is_some_and(|a| a.slot == slot.slot),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            serde_json::json!({
                "site": d.id,
                "label": d.label,
                "url": d.documented_url,
                "access": match d.access {
                    AccessKind::Guest => "guest",
                    AccessKind::LoginGated => "login-gated",
                    AccessKind::OwnerDecisionGate => "owner-decision-gate",
                },
                "mapped": d.status == MappingStatus::Mapped,
                "dispatchable": gate.is_ok(),
                "fail_closed": gate.as_ref().err().map(|r| serde_json::json!({
                    "code": r.code, "reason": r.reason,
                    "human_action": r.human_action, "not_dispatched": true,
                })),
                "live_verified": false,
                "accounts": account_rows,
                "next_step": next_step(d.id),
            })
        })
        .collect();
    let dispatchable = sites.iter().filter(|s| s["dispatchable"] == true).count();
    serde_json::json!({
        "ok": config_error.is_none(),
        "transport": "browser-ui-only",
        "one_browser": true,
        "checks": [
            {"id": "config", "ok": config_error.is_none(),
             "code": config_error},
            {"id": "sites", "ok": true,
             "dispatchable_guest": dispatchable, "total": sites.len(),
             "note": "fail-closed sites are named, never guessed; mapping is not live acceptance"},
        ],
        "sites": sites,
        "guest_models": guest_model_routes(),
        "command_discovery": website_command_discovery(),
        "bug_monitor": bug_summary.map(|s| s.to_json()),
    })
}

/// One site's status row (MCP `maxrouter_status` offline shape).
pub fn site_status(site_id: &str) -> Option<serde_json::Value> {
    let d = descriptor(site_id)?;
    let gate = dispatch_gate(d.id, false);
    Some(serde_json::json!({
        "site": d.id,
        "model_id": format!("website:{}", d.id),
        "guest_route": resolve_guest_model_route(d.id).ok(),
        "dispatchable": gate.is_ok(),
        "fail_closed_code": gate.as_ref().err().map(|r| r.code),
        "live_verified": false,
        "capabilities": {
            "text_only": true, "native_tools": false,
            "native_streaming": false,
            "tool_bridge": "text-marker-sequential",
            "tool_call": false,
        },
        "next_step": next_step(d.id),
    }))
}

// --- Guest model routing / command discoverability (wave 21) -----------
//
// Live audit finding: `chat --model=website:duckai` returned
// model_not_found and no help surface named a path to guest chat,
// even though the gateway model ids and dispatch gate already
// existed in this crate. This section is the single routing /
// discoverability API the unified binary wires into `models`,
// `chat --model=website:<site>` and top-level help: resolving a
// model id here either yields the guest route or a structured
// refusal naming the exact fail-closed reason — never a bare
// model_not_found for a known site.

/// Browser requirement shared by every guest route. One browser,
/// one tab per site, session preserved; never a second browser.
pub const GUEST_BROWSER_REQUIREMENT: &str =
    "the one already-open (or dedicated-profile) browser reachable over \
     loopback CDP at 127.0.0.1:9222; if it is not running, launch that \
     one browser once with --remote-debugging-port=9222 \
     --remote-debugging-address=127.0.0.1 and a persistent profile — \
     never start a second browser or profile";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GuestModelRoute {
    /// Advertised model id, e.g. `website:duckai`.
    pub model_id: String,
    pub site: &'static str,
    pub display_name: String,
    pub url: &'static str,
    pub access: &'static str,
    pub dispatchable: bool,
    /// False until a live guest turn is proven in the real host.
    pub live_verified: bool,
    /// Exact chat command for this model (unified wiring: route
    /// `--model` through [`resolve_guest_model_route`]).
    pub chat_command: String,
    /// Equivalent existing site command.
    pub site_command: String,
    pub browser_requirement: &'static str,
    pub next_step: &'static str,
}

fn guest_route(site_id: &'static str) -> GuestModelRoute {
    let d = descriptor(site_id).expect("guest route site is reviewed");
    GuestModelRoute {
        model_id: format!("website:{site_id}"),
        site: site_id,
        display_name: crate::model_display::display_name(site_id, None, None),
        url: d.documented_url,
        access: "guest",
        dispatchable: dispatch_gate(site_id, false).is_ok(),
        live_verified: false,
        chat_command: format!("unified chat --model=website:{site_id} \"<prompt>\""),
        site_command: format!("unified chat --site={site_id} \"<prompt>\""),
        browser_requirement: GUEST_BROWSER_REQUIREMENT,
        next_step: next_step(site_id),
    }
}

/// Every dispatchable mapped guest model route (duckai, gemma).
/// Login-gated/unmapped sites are never advertised as routable;
/// resolving one returns its fail-closed refusal instead.
pub fn guest_model_routes() -> Vec<GuestModelRoute> {
    descriptors()
        .iter()
        .filter(|d| d.access == AccessKind::Guest && dispatch_gate(d.id, false).is_ok())
        .map(|d| guest_route(d.id))
        .collect()
}

/// Structured refusal for a model id that is not a dispatchable
/// guest route. `known_site` distinguishes "known but fail-closed"
/// (login-gated/unmapped, exact code + human action) from a truly
/// unknown id, so callers never collapse both into model_not_found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelRouteRefusal {
    pub code: String,
    pub model: String,
    pub known_site: Option<&'static str>,
    pub reason: String,
    pub human_action: Option<&'static str>,
    pub not_dispatched: bool,
    /// Guest model ids that do route, for the error message.
    pub try_models: Vec<String>,
}

impl std::fmt::Display for ModelRouteRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} — {}", self.code, self.model, self.reason)?;
        if let Some(action) = self.human_action {
            write!(f, " (human action: {action})")?;
        }
        write!(f, "; guest models that route: {}", self.try_models.join(", "))
    }
}
impl std::error::Error for ModelRouteRefusal {}

/// Normalize a user-typed model/site reference to a site id:
/// `website:duckai`, bare `duckai`, case/space-insensitive, plus
/// the obvious host aliases (`duck.ai`, `t3`). Unknown -> None.
pub fn normalize_site_reference(model: &str) -> Option<&'static str> {
    let lowered = model.trim().to_ascii_lowercase();
    let candidate = lowered.strip_prefix("website:").unwrap_or(&lowered).trim();
    let aliased = match candidate {
        "duck.ai" | "duckduckgo" | "duck" => "duckai",
        "gemmaai" | "gemma.ai" | "gemmaai.online" => "gemma",
        "t3" => "t3-chat",
        "askai.free" => "askai",
        other => other,
    };
    KNOWN_SITE_IDS.iter().copied().find(|id| *id == aliased)
}

/// Resolve a model id to its guest route, or refuse with the exact
/// reason. This is the routing decision `chat --model=...` and the
/// gateway model list must share.
pub fn resolve_guest_model_route(model: &str) -> Result<GuestModelRoute, ModelRouteRefusal> {
    let try_models: Vec<String> =
        guest_model_routes().iter().map(|r| r.model_id.clone()).collect();
    let Some(site) = normalize_site_reference(model) else {
        return Err(ModelRouteRefusal {
            code: "UNKNOWN_WEBSITE_MODEL".to_string(),
            model: safe_echo(model.trim()),
            known_site: None,
            reason: format!(
                "not a website model id; known sites: {}",
                KNOWN_SITE_IDS.join(", ")
            ),
            human_action: None,
            not_dispatched: true,
            try_models,
        });
    };
    match dispatch_gate(site, false) {
        Ok(_) => Ok(guest_route(site)),
        Err(refusal) => Err(ModelRouteRefusal {
            code: refusal.code.to_string(),
            model: format!("website:{site}"),
            known_site: Some(site),
            reason: refusal.reason,
            human_action: refusal.human_action,
            not_dispatched: true,
            try_models,
        }),
    }
}

/// Command discoverability catalogue: every command that reaches a
/// guest model, labelled `existing` (works in the shipped binary /
/// this crate today) or `unified-wiring-needed` (the exact wiring
/// the unified lane still owes, so help never advertises a dead
/// command as working).
pub fn website_command_discovery() -> serde_json::Value {
    let routes = guest_model_routes();
    serde_json::json!({
        "guest_models": routes,
        "guest_model_ids": routes.iter().map(|r| r.model_id.clone()).collect::<Vec<_>>(),
        "browser_requirement": GUEST_BROWSER_REQUIREMENT,
        "live_verified": false,
        "commands": [
            {"command": "unified sites", "purpose": "list website sites with mapped/fail-closed state", "wiring": "existing"},
            {"command": "unified chat --site=duckai \"<prompt>\"", "purpose": "one guest chat turn (duckai or gemma)", "wiring": "existing"},
            {"command": "unified repl  (/models, /model website:duckai)", "purpose": "interactive chat; website models listed with dispatchability", "wiring": "existing"},
            {"command": "website_chat / website_sites (MCP)", "purpose": "agent tool surface for guest chat and site state", "wiring": "existing"},
            {"command": "website-chat models", "purpose": "this crate's guest route + command catalogue as JSON", "wiring": "existing"},
            {"command": "website-chat website:duckai \"<prompt>\"", "purpose": "this crate's one-turn guest CLI (model id or site id)", "wiring": "existing"},
            {"command": "unified models", "purpose": "must include website:duckai and website:gemma guest rows from guest_model_routes()", "wiring": "unified-wiring-needed"},
            {"command": "unified chat --model=website:duckai \"<prompt>\"", "purpose": "must route via resolve_guest_model_route() instead of gateway model_not_found; known fail-closed sites refuse with their code/reason", "wiring": "unified-wiring-needed"},
            {"command": "unified --help", "purpose": "must name the guest model ids and the one-browser requirement", "wiring": "unified-wiring-needed"},
        ],
        "note": "guest routes are dispatchable by reviewed map only; live_verified stays false until a live guest turn is proven in the real host browser",
    })
}

/// Human help lines for guest models, for `--help` surfaces.
pub fn website_discovery_help() -> String {
    let mut out = String::from("Website guest models (no account, reviewed map):\n");
    for route in guest_model_routes() {
        out.push_str(&format!(
            "  {}  {} — {}\n      {}\n",
            route.model_id, route.display_name, route.url, route.chat_command
        ));
    }
    out.push_str(&format!("Browser: {GUEST_BROWSER_REQUIREMENT}.\n"));
    out.push_str(
        "Login-gated/unmapped sites fail closed with their exact reason; \
         run `unified sites` for the full list.\n",
    );
    out
}

// --- Bug monitor sanitize / summary -------------------------------------

pub const BUG_MONITOR_SCHEMA_VERSION: u32 = 1;
pub const BUG_MONITOR_MAX_EVENTS: usize = 2000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BugEvent {
    pub site: Option<String>,
    pub operation: String,
    pub outcome: String,
    pub code: Option<String>,
    pub duration_ms: Option<i64>,
}

fn safe_token(value: Option<&serde_json::Value>, max: usize) -> Option<String> {
    let text = value?.as_str()?;
    if text.is_empty()
        || text.len() > max
        || !text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return None;
    }
    Some(text.to_string())
}

/// Allowlist-only sanitizing: only site/operation/outcome/code/
/// duration survive. Prompt, reply, cookie, credential, email,
/// path, and any other field are dropped, never echoed.
pub fn sanitize_bug_event(raw: &serde_json::Value) -> Option<BugEvent> {
    let obj = raw.as_object()?;
    let operation = safe_token(obj.get("operation"), 64)?;
    let outcome = match obj.get("outcome").and_then(|v| v.as_str()) {
        Some(o @ ("success" | "failure" | "blocked" | "uncertain")) => o.to_string(),
        _ => return None,
    };
    let site = safe_token(obj.get("site"), 32)
        .filter(|s| KNOWN_SITE_IDS.contains(&s.as_str()));
    let code = safe_token(obj.get("code"), 64).filter(|c| {
        c.bytes().next().is_some_and(|b| b.is_ascii_uppercase())
            && c.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    });
    let duration_ms = obj
        .get("durationMs")
        .and_then(|v| v.as_i64())
        .filter(|d| (0..=3_600_000).contains(d));
    Some(BugEvent { site, operation, outcome, code, duration_ms })
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BugSummary {
    pub version: u32,
    pub events: usize,
    pub failures: usize,
    pub successes: usize,
    pub corrupt_lines: usize,
    pub by_site: BTreeMap<String, usize>,
    pub by_operation: BTreeMap<String, usize>,
    pub by_error_code: BTreeMap<String, usize>,
    /// Input had more lines than the bound: counts cover only
    /// the first `BUG_MONITOR_MAX_EVENTS` lines, never silently.
    pub truncated: bool,
}

impl BugSummary {
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::json!({
            "version": self.version,
            "totals": {
                "events": self.events, "failures": self.failures,
                "successes": self.successes,
                "corrupt_lines": self.corrupt_lines,
                "truncated": self.truncated,
            },
            "by_site": self.by_site,
            "by_operation": self.by_operation,
            "by_error_code": self.by_error_code,
        })
    }
}

/// Summarize a bug-monitor JSONL text. Corrupt lines are counted,
/// never trusted; input is bounded.
pub fn summarize_bug_jsonl(text: &str) -> BugSummary {
    let mut summary = BugSummary {
        version: BUG_MONITOR_SCHEMA_VERSION,
        ..Default::default()
    };
    let mut lines = text.lines();
    for line in lines.by_ref().take(BUG_MONITOR_MAX_EVENTS) {
        if line.trim().is_empty() {
            continue;
        }
        let parsed: Result<serde_json::Value, _> = serde_json::from_str(line);
        let Some(event) = parsed.ok().and_then(|v| sanitize_bug_event(&v)) else {
            summary.corrupt_lines += 1;
            continue;
        };
        summary.events += 1;
        match event.outcome.as_str() {
            "failure" | "blocked" | "uncertain" => summary.failures += 1,
            "success" => summary.successes += 1,
            _ => {}
        }
        if let Some(site) = &event.site {
            *summary.by_site.entry(site.clone()).or_default() += 1;
        }
        *summary.by_operation.entry(event.operation.clone()).or_default() += 1;
        if let Some(code) = &event.code {
            *summary.by_error_code.entry(code.clone()).or_default() += 1;
        }
    }
    // Anything beyond the bound is reported, not silently dropped.
    summary.truncated = lines.next().is_some();
    summary
}

#[cfg(test)]
mod wave17_tests {
    use super::*;

    #[test]
    fn wave17_cli_surface_exact() {
        assert_eq!(parse_cli(&["doctor", "--json"]).unwrap(), CliCommand::Doctor { json: true });
        assert_eq!(
            parse_cli(&["bugs", "export"]).unwrap(),
            CliCommand::Bugs { export: true, json: false }
        );
        match parse_cli(&["connect", "arena", "--google", "--account", "2"]).unwrap() {
            CliCommand::Connect { site, mode, account } => {
                assert_eq!(site, "arena");
                assert_eq!(mode, ConnectMode::Google);
                assert_eq!(account.as_deref(), Some("2"));
            }
            other => panic!("{other:?}"),
        }
        // One explicit mode, known sites, confirm+disposition.
        assert!(parse_cli(&["connect", "arena", "--google", "--cookies"]).is_err());
        assert!(parse_cli(&["connect", "nope"]).is_err());
        assert!(parse_cli(&["accounts", "remove", "gemma", "2", "--keep-profile"]).is_err());
        assert!(parse_cli(&[
            "accounts", "remove", "gemma", "2", "--confirm", "--delete-profile"
        ])
        .is_ok());
        assert!(parse_cli(&["forget", "gemma", "--mapping-profile", "--confirm"]).is_ok());
        assert!(parse_cli(&["forget", "gemma", "--mapping-profile"]).is_err());
        assert!(parse_cli(&["inspect", "duckai"]).is_ok());
        assert!(parse_cli(&["doctor", "--yaml"]).is_err());
        assert!(parse_cli(&["chat", "gemma"]).is_err());
    }

    #[test]
    fn wave17_mcp_catalogue_and_aliases() {
        assert_eq!(MCP_TOOLS.len(), 7);
        assert_eq!(resolve_mcp_tool("maxrouter_chat").unwrap().name, "maxrouter_chat");
        assert_eq!(
            resolve_mcp_tool("multiverse_chat").unwrap().name,
            "maxrouter_chat"
        );
        assert!(resolve_mcp_tool("maxrouter_shell").is_none());
        assert!(resolve_mcp_tool("multiverse_accounts").unwrap().destructive);
    }

    #[test]
    fn wave17_doctor_offline_honest() {
        let report = doctor_report(None, None, None);
        assert_eq!(report["ok"], true);
        assert_eq!(report["transport"], "browser-ui-only");
        let sites = report["sites"].as_array().unwrap();
        assert_eq!(sites.len(), 8);
        assert!(sites.iter().all(|s| s["live_verified"] == false));
        let dispatchable: Vec<&str> = sites
            .iter()
            .filter(|s| s["dispatchable"] == true)
            .map(|s| s["site"].as_str().unwrap())
            .collect();
        assert_eq!(dispatchable, ["duckai", "gemma"]);
        assert!(doctor_report(Some("BROWSER_CONFIG_INVALID_JSON"), None, None)["ok"] == false);
        assert_eq!(site_status("arena").unwrap()["capabilities"]["tool_call"], false);
        assert!(site_status("nope").is_none());
    }

    #[test]
    fn wave21_guest_model_routing_and_discoverability() {
        let routes = guest_model_routes();
        let ids: Vec<&str> = routes.iter().map(|r| r.model_id.as_str()).collect();
        assert_eq!(ids, ["website:duckai", "website:gemma"]);
        assert!(routes.iter().all(|r| r.dispatchable && !r.live_verified));
        assert!(routes[0].chat_command.contains("--model=website:duckai"));
        assert!(routes[0].browser_requirement.contains("never start a second browser"));

        // Model id, bare site, case and host alias all route.
        for reference in ["website:duckai", "duckai", " Website:DuckAI ", "duck.ai"] {
            assert_eq!(resolve_guest_model_route(reference).unwrap().site, "duckai", "{reference}");
        }
        assert_eq!(resolve_guest_model_route("website:gemma").unwrap().site, "gemma");

        // Known but fail-closed: exact code, not model_not_found.
        let deepseek = resolve_guest_model_route("website:deepseek").unwrap_err();
        assert_eq!(deepseek.code, "LOGIN_GATED_MANUAL_SIGNIN_REQUIRED");
        assert_eq!(deepseek.known_site, Some("deepseek"));
        assert!(deepseek.not_dispatched);
        assert!(deepseek.to_string().contains("website:duckai"));
        let arena = resolve_guest_model_route("website:arena").unwrap_err();
        assert_eq!(arena.code, "BROWSER_MAPPING_REQUIRED");

        // Truly unknown stays distinct and names the known sites.
        let unknown = resolve_guest_model_route("website:nope").unwrap_err();
        assert_eq!(unknown.code, "UNKNOWN_WEBSITE_MODEL");
        assert_eq!(unknown.known_site, None);
        assert!(unknown.reason.contains("duckai"));

        // Discovery catalogue labels wiring honestly.
        let discovery = website_command_discovery();
        assert_eq!(discovery["guest_model_ids"][0], "website:duckai");
        let commands = discovery["commands"].as_array().unwrap();
        assert!(commands.iter().any(|c| c["wiring"] == "existing"
            && c["command"].as_str().unwrap().contains("--site=duckai")));
        assert!(commands.iter().any(|c| c["wiring"] == "unified-wiring-needed"
            && c["command"].as_str().unwrap().contains("--model=website:duckai")));
        let help = website_discovery_help();
        assert!(help.contains("website:duckai") && help.contains("website:gemma"));
        assert!(help.contains("127.0.0.1:9222"));

        // Doctor/status surfaces carry the routes too.
        let report = doctor_report(None, None, None);
        assert_eq!(report["guest_models"].as_array().unwrap().len(), 2);
        assert_eq!(site_status("gemma").unwrap()["model_id"], "website:gemma");
        assert!(site_status("gemma").unwrap()["guest_route"].is_object());
        assert!(site_status("arena").unwrap()["guest_route"].is_null());
    }

    #[test]
    fn wave17_bug_events_allowlist_only() {
        let raw = serde_json::json!({
            "site": "duckai", "operation": "chat", "outcome": "failure",
            "code": "BROWSER_HTTP_418", "durationMs": 1200,
            "prompt": "secret prompt", "cookie": "session=abc",
            "email": "owner@example.invalid"
        });
        let event = sanitize_bug_event(&raw).unwrap();
        let text = serde_json::to_string(&event).unwrap();
        assert!(!text.contains("secret") && !text.contains("cookie") && !text.contains('@'));
        let summary = summarize_bug_jsonl(
            "{\"site\":\"duckai\",\"operation\":\"chat\",\"outcome\":\"failure\",\"code\":\"BROWSER_HTTP_418\"}\n\
             not json\n\
             {\"site\":\"gemma\",\"operation\":\"chat\",\"outcome\":\"success\"}\n",
        );
        assert_eq!(summary.events, 2);
        assert_eq!(summary.failures, 1);
        assert_eq!(summary.corrupt_lines, 1);
        assert_eq!(summary.by_error_code["BROWSER_HTTP_418"], 1);
    }
}
