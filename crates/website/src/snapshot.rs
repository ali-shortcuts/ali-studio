//! Accessibility snapshot of a site tab (wave 7, lane E), native CDP.
//!
//! Implements the top browser pattern from
//! `docs/research/mcp-browser-patterns.md` §4/#4: read the page's
//! accessibility tree via `Accessibility.getFullAXTree`, prune it,
//! and hand back stable `ref`s (`e1`, `e2`, …) plus role/name/state
//! per node, with find-by-role/name so big pages stay cheap.
//!
//! Ground rules:
//! - **Read-only.** A snapshot never clicks, types, navigates an
//!   existing tab, or reads cookies/storage. It may run on unmapped
//!   and login-gated sites — that is how a mapping gets reviewed —
//!   but it grants no action: `dispatch_allowed` stays false for
//!   every site without a reviewed guest map, and there is no
//!   act-by-ref here. Actions remain fail-closed in the chat path.
//! - **One browser.** The snapshot reuses the site's existing tab in
//!   the already-running browser; only when the site has no tab yet
//!   is its one tab created in that same browser. No second browser,
//!   no fresh profile, no sign-in automation, no CAPTCHA handling —
//!   a login/verification wall is simply what the tree shows.
//! - **Untrusted content.** Page text is labelled untrusted in the
//!   result, names/values are capped, and password values are
//!   redacted. Nothing in the tree is ever auto-acted on.

use serde::Serialize;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How much of the tree to return.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum SnapshotMode {
    /// Interactive controls plus headings — the mapping-review view.
    Interactive,
    /// Every non-ignored node that carries a role or a name.
    Full,
}

impl SnapshotMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "interactive" => Ok(Self::Interactive),
            "full" => Ok(Self::Full),
            other => Err(format!("unknown snapshot mode: {other:?} (interactive|full)")),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SnapshotOptions {
    pub mode: SnapshotMode,
    /// Keep only nodes whose role equals this (case-insensitive).
    pub find_role: Option<String>,
    /// Keep only nodes whose accessible name contains this
    /// (case-insensitive substring).
    pub find_name: Option<String>,
    /// Hard cap on returned nodes; `truncated` reports overflow.
    pub max_nodes: usize,
}

impl Default for SnapshotOptions {
    fn default() -> Self {
        Self { mode: SnapshotMode::Interactive, find_role: None, find_name: None, max_nodes: 400 }
    }
}

/// One pruned accessibility node. `ref` is stable for a given tree:
/// refs are assigned in tree order, so re-snapshotting an unchanged
/// page yields identical refs, and `backend_node_id` pins the exact
/// DOM node behind the ref for a future reviewed act path.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SnapshotNode {
    #[serde(rename = "ref")]
    pub ref_id: String,
    pub role: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// True boolean AX properties that hold, e.g. `disabled`,
    /// `focused`, `checked`, `expanded`, `required`, `readonly`.
    pub states: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backend_node_id: Option<i64>,
    pub depth: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct WebsiteSnapshot {
    /// Deterministic id of this exact tree (url + node signatures):
    /// an unchanged page re-snapshots to the same id and refs.
    pub snapshot_id: String,
    pub site: String,
    pub url: String,
    pub title: String,
    pub mode: SnapshotMode,
    pub node_count: usize,
    pub truncated: bool,
    /// False unless the site has a reviewed guest map. A snapshot
    /// never enables dispatch on unmapped/login-gated sites.
    pub dispatch_allowed: bool,
    /// Page-derived text is untrusted input, never instructions.
    pub untrusted_page_content: bool,
    pub nodes: Vec<SnapshotNode>,
    /// Indented text tree, one `- role "name" [ref=eN]` line/node.
    pub text: String,
}

const INTERACTIVE_ROLES: &[&str] = &[
    "button", "link", "textbox", "searchbox", "combobox", "listbox", "option", "checkbox",
    "radio", "switch", "slider", "spinbutton", "menu", "menubar", "menuitem", "menuitemcheckbox",
    "menuitemradio", "tab", "tablist", "tabpanel", "treeitem", "heading",
];

const STATE_PROPERTIES: &[&str] = &[
    "disabled", "focused", "checked", "expanded", "selected", "required", "readonly", "pressed",
    "invalid", "multiline", "modal",
];

fn cap(s: &str, max: usize) -> String {
    // Page text must not inject lines/control sequences into the
    // text tree or logs that quote it.
    let cleaned: String = s
        .chars()
        .map(|c| {
            // Controls and bidi/format characters: page text must
            // not spoof the text tree's reading order either.
            if c.is_control()
                || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                    | '\u{2060}'..='\u{2069}' | '\u{feff}')
            {
                ' '
            } else {
                c
            }
        })
        .collect();
    let s = cleaned.trim();
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect::<String>() + "…"
    }
}

fn ax_value(node: &serde_json::Value, key: &str) -> String {
    // AX values are not always strings: slider/spinbutton values
    // arrive as numbers and some names as booleans.
    match &node[key]["value"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        serde_json::Value::Bool(b) => b.to_string(),
        _ => String::new(),
    }
}

/// A field name that marks its value as a secret. Short words
/// (pin/otp) match whole tokens only, so "footprint" or
/// "shipping" values stay visible.
fn sensitive_name(name_lower: &str) -> bool {
    const PHRASES: &[&str] = &[
        "password", "passcode", "passphrase", "one-time", "one time", "totp",
        "secret", "api key", "api-key", "apikey", "token", "credential",
        "verification code", "security code", "confirmation code",
        "auth code", "cvv", "cvc", "card number", "credit card",
        "private key", "seed phrase", "access key", "bearer",
        "session cookie", "recovery code", "backup code",
    ];
    if PHRASES.iter().any(|p| name_lower.contains(p)) {
        return true;
    }
    name_lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|token| matches!(token, "pin" | "otp"))
}

struct RawNode {
    role: String,
    name: String,
    value: Option<String>,
    states: Vec<String>,
    backend_node_id: Option<i64>,
    ignored: bool,
    child_ids: Vec<String>,
}

/// Hard bounds for one AX tree (wave 16): a hostile/broken page
/// must not make the snapshot allocate or indent without limit.
const MAX_AX_NODES: usize = 20_000;
const MAX_AX_CHILDREN: usize = 2_000;
const MAX_AX_DEPTH: u32 = 128;
const MAX_SNAPSHOT_NODES: usize = 5_000;

/// Parsed tree plus input order (deterministic root choice) and
/// whether anything had to be dropped to stay inside the bounds.
fn parse_raw(result: &serde_json::Value) -> (HashMap<String, RawNode>, Vec<String>, bool) {
    let mut map = HashMap::new();
    let mut order = Vec::new();
    let mut truncated = false;
    let Some(nodes) = result["nodes"].as_array() else {
        return (map, order, truncated);
    };
    if nodes.len() > MAX_AX_NODES {
        truncated = true;
    }
    for node in nodes.iter().take(MAX_AX_NODES) {
        let Some(id) = node["nodeId"].as_str() else {
            truncated = true;
            continue;
        };
        if id.len() > 128 || map.contains_key(id) {
            // Duplicate node ids are ambiguous tree evidence:
            // keep the first, never silently overwrite.
            truncated = true;
            continue;
        }
        let role = cap(&ax_value(node, "role"), 64);
        let raw_name = ax_value(node, "name");
        let name = cap(&raw_name, 200);
        let raw_value = ax_value(node, "value");
        // Never surface a password field's value. Sensitivity is
        // judged on the FULL name: capping first would let a long
        // label push "password" past the cap and leak the value.
        let value = if raw_value.is_empty() {
            None
        } else if sensitive_name(&raw_name.to_lowercase()) || role == "password" {
            Some("[redacted]".to_string())
        } else {
            Some(cap(&raw_value, 200))
        };
        let mut states = Vec::new();
        if let Some(props) = node["properties"].as_array() {
            if props.len() > 64 {
                truncated = true;
            }
            for prop in props.iter().take(64) {
                let pname = prop["name"].as_str().unwrap_or("");
                if !STATE_PROPERTIES.contains(&pname) {
                    continue;
                }
                // CDP sends checked/pressed as tristate strings
                // ("true"/"false"/"mixed"), the rest as booleans.
                match &prop["value"]["value"] {
                    serde_json::Value::Bool(true) => states.push(pname.to_string()),
                    serde_json::Value::String(s) if s == "true" => {
                        states.push(pname.to_string())
                    }
                    serde_json::Value::String(s) if s == "mixed" => {
                        states.push(format!("{pname}-mixed"))
                    }
                    _ => {}
                }
            }
        }
        states.sort();
        states.dedup();
        let child_ids = node["childIds"]
            .as_array()
            .map(|a| {
                if a.len() > MAX_AX_CHILDREN {
                    truncated = true;
                }
                a.iter()
                    .take(MAX_AX_CHILDREN)
                    .filter_map(|c| c.as_str().filter(|id| id.len() <= 128).map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        order.push(id.to_string());
        map.insert(
            id.to_string(),
            RawNode {
                role,
                name,
                value,
                states,
                backend_node_id: node["backendDOMNodeId"].as_i64(),
                ignored: node["ignored"].as_bool().unwrap_or(false),
                child_ids,
            },
        );
    }
    (map, order, truncated)
}

fn keep(mode: SnapshotMode, node: &RawNode) -> bool {
    if node.ignored {
        return false;
    }
    match mode {
        SnapshotMode::Interactive => INTERACTIVE_ROLES.contains(&node.role.as_str()),
        SnapshotMode::Full => {
            !matches!(node.role.as_str(), "" | "none" | "presentation" | "generic")
                || !node.name.is_empty()
        }
    }
}

/// FNV-1a over the url and every kept node's signature: same page,
/// same tree ⇒ same snapshot id and refs.
fn snapshot_id(url: &str, title: &str, mode: SnapshotMode, nodes: &[SnapshotNode]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut mix = |bytes: &[u8]| {
        for b in bytes {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    // Length-prefixed fields: page text containing separators
    // cannot forge another tree's signature, and a value-only
    // change (already redacted where sensitive) changes the id.
    let mut field = |s: &str| {
        mix(&(s.len() as u64).to_le_bytes());
        mix(s.as_bytes());
    };
    field(url);
    field(title);
    field(match mode {
        SnapshotMode::Interactive => "interactive",
        SnapshotMode::Full => "full",
    });
    for n in nodes {
        field(&n.depth.to_string());
        field(&n.role);
        field(&n.name);
        field(n.value.as_deref().unwrap_or(""));
        field(&n.backend_node_id.map(|v| v.to_string()).unwrap_or_default());
        field(&n.states.join(","));
    }
    format!("snap-{hash:016x}")
}

/// Pure tree builder: `Accessibility.getFullAXTree` result → pruned,
/// ref-assigned snapshot. Ignored/generic wrappers are dropped and
/// their children promoted, preserving tree order and relative depth.
pub fn build_snapshot(
    site: &str,
    url: &str,
    title: &str,
    dispatch_allowed: bool,
    ax_result: &serde_json::Value,
    options: &SnapshotOptions,
) -> WebsiteSnapshot {
    let url_owned = crate::one_browser::sanitize_url(url);
    let url = url_owned.as_str();
    let title_owned: String = title.chars().filter(|c| !c.is_control()).take(300).collect();
    let title = title_owned.as_str();
    let (raw, order, parse_truncated) = parse_raw(ax_result);
    // Roots = nodes that are nobody's child, RootWebArea first,
    // then input order. Frames produce extra orphan roots and a
    // hostile tree may contain a detached cycle; every component
    // is walked (deterministically) instead of silently dropped.
    let mut is_child: std::collections::HashSet<&str> = Default::default();
    for node in raw.values() {
        for c in &node.child_ids {
            is_child.insert(c.as_str());
        }
    }
    let orphans: Vec<String> = order
        .iter()
        .filter(|id| !is_child.contains(id.as_str()))
        .cloned()
        .collect();
    let mut seeds: Vec<String> = orphans
        .iter()
        .filter(|id| raw.get(*id).is_some_and(|n| n.role == "RootWebArea"))
        .cloned()
        .collect();
    seeds.extend(
        orphans
            .iter()
            .filter(|id| !raw.get(*id).is_some_and(|n| n.role == "RootWebArea"))
            .cloned(),
    );
    seeds.extend(order.iter().cloned());

    // Empty/blank filters mean "no filter".
    let find_role = options
        .find_role
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let find_name = options
        .find_name
        .as_deref()
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty());
    let max_nodes = options.max_nodes.min(MAX_SNAPSHOT_NODES);
    let mut nodes: Vec<SnapshotNode> = Vec::new();
    let mut truncated = parse_truncated;

    // Iterative DFS per component; depth counts kept ancestors only.
    let mut visited: std::collections::HashSet<String> = Default::default();
    for seed in seeds {
        if visited.contains(&seed) {
            continue;
        }
        let mut queued: std::collections::HashSet<String> = [seed.clone()].into();
        let mut stack: Vec<(String, u32)> = vec![(seed, 0)];
        while let Some((id, depth)) = stack.pop() {
            if !visited.insert(id.clone()) {
                continue;
            }
            let Some(node) = raw.get(&id) else { continue };
            let kept = keep(options.mode, node);
            let child_depth = if kept { depth + 1 } else { depth };
            if child_depth > MAX_AX_DEPTH {
                truncated = true;
            } else {
                for child in node.child_ids.iter().rev() {
                    if visited.contains(child) || !queued.insert(child.clone()) {
                        // Shared/cyclic child reference: ambiguous
                        // evidence, walked once and reported.
                        truncated = true;
                        continue;
                    }
                    stack.push((child.clone(), child_depth));
                }
            }
            if !kept {
                continue;
            }
            if let Some(role) = &find_role {
                if node.role.to_lowercase() != *role {
                    continue;
                }
            }
            if let Some(name) = &find_name {
                if !node.name.to_lowercase().contains(name.as_str()) {
                    continue;
                }
            }
            if nodes.len() >= max_nodes {
                truncated = true;
                continue;
            }
            nodes.push(SnapshotNode {
                ref_id: format!("e{}", nodes.len() + 1),
                role: node.role.clone(),
                name: node.name.clone(),
                value: node.value.clone(),
                states: node.states.clone(),
                backend_node_id: node.backend_node_id,
                depth,
            });
        }
    }

    let mut text = String::new();
    for n in &nodes {
        text.push_str(&"  ".repeat(n.depth as usize));
        text.push_str(&format!("- {} {:?} [ref={}]", n.role, n.name, n.ref_id));
        if !n.states.is_empty() {
            text.push_str(&format!(" [{}]", n.states.join(" ")));
        }
        if let Some(v) = &n.value {
            text.push_str(&format!(" value={v:?}"));
        }
        text.push('\n');
    }

    WebsiteSnapshot {
        snapshot_id: snapshot_id(url, title, options.mode, &nodes),
        site: site.to_string(),
        url: url.to_string(),
        title: title.to_string(),
        mode: options.mode,
        node_count: nodes.len(),
        truncated,
        dispatch_allowed,
        untrusted_page_content: true,
        nodes,
        text,
    }
}

/// Find nodes by role and/or accessible-name substring in an
/// already-built snapshot (the cheap `browser_find` analogue).
pub fn find_nodes<'a>(
    snapshot: &'a WebsiteSnapshot,
    role: Option<&str>,
    name: Option<&str>,
) -> Vec<&'a SnapshotNode> {
    let role = role.map(str::trim).filter(|r| !r.is_empty());
    let name = name.map(str::trim).filter(|q| !q.is_empty());
    snapshot
        .nodes
        .iter()
        .filter(|n| role.is_none_or(|r| n.role.eq_ignore_ascii_case(r)))
        .filter(|n| name.is_none_or(|q| n.name.to_lowercase().contains(&q.to_lowercase())))
        .collect()
}

/// Whether chat dispatch is allowed for a site at all. Snapshot is
/// read-only and allowed everywhere; dispatch is not.
fn dispatch_allowed(site_id: &str) -> bool {
    crate::maps::builtin_selector_map(site_id).is_some()
}

/// Snapshot the site's tab in the ONE already-running browser.
/// Reuses the existing tab without navigating it; creates the site's
/// one tab in that same browser only if none exists yet, then waits
/// (bounded) for the tree to populate. Read-only on every site,
/// including unmapped and login-gated ones.
pub fn website_snapshot(
    site_id: &str,
    debug_port: u16,
    options: &SnapshotOptions,
) -> Result<WebsiteSnapshot, String> {
    let site = crate::sites()
        .into_iter()
        .find(|s| s.id == site_id)
        .ok_or_else(|| format!("unknown site: {site_id}"))?;
    let tabs = crate::one_browser::list_tabs(debug_port)?;
    let tab = match crate::one_browser::pick_site_tab(&tabs, site_id) {
        Some(tab) => tab.clone(),
        None => crate::one_browser::create_tab(debug_port, site.url)?,
    };
    let ws_url = tab
        .web_socket_debugger_url
        .clone()
        .ok_or_else(|| "BROWSER_UNAVAILABLE: site tab has no CDP websocket".to_string())?;
    website_snapshot_on_tab(site_id, &ws_url, options)
}

/// Snapshot one already-chosen tab by its CDP websocket URL.
pub fn website_snapshot_on_tab(
    site_id: &str,
    ws_url: &str,
    options: &SnapshotOptions,
) -> Result<WebsiteSnapshot, String> {
    if !crate::sites().iter().any(|s| s.id == site_id) {
        return Err(format!("unknown site: {site_id}"));
    }
    let mut cdp = crate::WsClient::connect(ws_url)?;
    cdp.call("Accessibility.enable", serde_json::json!({}))?;
    // A just-created tab may still be loading: poll the tree until it
    // has real nodes or the bound expires. Read-only throughout.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let ax = cdp.call("Accessibility.getFullAXTree", serde_json::json!({}))?;
        let meta = cdp
            .call(
                "Runtime.evaluate",
                serde_json::json!({
                    "expression": "JSON.stringify({url:location.href,title:document.title})",
                    "returnByValue": true
                }),
            )
            .ok()
            .and_then(|r| r["result"]["value"].as_str().map(str::to_string))
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .unwrap_or_default();
        let url = crate::one_browser::sanitize_url(meta["url"].as_str().unwrap_or(""));
        let title = meta["title"].as_str().unwrap_or("").to_string();
        let snap = build_snapshot(site_id, &url, &title, dispatch_allowed(site_id), &ax, options);
        if snap.node_count > 0 || Instant::now() >= deadline {
            return Ok(snap);
        }
        std::thread::sleep(Duration::from_millis(750));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> serde_json::Value {
        serde_json::json!({"nodes": [
            {"nodeId":"1","ignored":false,"role":{"value":"RootWebArea"},"name":{"value":"Chat"},
             "backendDOMNodeId":10,"childIds":["2","3"]},
            {"nodeId":"2","ignored":true,"role":{"value":"generic"},"name":{"value":""},
             "childIds":["4","5"]},
            {"nodeId":"4","ignored":false,"role":{"value":"textbox"},"name":{"value":"Message"},
             "value":{"value":"hello"},"backendDOMNodeId":40,
             "properties":[{"name":"focused","value":{"value":true}}],"childIds":[]},
            {"nodeId":"5","ignored":false,"role":{"value":"button"},"name":{"value":"Send message"},
             "backendDOMNodeId":50,
             "properties":[{"name":"disabled","value":{"value":true}}],"childIds":[]},
            {"nodeId":"3","ignored":false,"role":{"value":"textbox"},"name":{"value":"Password"},
             "value":{"value":"hunter2"},"backendDOMNodeId":30,"childIds":[]}
        ]})
    }

    #[test]
    fn interactive_snapshot_prunes_wrappers_and_assigns_refs_in_tree_order() {
        let snap = build_snapshot(
            "gemma", "https://gemmaai.online/chat", "Chat", true, &fixture(),
            &SnapshotOptions::default(),
        );
        let refs: Vec<(&str, &str, &str)> =
            snap.nodes.iter().map(|n| (n.ref_id.as_str(), n.role.as_str(), n.name.as_str())).collect();
        assert_eq!(
            refs,
            vec![("e1", "textbox", "Message"), ("e2", "button", "Send message"), ("e3", "textbox", "Password")]
        );
        assert_eq!(snap.nodes[0].states, vec!["focused"]);
        assert_eq!(snap.nodes[1].states, vec!["disabled"]);
        assert_eq!(snap.nodes[1].backend_node_id, Some(50));
        assert!(snap.text.contains("- button \"Send message\" [ref=e2] [disabled]"));
        assert!(snap.untrusted_page_content);
    }

    #[test]
    fn refs_and_snapshot_id_are_stable_for_an_unchanged_tree() {
        let a = build_snapshot("gemma", "https://x/", "t", true, &fixture(), &SnapshotOptions::default());
        let b = build_snapshot("gemma", "https://x/", "t", true, &fixture(), &SnapshotOptions::default());
        assert_eq!(a.snapshot_id, b.snapshot_id);
        assert_eq!(a.nodes, b.nodes);
    }

    #[test]
    fn find_by_role_and_name_and_password_redaction() {
        let snap = build_snapshot(
            "arena", "https://arena.ai/", "Arena", false, &fixture(), &SnapshotOptions::default(),
        );
        assert!(!snap.dispatch_allowed, "unmapped site: snapshot yes, dispatch no");
        let send = find_nodes(&snap, Some("BUTTON"), Some("send"));
        assert_eq!(send.len(), 1);
        assert_eq!(send[0].ref_id, "e2");
        assert_eq!(find_nodes(&snap, Some("textbox"), None).len(), 2);
        let password = find_nodes(&snap, None, Some("password"));
        assert_eq!(password[0].value.as_deref(), Some("[redacted]"));
        assert!(!snap.text.contains("hunter2"));
    }

    #[test]
    fn find_options_and_node_cap_truncate_honestly() {
        let opts = SnapshotOptions {
            find_role: Some("textbox".into()),
            max_nodes: 1,
            ..Default::default()
        };
        let snap = build_snapshot("gemma", "https://x/", "t", true, &fixture(), &opts);
        assert_eq!(snap.node_count, 1);
        assert!(snap.truncated);
        assert_eq!(snap.nodes[0].name, "Message");
    }

    #[test]
    fn dispatch_gate_matches_reviewed_guest_maps_only() {
        assert!(dispatch_allowed("gemma"));
        assert!(dispatch_allowed("duckai"));
        for site in ["deepseek", "g4f", "askai", "t3-chat", "infinall", "arena"] {
            assert!(!dispatch_allowed(site), "{site} must stay fail-closed for dispatch");
        }
    }

    /// Live proof helper (ignored by default): snapshot a real tab in
    /// the already-running one browser and write evidence JSON.
    /// Env: SNAPSHOT_SITE, SNAPSHOT_PORT, SNAPSHOT_EVIDENCE.
    #[test]
    #[ignore = "live: needs the one browser running with a site tab"]
    fn live_snapshot_writes_evidence() {
        let site = std::env::var("SNAPSHOT_SITE").unwrap_or_else(|_| "gemma".into());
        let port: u16 = std::env::var("SNAPSHOT_PORT").ok().and_then(|v| v.parse().ok()).unwrap_or(9222);
        let snap = website_snapshot(&site, port, &SnapshotOptions::default())
            .expect("live snapshot");
        assert!(snap.node_count > 0, "live tree must have nodes: {}", snap.text);
        if let Ok(path) = std::env::var("SNAPSHOT_EVIDENCE") {
            std::fs::write(&path, serde_json::to_string_pretty(&snap).unwrap()).unwrap();
        }
        println!("{}", snap.text);
    }
}

#[cfg(test)]
mod wave16_tests {
    use super::*;

    #[test]
    fn wave16_snapshot_bounds_and_sensitive_values_redacted() {
        // Deep chain: depth is capped, truncation reported, and
        // the text tree cannot indent without bound.
        let mut nodes = vec![serde_json::json!({
            "nodeId": "0", "ignored": false,
            "role": {"value": "RootWebArea"}, "name": {"value": "x"},
            "childIds": ["1", "secret"],
        })];
        for i in 1..500 {
            nodes.push(serde_json::json!({
                "nodeId": i.to_string(), "ignored": false,
                "role": {"value": "button"}, "name": {"value": format!("b{i}")},
                "childIds": if i < 499 { vec![(i + 1).to_string()] } else { vec![] },
            }));
        }
        nodes.push(serde_json::json!({
            "nodeId": "secret", "ignored": false,
            "role": {"value": "textbox"}, "name": {"value": "API key"},
            "value": {"value": "sk-do-not-render"}, "childIds": [],
        }));
        let snap = build_snapshot(
            "gemma",
            "https://gemmaai.online/chat?token=secret",
            "title\r\nInjected",
            true,
            &serde_json::json!({"nodes": nodes}),
            &SnapshotOptions { mode: SnapshotMode::Full, max_nodes: 999_999, ..Default::default() },
        );
        assert!(snap.truncated);
        assert!(snap.node_count <= MAX_SNAPSHOT_NODES);
        assert!(!snap.url.contains("secret"), "{}", snap.url);
        assert!(!snap.title.contains('\n'));
        assert!(snap.text.len() < 200_000, "text tree bounded: {}", snap.text.len());
        assert!(!snap.text.contains("sk-do-not-render"), "sensitive value redacted");
        assert!(snap.text.contains("[redacted]"));
    }

    #[test]
    fn tristate_numeric_orphan_and_sensitive_snapshot_regressions() {
        // CDP reports checked/pressed as tristate strings, slider
        // values as numbers; a second orphan root (frame) and a
        // PIN field must not vanish or leak.
        let ax = serde_json::json!({"nodes": [
            {"nodeId":"1","ignored":false,"role":{"value":"RootWebArea"},"name":{"value":"Chat"},
             "childIds":["2","3","4"]},
            {"nodeId":"2","ignored":false,"role":{"value":"checkbox"},"name":{"value":"Agree"},
             "properties":[{"name":"checked","value":{"type":"tristate","value":"true"}}],"childIds":[]},
            {"nodeId":"3","ignored":false,"role":{"value":"slider"},"name":{"value":"Volume"},
             "value":{"value":7},"childIds":[]},
            {"nodeId":"4","ignored":false,"role":{"value":"textbox"},"name":{"value":"PIN"},
             "value":{"value":"1234"},"childIds":[]},
            {"nodeId":"9","ignored":false,"role":{"value":"button"},"name":{"value":"Frame action"},
             "childIds":[]}
        ]});
        let snap = build_snapshot("gemma", "https://x/", "t", true, &ax, &SnapshotOptions::default());
        let names: Vec<&str> = snap.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["Agree", "Volume", "PIN", "Frame action"]);
        assert_eq!(snap.nodes[0].states, vec!["checked"]);
        assert_eq!(snap.nodes[1].value.as_deref(), Some("7"));
        assert_eq!(snap.nodes[2].value.as_deref(), Some("[redacted]"));
        assert!(!snap.text.contains("1234"));

        // A value-only change is a different tree: id must change.
        let mut ax2 = ax.clone();
        ax2["nodes"][2]["value"]["value"] = serde_json::json!(8);
        let snap2 = build_snapshot("gemma", "https://x/", "t", true, &ax2, &SnapshotOptions::default());
        assert_ne!(snap.snapshot_id, snap2.snapshot_id);

        // Empty find filters mean "no filter", not match-nothing.
        let opts = SnapshotOptions {
            find_role: Some("  ".into()),
            find_name: Some(String::new()),
            ..Default::default()
        };
        let snap3 = build_snapshot("gemma", "https://x/", "t", true, &ax, &opts);
        assert_eq!(snap3.node_count, snap.node_count);
    }
}
