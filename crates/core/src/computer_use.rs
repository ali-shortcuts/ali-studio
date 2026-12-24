//! Native computer-use: perception, grounding, actions, safety gates and a
//! plan-act-observe-verify agent loop for Windows/Linux desktops.
//!
//! # Origin and licence map (clean-room)
//! Ali asked for the "SkyDive GPT/OpenAI pattern" — read as Skyvern plus
//! OpenAI Computer Use. This module is an original Rust implementation of
//! the *public pattern* only; no third-party code was copied:
//! - Skyvern (skyvern-ai/skyvern) is AGPL-3.0. Copyleft code cannot be
//!   merged into this MIT OR Apache-2.0 workspace, so only its published
//!   idea is used: vision/accessibility perception instead of brittle
//!   selectors, a see-plan-act step loop, validation of each step, and a
//!   human-intervention surface. No Skyvern source, prompts or schemas.
//! - OpenAI Computer Use / Anthropic computer use are proprietary models
//!   with public driver contracts: the model emits structured actions
//!   (click/type/scroll/drag/keypress/wait/screenshot), the local driver
//!   executes them and returns a fresh screenshot, and pending safety
//!   checks must be explicitly approved by a human before execution.
//!   Only that contract shape is mirrored ([`Action::to_model_json`]).
//! - browser-use / Stagehand / Anthropic quickstarts are MIT, but they are
//!   Python/TypeScript browser stacks; nothing was ported line-by-line.
//!
//! # Honesty contract
//! - [`DryRunExecutor`] is fully proven by unit tests and never touches a
//!   real desktop.
//! - Linux live input is planned as explicit `xdotool` (X11) /
//!   `ydotool`+`grim` (Wayland) command plans and only runs when the
//!   caller opts in with `allow_live = true`. It is **unproven** on a
//!   real desktop in this environment (no `DISPLAY`/`WAYLAND_DISPLAY`).
//! - Windows is a cfg-gated stub: [`windows_action_plan`] describes the
//!   Win32/UIAutomation steps, but no `SendInput`/UIA call is linked yet
//!   (core stays std + serde only). It fails closed, never fakes success.
//! - Accessibility trees are a data model here; AT-SPI (Linux) and
//!   UIAutomation (Windows) collectors are not implemented yet.
//!
//! # Safety model
//! Every action is classified ([`classify`]) and gated ([`SafetyPolicy`])
//! before execution: destructive actions always need human approval
//! (that cannot be configured away), app/URL allowlists fail closed,
//! typed text is never written to the monitor timeline, and screen
//! content is treated as untrusted data — only the goal and the human
//! approver grant permission.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}
impl Point {
    pub fn new(x: i32, y: i32) -> Self {
        Self { x, y }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}
impl Rect {
    pub fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Self { x, y, width, height }
    }
    pub fn center(&self) -> Point {
        Point::new(self.x + self.width / 2, self.y + self.height / 2)
    }
    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.width && p.y < self.y + self.height
    }
    pub fn area(&self) -> i64 {
        (self.width.max(0) as i64) * (self.height.max(0) as i64)
    }
    pub fn is_usable(&self) -> bool {
        self.width > 0 && self.height > 0
    }
}

/// Logical display size plus scale (1000 = 100%). Coordinates in this
/// module are logical pixels; a live backend converts with `scale_milli`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Display {
    pub width: i32,
    pub height: i32,
    #[serde(default = "default_scale")]
    pub scale_milli: u32,
}
fn default_scale() -> u32 {
    1000
}
impl Default for Display {
    fn default() -> Self {
        Self { width: 1920, height: 1080, scale_milli: 1000 }
    }
}
impl Display {
    pub fn contains(&self, p: Point) -> bool {
        p.x >= 0 && p.y >= 0 && p.x < self.width && p.y < self.height
    }
    pub fn clamp(&self, p: Point) -> Point {
        Point::new(
            p.x.clamp(0, (self.width - 1).max(0)),
            p.y.clamp(0, (self.height - 1).max(0)),
        )
    }
    /// Vision models often emit 0..=1000 normalised coordinates; convert
    /// them to logical pixels (clamped, never out of bounds).
    pub fn from_normalized(&self, nx: i32, ny: i32) -> Point {
        let x = (nx.clamp(0, 1000) as i64 * (self.width.max(1) - 1) as i64 / 1000) as i32;
        let y = (ny.clamp(0, 1000) as i64 * (self.height.max(1) - 1) as i64 / 1000) as i32;
        Point::new(x, y)
    }
    pub fn to_normalized(&self, p: Point) -> (i32, i32) {
        let nx = if self.width > 1 { p.x.clamp(0, self.width - 1) * 1000 / (self.width - 1) } else { 0 };
        let ny = if self.height > 1 { p.y.clamp(0, self.height - 1) * 1000 / (self.height - 1) } else { 0 };
        (nx, ny)
    }
    pub fn to_physical(&self, p: Point) -> Point {
        let s = self.scale_milli.max(1) as i64;
        Point::new((p.x as i64 * s / 1000) as i32, (p.y as i64 * s / 1000) as i32)
    }
    pub fn from_physical(&self, p: Point) -> Point {
        let s = self.scale_milli.max(1) as i64;
        Point::new((p.x as i64 * 1000 / s) as i32, (p.y as i64 * 1000 / s) as i32)
    }
    pub fn physical_size(&self) -> (i32, i32) {
        let p = self.to_physical(Point::new(self.width, self.height));
        (p.x, p.y)
    }
}

/// FNV-1a fingerprint (change detection only, not a security hash).
pub fn fingerprint_hex(bytes: &[u8]) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{h:016x}")
}

// ---------------------------------------------------------------------------
// Perception: screenshot metadata + accessibility tree
// ---------------------------------------------------------------------------

/// Screenshot *metadata*. Raw pixels are deliberately not stored in the
/// observation/monitor: the caller hands image bytes to the vision model
/// through its own channel and keeps only this fingerprint for diffing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotMeta {
    pub id: String,
    pub ts_ms: u128,
    pub width: i32,
    pub height: i32,
    pub format: String,
    pub byte_len: usize,
    pub fingerprint: String,
}
impl ScreenshotMeta {
    pub fn from_bytes(id: impl Into<String>, bytes: &[u8]) -> Self {
        let (format, width, height) = parse_image_header(bytes);
        Self {
            id: id.into(),
            ts_ms: crate::now_ms(),
            width,
            height,
            format,
            byte_len: bytes.len(),
            fingerprint: fingerprint_hex(bytes),
        }
    }
    pub fn synthetic(id: impl Into<String>, display: Display, seed: &str) -> Self {
        Self {
            id: id.into(),
            ts_ms: crate::now_ms(),
            width: display.width,
            height: display.height,
            format: "synthetic".into(),
            byte_len: 0,
            fingerprint: fingerprint_hex(seed.as_bytes()),
        }
    }
}

/// Minimal PNG IHDR / JPEG SOF dimension sniffing (std only).
fn parse_image_header(bytes: &[u8]) -> (String, i32, i32) {
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" && &bytes[12..16] == b"IHDR" {
        let w = i32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = i32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return ("png".into(), w, h);
    }
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                break;
            }
            let marker = bytes[i + 1];
            let len = u16::from_be_bytes([bytes[i + 2], bytes[i + 3]]) as usize;
            if (0xC0..=0xCF).contains(&marker) && marker != 0xC4 && marker != 0xC8 && marker != 0xCC {
                let h = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as i32;
                let w = u16::from_be_bytes([bytes[i + 7], bytes[i + 8]]) as i32;
                return ("jpeg".into(), w, h);
            }
            if len < 2 {
                break;
            }
            i += 2 + len;
        }
        return ("jpeg".into(), 0, 0);
    }
    ("unknown".into(), 0, 0)
}

/// One accessibility-tree node (AT-SPI / UIAutomation shaped, collector
/// not yet implemented — see module honesty contract).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct A11yNode {
    pub id: String,
    pub role: String,
    #[serde(default)]
    pub name: String,
    /// Field value; password-role values must be masked by the collector.
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub bounds: Option<Rect>,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub children: Vec<A11yNode>,
}
fn default_true() -> bool {
    true
}
impl A11yNode {
    pub fn new(id: impl Into<String>, role: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            role: role.into(),
            name: name.into(),
            value: None,
            bounds: None,
            enabled: true,
            visible: true,
            focused: false,
            children: Vec::new(),
        }
    }
    pub fn with_bounds(mut self, bounds: Rect) -> Self {
        self.bounds = Some(bounds);
        self
    }
    pub fn with_children(mut self, children: Vec<A11yNode>) -> Self {
        self.children = children;
        self
    }
    pub fn is_password(&self) -> bool {
        let r = self.role.to_ascii_lowercase();
        r.contains("password") || self.name.to_ascii_lowercase().contains("password")
    }
    /// Value safe for prompts/logs: passwords are length-only.
    pub fn display_value(&self) -> Option<String> {
        self.value.as_ref().map(|v| {
            if self.is_password() {
                format!("<redacted:{} chars>", v.chars().count())
            } else {
                v.clone()
            }
        })
    }
    pub fn flatten(&self) -> Vec<&A11yNode> {
        let mut out = Vec::new();
        let mut stack = vec![self];
        while let Some(n) = stack.pop() {
            out.push(n);
            for c in n.children.iter().rev() {
                stack.push(c);
            }
        }
        out
    }
    pub fn find_mut(&mut self, id: &str) -> Option<&mut A11yNode> {
        if self.id == id {
            return Some(self);
        }
        for c in &mut self.children {
            if let Some(found) = c.find_mut(id) {
                return Some(found);
            }
        }
        None
    }
    pub fn clear_focus(&mut self) {
        self.focused = false;
        for c in &mut self.children {
            c.clear_focus();
        }
    }
    /// Smallest visible node containing `p` (the likely click target).
    pub fn node_at(&self, p: Point) -> Option<&A11yNode> {
        self.flatten()
            .into_iter()
            .filter(|n| n.visible && n.bounds.map(|b| b.contains(p)).unwrap_or(false))
            .min_by_key(|n| n.bounds.map(|b| b.area()).unwrap_or(i64::MAX))
    }
    /// Prune invisible subtrees and cap depth/node count for prompt use.
    pub fn pruned(&self, max_depth: usize, max_nodes: usize) -> Option<A11yNode> {
        fn go(n: &A11yNode, depth: usize, budget: &mut usize) -> Option<A11yNode> {
            if !n.visible || *budget == 0 {
                return None;
            }
            *budget -= 1;
            let mut copy = n.clone();
            copy.children = if depth >= 1 {
                n.children.iter().filter_map(|c| go(c, depth - 1, budget)).collect()
            } else {
                Vec::new()
            };
            Some(copy)
        }
        let mut budget = max_nodes;
        go(self, max_depth, &mut budget)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Observation {
    pub seq: u64,
    pub ts_ms: u128,
    pub display: Display,
    #[serde(default)]
    pub screenshot: Option<ScreenshotMeta>,
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub window_title: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub root: Option<A11yNode>,
}
impl Observation {
    pub fn new(seq: u64, display: Display) -> Self {
        Self {
            seq,
            ts_ms: crate::now_ms(),
            display,
            screenshot: None,
            app: None,
            window_title: None,
            url: None,
            root: None,
        }
    }
    pub fn nodes(&self) -> Vec<&A11yNode> {
        self.root.as_ref().map(|r| r.flatten()).unwrap_or_default()
    }
    pub fn focused_node(&self) -> Option<&A11yNode> {
        self.nodes().into_iter().find(|n| n.focused)
    }
    pub fn node_at(&self, p: Point) -> Option<&A11yNode> {
        self.root.as_ref().and_then(|r| r.node_at(p))
    }
    /// Change-detection fingerprint; password values contribute length only.
    pub fn fingerprint(&self) -> String {
        let mut s = String::new();
        s.push_str(self.app.as_deref().unwrap_or(""));
        s.push('|');
        s.push_str(self.window_title.as_deref().unwrap_or(""));
        s.push('|');
        s.push_str(self.url.as_deref().unwrap_or(""));
        if let Some(shot) = &self.screenshot {
            s.push('|');
            s.push_str(&shot.fingerprint);
        }
        for n in self.nodes() {
            s.push_str(&format!(
                "|{}:{}:{}:{}:{}",
                n.id,
                n.role,
                n.name,
                n.focused,
                n.value.as_ref().map(|v| {
                    if n.is_password() { v.chars().count().to_string() } else { v.clone() }
                }).unwrap_or_default()
            ));
        }
        fingerprint_hex(s.as_bytes())
    }
    /// Fingerprint without the screenshot: two frames of the same UI
    /// state match even if pixels/sequence numbers differ. Used for
    /// stuck-loop detection.
    pub fn structural_fingerprint(&self) -> String {
        let mut copy = self.clone();
        copy.screenshot = None;
        copy.seq = 0;
        copy.ts_ms = 0;
        copy.fingerprint()
    }
    pub fn diff(&self, next: &Observation) -> ObservationDiff {
        let before: std::collections::HashSet<&str> = self.nodes().iter().map(|n| n.id.as_str()).collect();
        let after: std::collections::HashSet<&str> = next.nodes().iter().map(|n| n.id.as_str()).collect();
        ObservationDiff {
            screenshot_changed: self.screenshot.as_ref().map(|s| &s.fingerprint)
                != next.screenshot.as_ref().map(|s| &s.fingerprint),
            app_changed: self.app != next.app,
            url_changed: self.url != next.url,
            focus_changed: self.focused_node().map(|n| &n.id) != next.focused_node().map(|n| &n.id),
            added_ids: after.difference(&before).map(|s| s.to_string()).collect(),
            removed_ids: before.difference(&after).map(|s| s.to_string()).collect(),
            changed: self.fingerprint() != next.fingerprint(),
        }
    }
    /// Compact, redacted text rendering for a planner prompt.
    pub fn render_compact(&self, max_nodes: usize) -> String {
        let mut out = format!(
            "app={} title={} url={} display={}x{}\n",
            self.app.as_deref().unwrap_or("-"),
            self.window_title.as_deref().unwrap_or("-"),
            self.url.as_deref().unwrap_or("-"),
            self.display.width,
            self.display.height
        );
        for n in self.nodes().into_iter().take(max_nodes) {
            let at = n.bounds.map(|b| {
                let c = b.center();
                format!("@{},{} {}x{}", c.x, c.y, b.width, b.height)
            }).unwrap_or_default();
            let val = n.display_value().map(|v| format!(" value={v:?}")).unwrap_or_default();
            out.push_str(&format!(
                "[{}] {} {:?} {}{}{}{}\n",
                n.id,
                n.role,
                n.name,
                at,
                if n.focused { " focused" } else { "" },
                if n.enabled { "" } else { " disabled" },
                val
            ));
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ObservationDiff {
    pub screenshot_changed: bool,
    pub app_changed: bool,
    pub url_changed: bool,
    pub focus_changed: bool,
    pub added_ids: Vec<String>,
    pub removed_ids: Vec<String>,
    pub changed: bool,
}

// ---------------------------------------------------------------------------
// Grounding: natural-language / role query -> element + click point
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundingQuery {
    pub text: String,
    #[serde(default)]
    pub role: Option<String>,
}
impl GroundingQuery {
    pub fn text(text: impl Into<String>) -> Self {
        Self { text: text.into(), role: None }
    }
    pub fn role_text(role: impl Into<String>, text: impl Into<String>) -> Self {
        Self { text: text.into(), role: Some(role.into()) }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundingCandidate {
    pub node_id: String,
    pub role: String,
    pub name: String,
    pub point: Point,
    /// 0..=100 deterministic score (not a model probability).
    pub score: u32,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GroundingResult {
    Found { candidate: GroundingCandidate },
    Ambiguous { candidates: Vec<GroundingCandidate> },
    NotFound { query: String },
}

fn tokens(s: &str) -> Vec<String> {
    s.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_string())
        .collect()
}

/// Deterministic accessibility grounding. A vision model may propose a
/// point directly; this is the selector-free-but-structured fallback and
/// the cross-check: ambiguous matches are reported, never guessed.
pub fn ground(obs: &Observation, query: &GroundingQuery) -> GroundingResult {
    let q = query.text.trim().to_ascii_lowercase();
    let q_tokens = tokens(&query.text);
    let mut scored: Vec<GroundingCandidate> = Vec::new();
    for n in obs.nodes() {
        if !n.visible || !n.enabled {
            continue;
        }
        let Some(bounds) = n.bounds.filter(|b| b.is_usable()) else { continue };
        let name_l = n.name.to_ascii_lowercase();
        let mut score: u32 = 0;
        let mut reasons = Vec::new();
        if !q.is_empty() && name_l == q {
            score += 60;
            reasons.push("exact name".into());
        } else if !q.is_empty() && name_l.contains(&q) {
            score += 40;
            reasons.push("name contains query".into());
        }
        let name_tokens = tokens(&n.name);
        let overlap = q_tokens.iter().filter(|t| name_tokens.contains(t)).count();
        if overlap > 0 && !q_tokens.is_empty() {
            score += (30 * overlap / q_tokens.len()) as u32;
            reasons.push(format!("token overlap {overlap}/{}", q_tokens.len()));
        }
        if !q.is_empty() && score == 0 {
            continue; // role alone never grounds a text query
        }
        if let Some(role) = &query.role {
            if n.role.eq_ignore_ascii_case(role) {
                score += 20;
                reasons.push("role match".into());
            } else {
                continue; // an explicit role is a hard filter
            }
        }
        if score == 0 {
            continue;
        }
        // Prefer smaller, focused targets among equal text matches.
        if bounds.area() <= 200_000 {
            score += 5;
            reasons.push("compact target".into());
        }
        if n.focused {
            score += 3;
            reasons.push("focused".into());
        }
        scored.push(GroundingCandidate {
            node_id: n.id.clone(),
            role: n.role.clone(),
            name: n.name.clone(),
            point: bounds.center(),
            score: score.min(100),
            reasons,
        });
    }
    scored.sort_by(|a, b| b.score.cmp(&a.score).then(a.node_id.cmp(&b.node_id)));
    match scored.len() {
        0 => GroundingResult::NotFound { query: query.text.clone() },
        1 => GroundingResult::Found { candidate: scored.remove(0) },
        _ => {
            if scored[0].score >= scored[1].score + 10 {
                GroundingResult::Found { candidate: scored.remove(0) }
            } else {
                GroundingResult::Ambiguous { candidates: scored.into_iter().take(5).collect() }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Actions (driver contract)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum MouseButton {
    #[default]
    Left,
    Right,
    Middle,
}

pub const MAX_WAIT_MS: u64 = 30_000;
pub const MAX_TYPE_CHARS: usize = 10_000;
pub const MAX_DRAG_POINTS: usize = 64;
pub const MAX_SCROLL_DELTA: i32 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    Click {
        point: Point,
        #[serde(default)]
        button: MouseButton,
        #[serde(default = "one")]
        count: u32,
        #[serde(default)]
        held_keys: Vec<String>,
    },
    Move { point: Point },
    Drag {
        path: Vec<Point>,
        #[serde(default)]
        held_keys: Vec<String>,
    },
    Type {
        text: String,
        /// Caller marks secrets; the value is then never logged/rendered.
        #[serde(default)]
        sensitive: bool,
    },
    Key { keys: Vec<String> },
    Scroll { point: Point, delta_x: i32, delta_y: i32 },
    Wait { ms: u64 },
    Screenshot,
    LaunchApp { app_id: String },
}
fn one() -> u32 {
    1
}

impl Action {
    pub fn click(x: i32, y: i32) -> Self {
        Action::Click { point: Point::new(x, y), button: MouseButton::Left, count: 1, held_keys: vec![] }
    }
    pub fn kind_name(&self) -> &'static str {
        match self {
            Action::Click { .. } => "click",
            Action::Move { .. } => "move",
            Action::Drag { .. } => "drag",
            Action::Type { .. } => "type",
            Action::Key { .. } => "key",
            Action::Scroll { .. } => "scroll",
            Action::Wait { .. } => "wait",
            Action::Screenshot => "screenshot",
            Action::LaunchApp { .. } => "launch_app",
        }
    }
    pub fn target_point(&self) -> Option<Point> {
        match self {
            Action::Click { point, .. } | Action::Move { point } | Action::Scroll { point, .. } => Some(*point),
            Action::Drag { path, .. } => path.first().copied(),
            _ => None,
        }
    }
    /// Safe to retry automatically after an executor error. Click/type/key
    /// are NOT: the first attempt may have landed before the error.
    pub fn is_idempotent(&self) -> bool {
        matches!(self, Action::Move { .. } | Action::Scroll { .. } | Action::Wait { .. } | Action::Screenshot)
    }
    pub fn is_mutating(&self) -> bool {
        !matches!(self, Action::Move { .. } | Action::Wait { .. } | Action::Screenshot)
    }
    /// Log/timeline-safe summary: typed text is length-only, always.
    pub fn redacted_summary(&self) -> String {
        match self {
            Action::Click { point, button, count, .. } => {
                format!("click {:?} x{} at {},{}", button, count, point.x, point.y)
            }
            Action::Move { point } => format!("move {},{}", point.x, point.y),
            Action::Drag { path, .. } => format!("drag {} points", path.len()),
            Action::Type { text, sensitive } => {
                format!("type {} chars{}", text.chars().count(), if *sensitive { " (sensitive)" } else { "" })
            }
            Action::Key { keys } => format!("key {}", keys.join("+")),
            Action::Scroll { point, delta_x, delta_y } => {
                format!("scroll {delta_x},{delta_y} at {},{}", point.x, point.y)
            }
            Action::Wait { ms } => format!("wait {ms}ms"),
            Action::Screenshot => "screenshot".into(),
            Action::LaunchApp { app_id } => format!("launch_app {app_id}"),
        }
    }
    pub fn validate(&self, display: Display) -> Result<(), String> {
        let in_bounds = |p: Point| {
            if display.contains(p) {
                Ok(())
            } else {
                Err(format!("point {},{} outside display {}x{}", p.x, p.y, display.width, display.height))
            }
        };
        match self {
            Action::Click { point, count, held_keys, .. } => {
                in_bounds(*point)?;
                if *count == 0 || *count > 3 {
                    return Err("click count must be 1..=3".into());
                }
                validate_keys(held_keys)
            }
            Action::Move { point } => in_bounds(*point),
            Action::Drag { path, held_keys } => {
                if path.len() < 2 || path.len() > MAX_DRAG_POINTS {
                    return Err(format!("drag path must have 2..={MAX_DRAG_POINTS} points"));
                }
                for p in path {
                    in_bounds(*p)?;
                }
                validate_keys(held_keys)
            }
            Action::Type { text, .. } => {
                if text.chars().count() > MAX_TYPE_CHARS {
                    return Err(format!("type text exceeds {MAX_TYPE_CHARS} chars"));
                }
                if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')) {
                    return Err("type text contains control characters".into());
                }
                Ok(())
            }
            Action::Key { keys } => {
                if keys.is_empty() || keys.len() > 4 {
                    return Err("key chord must have 1..=4 keys".into());
                }
                validate_keys(keys)
            }
            Action::Scroll { point, delta_x, delta_y } => {
                in_bounds(*point)?;
                if delta_x.abs() > MAX_SCROLL_DELTA || delta_y.abs() > MAX_SCROLL_DELTA {
                    return Err("scroll delta too large".into());
                }
                if *delta_x == 0 && *delta_y == 0 {
                    return Err("scroll delta is zero".into());
                }
                Ok(())
            }
            Action::Wait { ms } => {
                if *ms > MAX_WAIT_MS {
                    Err(format!("wait exceeds {MAX_WAIT_MS}ms"))
                } else {
                    Ok(())
                }
            }
            Action::Screenshot => Ok(()),
            Action::LaunchApp { app_id } => {
                if app_id.trim().is_empty()
                    || app_id.len() > 200
                    || app_id.chars().any(|c| c.is_control() || matches!(c, ';' | '|' | '&' | '$' | '`' | '\n'))
                {
                    Err("invalid app_id".into())
                } else {
                    Ok(())
                }
            }
        }
    }

    /// Model-facing JSON mirroring the public computer-use driver shape
    /// (`keypress` for a chord). Typed text is included here because the
    /// model produced it; this value must never go to the monitor log.
    pub fn to_model_json(&self) -> serde_json::Value {
        match self {
            Action::Click { point, button, count, held_keys } => serde_json::json!({
                "type": match *count { 2 => "double_click", 3 => "triple_click", _ => "click" },
                "x": point.x, "y": point.y,
                "button": format!("{button:?}").to_ascii_lowercase(),
                "count": count, "keys": held_keys,
            }),
            Action::Move { point } => serde_json::json!({"type":"move","x":point.x,"y":point.y}),
            Action::Drag { path, held_keys } => serde_json::json!({
                "type":"drag",
                "path": path.iter().map(|p| serde_json::json!({"x":p.x,"y":p.y})).collect::<Vec<_>>(),
                "keys": held_keys,
            }),
            Action::Type { text, sensitive } => {
                serde_json::json!({"type":"type","text":text,"sensitive":sensitive})
            }
            Action::Key { keys } => serde_json::json!({"type":"keypress","keys":keys}),
            Action::Scroll { point, delta_x, delta_y } => serde_json::json!({
                "type":"scroll","x":point.x,"y":point.y,"scroll_x":delta_x,"scroll_y":delta_y
            }),
            Action::Wait { ms } => serde_json::json!({"type":"wait","ms":ms}),
            Action::Screenshot => serde_json::json!({"type":"screenshot"}),
            Action::LaunchApp { app_id } => serde_json::json!({"type":"launch_app","app_id":app_id}),
        }
    }

    /// Parse a model-emitted action. Unknown types/fields fail closed.
    pub fn from_model_json(v: &serde_json::Value) -> Result<Action, String> {
        let obj = v.as_object().ok_or("action must be a JSON object")?;
        let kind = obj.get("type").and_then(|t| t.as_str()).ok_or("action.type missing")?;
        let num = |k: &str| -> Result<i32, String> {
            obj.get(k).and_then(|n| n.as_i64()).map(|n| n as i32).ok_or_else(|| format!("action.{k} missing"))
        };
        let keys = |k: &str| -> Vec<String> {
            obj.get(k).and_then(|a| a.as_array())
                .map(|a| a.iter().filter_map(|s| s.as_str().map(|s| s.to_string())).collect())
                .unwrap_or_default()
        };
        let action = match kind {
            "click" | "double_click" | "triple_click" => Action::Click {
                point: Point::new(num("x")?, num("y")?),
                button: match obj.get("button").and_then(|b| b.as_str()).unwrap_or("left") {
                    "left" => MouseButton::Left,
                    "right" => MouseButton::Right,
                    "middle" => MouseButton::Middle,
                    other => return Err(format!("unknown mouse button {other}")),
                },
                count: if kind == "double_click" {
                    2
                } else if kind == "triple_click" {
                    3
                } else {
                    obj.get("count").and_then(|c| c.as_u64()).unwrap_or(1) as u32
                },
                held_keys: keys("keys"),
            },
            "move" => Action::Move { point: Point::new(num("x")?, num("y")?) },
            "drag" => {
                let path = obj.get("path").and_then(|p| p.as_array()).ok_or("drag.path missing")?;
                let mut points = Vec::new();
                for p in path {
                    let x = p.get("x").and_then(|n| n.as_i64()).ok_or("drag point x missing")? as i32;
                    let y = p.get("y").and_then(|n| n.as_i64()).ok_or("drag point y missing")? as i32;
                    points.push(Point::new(x, y));
                }
                Action::Drag { path: points, held_keys: keys("keys") }
            }
            "type" => Action::Type {
                text: obj.get("text").and_then(|t| t.as_str()).ok_or("type.text missing")?.to_string(),
                sensitive: obj.get("sensitive").and_then(|s| s.as_bool()).unwrap_or(false),
            },
            "key" | "keypress" => Action::Key { keys: keys("keys") },
            "scroll" => Action::Scroll {
                point: Point::new(num("x")?, num("y")?),
                delta_x: obj.get("scroll_x").and_then(|n| n.as_i64()).unwrap_or(0) as i32,
                delta_y: obj.get("scroll_y").and_then(|n| n.as_i64()).unwrap_or(0) as i32,
            },
            "wait" => Action::Wait { ms: obj.get("ms").and_then(|n| n.as_u64()).unwrap_or(1000) },
            "screenshot" => Action::Screenshot,
            "launch_app" => Action::LaunchApp {
                app_id: obj.get("app_id").and_then(|a| a.as_str()).ok_or("launch_app.app_id missing")?.to_string(),
            },
            other => return Err(format!("unknown action type {other}")),
        };
        Ok(action)
    }
}

const KNOWN_KEYS: &[&str] = &[
    "ctrl", "control", "alt", "shift", "super", "meta", "win", "enter", "return", "escape", "esc",
    "tab", "space", "backspace", "delete", "del", "home", "end", "pageup", "pagedown", "up",
    "down", "left", "right", "f1", "f2", "f3", "f4", "f5", "f6", "f7", "f8", "f9", "f10", "f11",
    "f12",
];
fn validate_keys(keys: &[String]) -> Result<(), String> {
    for k in keys {
        let l = k.to_ascii_lowercase();
        let single = l.chars().count() == 1 && l.chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false);
        if !single && !KNOWN_KEYS.contains(&l.as_str()) {
            return Err(format!("unknown key {k}"));
        }
    }
    Ok(())
}
fn normalized_keys(keys: &[String]) -> Vec<String> {
    keys.iter().map(|k| match k.to_ascii_lowercase().as_str() {
        "control" => "ctrl".into(),
        "return" => "enter".into(),
        "esc" => "escape".into(),
        "del" => "delete".into(),
        "win" | "meta" => "super".into(),
        other => other.to_string(),
    }).collect()
}

// ---------------------------------------------------------------------------
// Risk classification + safety policy + approval
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Safe,
    Sensitive,
    Destructive,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RiskAssessment {
    pub level: RiskLevel,
    pub reasons: Vec<String>,
    pub target_name: Option<String>,
}

const DESTRUCTIVE_WORDS: &[&str] = &[
    "delete", "remove", "erase", "format", "wipe", "uninstall", "destroy", "discard",
    "empty trash", "factory reset", "shred",
];
const SENSITIVE_WORDS: &[&str] = &[
    "pay", "purchase", "buy now", "checkout", "send", "submit", "confirm", "approve",
    "transfer", "sign in", "log in", "login", "password", "install", "grant", "allow access",
    "publish", "post", "save", "apply",
];

/// Classify an action against the current observation. Screen text can
/// only *raise* risk here, never lower it or grant permission.
pub fn classify(action: &Action, obs: Option<&Observation>) -> RiskAssessment {
    let mut level = RiskLevel::Safe;
    let mut reasons = Vec::new();
    let raise = |to: RiskLevel, why: String, level: &mut RiskLevel, reasons: &mut Vec<String>| {
        if to > *level {
            *level = to;
        }
        reasons.push(why);
    };
    let target = obs.and_then(|o| action.target_point().and_then(|p| o.node_at(p)));
    let target_name = target.map(|n| n.name.clone());
    if let Some(node) = target {
        let name = node.name.to_ascii_lowercase();
        if DESTRUCTIVE_WORDS.iter().any(|w| name.contains(w)) {
            raise(RiskLevel::Destructive, format!("target {:?} looks destructive", node.name), &mut level, &mut reasons);
        } else if SENSITIVE_WORDS.iter().any(|w| name.contains(w)) {
            raise(RiskLevel::Sensitive, format!("target {:?} looks sensitive", node.name), &mut level, &mut reasons);
        }
        if !node.enabled {
            raise(RiskLevel::Sensitive, "target is disabled".into(), &mut level, &mut reasons);
        }
    }
    match action {
        Action::Type { text, sensitive } => {
            if *sensitive {
                raise(RiskLevel::Sensitive, "typing marked sensitive".into(), &mut level, &mut reasons);
            }
            if let Some(focused) = obs.and_then(|o| o.focused_node()) {
                if focused.is_password() {
                    raise(RiskLevel::Sensitive, "typing into a password field".into(), &mut level, &mut reasons);
                }
            }
            if text.contains('\n') {
                raise(RiskLevel::Sensitive, "typed text contains Enter (may submit)".into(), &mut level, &mut reasons);
            }
        }
        Action::Key { keys } => {
            let ks = normalized_keys(keys);
            let has = |k: &str| ks.iter().any(|x| x == k);
            if (has("alt") && has("f4")) || (has("ctrl") && has("alt") && has("delete")) {
                raise(RiskLevel::Destructive, "key chord closes/kills the session".into(), &mut level, &mut reasons);
            } else if has("delete") || (has("ctrl") && has("w")) || (has("super") && has("l")) {
                raise(RiskLevel::Sensitive, "key chord deletes/closes/locks".into(), &mut level, &mut reasons);
            } else if has("enter") {
                raise(RiskLevel::Sensitive, "Enter may submit a form".into(), &mut level, &mut reasons);
            }
        }
        Action::LaunchApp { app_id } => {
            raise(RiskLevel::Sensitive, format!("launching application {app_id}"), &mut level, &mut reasons);
        }
        Action::Click { button: MouseButton::Right, .. } => {
            reasons.push("right click (context menu)".into());
        }
        _ => {}
    }
    RiskAssessment { level, reasons, target_name }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    /// Only move/wait/screenshot; every mutation is denied.
    ObserveOnly,
    /// Human approves every mutating action (default).
    #[default]
    ApproveEach,
    /// Safe actions run; sensitive/destructive still need approval.
    AutoSafe,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SafetyPolicy {
    #[serde(default)]
    pub mode: RunMode,
    /// If non-empty, the focused app must match one entry (case-insensitive
    /// substring) or mutating actions are denied.
    #[serde(default)]
    pub allowed_apps: Vec<String>,
    #[serde(default)]
    pub denied_apps: Vec<String>,
    /// If non-empty, the observed URL host must match (exact or subdomain).
    #[serde(default)]
    pub allowed_url_hosts: Vec<String>,
    #[serde(default = "default_max_steps")]
    pub max_steps: usize,
    #[serde(default = "default_true")]
    pub confirm_sensitive: bool,
    /// Accepted for config compatibility but never honoured as `false`:
    /// destructive confirmation is a hard rule.
    #[serde(default = "default_true")]
    pub confirm_destructive: bool,
    #[serde(default)]
    pub allow_launch_app: bool,
}
fn default_max_steps() -> usize {
    25
}
impl Default for SafetyPolicy {
    fn default() -> Self {
        Self {
            mode: RunMode::ApproveEach,
            allowed_apps: vec![],
            denied_apps: vec![],
            allowed_url_hosts: vec![],
            max_steps: default_max_steps(),
            confirm_sensitive: true,
            confirm_destructive: true,
            allow_launch_app: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum GateDecision {
    Allow { assessment: RiskAssessment },
    NeedsApproval { assessment: RiskAssessment },
    Deny { reasons: Vec<String> },
}

pub fn url_host(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port.split(']').next()?.trim_start_matches('[')
    } else {
        host_port.split(':').next()?
    };
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}

impl SafetyPolicy {
    pub fn evaluate(&self, action: &Action, obs: &Observation) -> GateDecision {
        if let Err(e) = action.validate(obs.display) {
            return GateDecision::Deny { reasons: vec![e] };
        }
        let assessment = classify(action, Some(obs));
        if matches!(action, Action::LaunchApp { .. }) && !self.allow_launch_app {
            return GateDecision::Deny { reasons: vec!["launch_app is disabled by policy".into()] };
        }
        if action.is_mutating() {
            if self.mode == RunMode::ObserveOnly {
                return GateDecision::Deny { reasons: vec!["observe-only mode".into()] };
            }
            if let Some(app) = &obs.app {
                let app_l = app.to_ascii_lowercase();
                if self.denied_apps.iter().any(|d| app_l.contains(&d.to_ascii_lowercase())) {
                    return GateDecision::Deny { reasons: vec![format!("app {app} is denied")] };
                }
                if !self.allowed_apps.is_empty()
                    && !self.allowed_apps.iter().any(|a| app_l.contains(&a.to_ascii_lowercase()))
                {
                    return GateDecision::Deny { reasons: vec![format!("app {app} is not in the allowlist")] };
                }
            } else if !self.allowed_apps.is_empty() {
                return GateDecision::Deny {
                    reasons: vec!["focused app unknown; allowlist cannot be verified".into()],
                };
            }
            if !self.allowed_url_hosts.is_empty() {
                if let Some(url) = &obs.url {
                    let host = url_host(url).unwrap_or_default();
                    let ok = self.allowed_url_hosts.iter().any(|h| {
                        let h = h.to_ascii_lowercase();
                        host == h || host.ends_with(&format!(".{h}"))
                    });
                    if !ok {
                        return GateDecision::Deny { reasons: vec![format!("url host {host} is not in the allowlist")] };
                    }
                }
            }
        }
        let needs = match assessment.level {
            RiskLevel::Destructive => true, // hard rule, ignores confirm_destructive=false
            RiskLevel::Sensitive => self.confirm_sensitive || self.mode == RunMode::ApproveEach,
            RiskLevel::Safe => self.mode == RunMode::ApproveEach && action.is_mutating(),
        };
        if needs {
            GateDecision::NeedsApproval { assessment }
        } else {
            GateDecision::Allow { assessment }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalRequest {
    pub goal: String,
    /// Redacted summary only — never typed text.
    pub action_summary: String,
    pub assessment: RiskAssessment,
    pub app: Option<String>,
    pub window_title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Approval {
    Approve,
    Deny,
}

pub trait Approver {
    fn decide(&mut self, request: &ApprovalRequest) -> Approval;
}
/// Fail-closed default for unattended runs.
pub struct DenyAllApprover;
impl Approver for DenyAllApprover {
    fn decide(&mut self, _request: &ApprovalRequest) -> Approval {
        Approval::Deny
    }
}
/// Explicit opt-in for dry-runs/tests; never a production default.
pub struct ApproveAllApprover;
impl Approver for ApproveAllApprover {
    fn decide(&mut self, _request: &ApprovalRequest) -> Approval {
        Approval::Approve
    }
}
pub struct ClosureApprover<F: FnMut(&ApprovalRequest) -> Approval>(pub F);
impl<F: FnMut(&ApprovalRequest) -> Approval> Approver for ClosureApprover<F> {
    fn decide(&mut self, request: &ApprovalRequest) -> Approval {
        (self.0)(request)
    }
}

// ---------------------------------------------------------------------------
// Executors
// ---------------------------------------------------------------------------

pub trait Executor {
    fn name(&self) -> &'static str;
    fn observe(&mut self) -> Result<Observation, String>;
    /// Execute one already-gated action; returns a short note.
    fn perform(&mut self, action: &Action) -> Result<String, String>;
}

/// In-memory virtual desktop. Proven by tests; touches no real input.
#[derive(Debug, Clone)]
pub struct DryRunExecutor {
    pub observation: Observation,
    pub performed: Vec<Action>,
    pub cursor: Point,
    seq: u64,
}
impl DryRunExecutor {
    pub fn new(observation: Observation) -> Self {
        Self { observation, performed: Vec::new(), cursor: Point::default(), seq: 0 }
    }
    fn refresh_screenshot(&mut self) {
        self.seq += 1;
        let seed = format!("dry:{}:{}", self.seq, self.observation.fingerprint());
        self.observation.seq = self.seq;
        self.observation.screenshot =
            Some(ScreenshotMeta::synthetic(format!("dry-{}", self.seq), self.observation.display, &seed));
        self.observation.ts_ms = crate::now_ms();
    }
}
impl Executor for DryRunExecutor {
    fn name(&self) -> &'static str {
        "dry-run"
    }
    fn observe(&mut self) -> Result<Observation, String> {
        self.refresh_screenshot();
        Ok(self.observation.clone())
    }
    fn perform(&mut self, action: &Action) -> Result<String, String> {
        action.validate(self.observation.display)?;
        match action {
            Action::Click { point, .. } | Action::Move { point } | Action::Scroll { point, .. } => {
                self.cursor = *point;
                if matches!(action, Action::Click { .. }) {
                    if let Some(id) = self.observation.node_at(*point).map(|n| n.id.clone()) {
                        if let Some(root) = &mut self.observation.root {
                            root.clear_focus();
                            if let Some(node) = root.find_mut(&id) {
                                node.focused = true;
                            }
                        }
                    }
                }
            }
            Action::Drag { path, .. } => {
                if let Some(last) = path.last() {
                    self.cursor = *last;
                }
            }
            Action::Type { text, sensitive } => {
                let focused = self.observation.focused_node().map(|n| (n.id.clone(), n.is_password()));
                match focused {
                    Some((id, is_pw)) => {
                        if let Some(root) = &mut self.observation.root {
                            if let Some(node) = root.find_mut(&id) {
                                let stored = if *sensitive || is_pw {
                                    "*".repeat(text.chars().count())
                                } else {
                                    text.clone()
                                };
                                node.value = Some(format!("{}{}", node.value.take().unwrap_or_default(), stored));
                            }
                        }
                    }
                    None => return Err("type with no focused field".into()),
                }
            }
            Action::Key { keys } => {
                let ks = normalized_keys(keys);
                if ks == ["tab"] {
                    let ids: Vec<String> = self.observation.nodes().into_iter()
                        .filter(|n| n.enabled && n.visible && n.bounds.is_some())
                        .map(|n| n.id.clone()).collect();
                    if !ids.is_empty() {
                        let cur = self.observation.focused_node().map(|n| n.id.clone());
                        let idx = cur.and_then(|c| ids.iter().position(|i| *i == c))
                            .map(|i| (i + 1) % ids.len()).unwrap_or(0);
                        if let Some(root) = &mut self.observation.root {
                            root.clear_focus();
                            if let Some(node) = root.find_mut(&ids[idx]) {
                                node.focused = true;
                            }
                        }
                    }
                }
            }
            Action::Wait { .. } | Action::Screenshot => {}
            Action::LaunchApp { app_id } => {
                self.observation.app = Some(app_id.clone());
                self.observation.window_title = Some(app_id.clone());
            }
        }
        self.performed.push(action.clone());
        self.refresh_screenshot();
        Ok(format!("dry-run: {}", action.redacted_summary()))
    }
}

// --- Linux -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LinuxSession {
    X11,
    Wayland,
    None,
}

/// Pure session detection from an environment snapshot (testable).
pub fn detect_linux_session<'a>(env: impl IntoIterator<Item = (&'a str, &'a str)>) -> LinuxSession {
    let mut display = false;
    let mut wayland = false;
    let mut session_type = "";
    for (k, v) in env {
        match k {
            "DISPLAY" if !v.trim().is_empty() => display = true,
            "WAYLAND_DISPLAY" if !v.trim().is_empty() => wayland = true,
            "XDG_SESSION_TYPE" => session_type = v,
            _ => {}
        }
    }
    if wayland || session_type.eq_ignore_ascii_case("wayland") {
        LinuxSession::Wayland
    } else if display || session_type.eq_ignore_ascii_case("x11") {
        LinuxSession::X11
    } else {
        LinuxSession::None
    }
}

pub fn detect_linux_session_from_env() -> LinuxSession {
    let vars: Vec<(String, String)> = ["DISPLAY", "WAYLAND_DISPLAY", "XDG_SESSION_TYPE"]
        .iter()
        .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
        .collect();
    detect_linux_session(vars.iter().map(|(k, v)| (k.as_str(), v.as_str())))
}

/// One external command in a Linux plan. Typed text travels on stdin,
/// never argv (argv is world-readable in `ps`).
#[derive(Clone, PartialEq, Eq)]
pub struct CommandSpec {
    pub program: String,
    pub args: Vec<String>,
    pub stdin: Option<String>,
    pub purpose: String,
}
impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSpec")
            .field("program", &self.program)
            .field("args", &self.args)
            .field("stdin_chars", &self.stdin.as_ref().map(|s| s.chars().count()))
            .field("purpose", &self.purpose)
            .finish()
    }
}
fn spec(program: &str, args: &[&str], purpose: &str) -> CommandSpec {
    CommandSpec {
        program: program.into(),
        args: args.iter().map(|a| a.to_string()).collect(),
        stdin: None,
        purpose: purpose.into(),
    }
}
fn xdotool_key(keys: &[String]) -> String {
    normalized_keys(keys).iter().map(|k| match k.as_str() {
        "enter" => "Return".to_string(),
        "escape" => "Escape".to_string(),
        "tab" => "Tab".to_string(),
        "space" => "space".to_string(),
        "backspace" => "BackSpace".to_string(),
        "delete" => "Delete".to_string(),
        "pageup" => "Prior".to_string(),
        "pagedown" => "Next".to_string(),
        "super" => "super".to_string(),
        other if other.starts_with('f') && other.len() <= 3 => other.to_ascii_uppercase(),
        other => other.to_string(),
    }).collect::<Vec<_>>().join("+")
}
/// Limited evdev keycode map for ydotool; unknown keys fail closed
/// instead of guessing a code that might press something else.
fn ydotool_key(keys: &[String]) -> Result<String, String> {
    let code = |k: &str| -> Option<u32> {
        Some(match k {
            "escape" => 1, "backspace" => 14, "tab" => 15, "enter" => 28, "ctrl" => 29,
            "shift" => 42, "alt" => 56, "space" => 57, "f1" => 59, "f2" => 60, "f3" => 61,
            "f4" => 62, "f5" => 63, "f6" => 64, "f7" => 65, "f8" => 66, "f9" => 67,
            "f10" => 68, "f11" => 87, "f12" => 88, "home" => 102, "up" => 103,
            "pageup" => 104, "left" => 105, "right" => 106, "end" => 107, "down" => 108,
            "pagedown" => 109, "delete" => 111, "super" => 125,
            _ => return None,
        })
    };
    let ks = normalized_keys(keys);
    let mut codes = Vec::new();
    for k in &ks {
        codes.push(code(k).ok_or_else(|| format!("no ydotool keycode mapping for {k}"))?);
    }
    let mut parts: Vec<String> = codes.iter().map(|c| format!("{c}:1")).collect();
    parts.extend(codes.iter().rev().map(|c| format!("{c}:0")));
    Ok(parts.join(" "))
}

/// Pure command plan for a Linux action. Planning is proven by tests;
/// executing the plan on a real desktop is not (see module docs).
pub fn linux_command_plan(action: &Action, session: LinuxSession) -> Result<Vec<CommandSpec>, String> {
    if session == LinuxSession::None {
        return Err("no Linux desktop session (DISPLAY/WAYLAND_DISPLAY unset)".into());
    }
    let x11 = session == LinuxSession::X11;
    let tool = if x11 { "xdotool" } else { "ydotool" };
    let move_cmd = |p: Point| -> CommandSpec {
        if x11 {
            spec(tool, &["mousemove", &p.x.to_string(), &p.y.to_string()], "move pointer")
        } else {
            spec(tool, &["mousemove", "--absolute", "-x", &p.x.to_string(), "-y", &p.y.to_string()], "move pointer")
        }
    };
    let click_cmd = |button: MouseButton, count: u32| -> CommandSpec {
        if x11 {
            let b = match button { MouseButton::Left => "1", MouseButton::Middle => "2", MouseButton::Right => "3" };
            spec(tool, &["click", "--repeat", &count.to_string(), b], "click")
        } else {
            // ydotool button codes: 0xC0 left, 0xC1 right, 0xC2 middle.
            let b = match button { MouseButton::Left => "0xC0", MouseButton::Right => "0xC1", MouseButton::Middle => "0xC2" };
            spec(tool, &["click", b], "click")
        }
    };
    let key_down_up = |keys: &[String], down: bool| -> Result<Option<CommandSpec>, String> {
        if keys.is_empty() { return Ok(None); }
        if x11 {
            Ok(Some(spec(tool, &[if down { "keydown" } else { "keyup" }, &xdotool_key(keys)], if down { "hold keys" } else { "release keys" })))
        } else {
            // ydotool key syntax presses and releases; a held modifier
            // across a click is not mapped, so fail closed.
            Err("Wayland held keys during click/drag are not mapped yet (unproven)".into())
        }
    };
    Ok(match action {
        Action::Click { point, button, count, held_keys } => {
            let mut v = vec![move_cmd(*point)];
            if let Some(c) = key_down_up(held_keys, true)? { v.push(c); }
            // ydotool has no repeat flag in this plan: repeat explicitly.
            let repeats = if x11 { 1 } else { *count };
            for _ in 0..repeats {
                v.push(click_cmd(*button, *count));
            }
            if let Some(c) = key_down_up(held_keys, false)? { v.push(c); }
            v
        }
        Action::Move { point } => vec![move_cmd(*point)],
        Action::Drag { path, held_keys } => {
            if path.len() < 2 {
                return Err("drag path must have at least 2 points".into());
            }
            let mut v = vec![move_cmd(path[0])];
            if let Some(c) = key_down_up(held_keys, true)? { v.push(c); }
            if x11 {
                v.push(spec(tool, &["mousedown", "1"], "drag start"));
                for p in &path[1..] {
                    v.push(move_cmd(*p));
                }
                v.push(spec(tool, &["mouseup", "1"], "drag end"));
            } else {
                v.push(spec(tool, &["click", "0x40"], "drag start (button down)"));
                for p in &path[1..] {
                    v.push(move_cmd(*p));
                }
                v.push(spec(tool, &["click", "0x80"], "drag end (button up)"));
            }
            if let Some(c) = key_down_up(held_keys, false)? { v.push(c); }
            v
        }
        Action::Type { text, .. } => {
            let mut c = if x11 {
                spec(tool, &["type", "--clearmodifiers", "--file", "-"], "type text via stdin")
            } else {
                spec(tool, &["type", "--file", "-"], "type text via stdin")
            };
            c.stdin = Some(text.clone());
            vec![c]
        }
        Action::Key { keys } => {
            if x11 {
                vec![spec(tool, &["key", "--clearmodifiers", &xdotool_key(keys)], "key chord")]
            } else {
                vec![spec(tool, &["key", &ydotool_key(keys)?], "key chord")]
            }
        }
        Action::Scroll { point, delta_x, delta_y } => {
            let mut v = vec![move_cmd(*point)];
            // Wheel steps: ~120 units per notch, capped to keep plans sane.
            let steps_y = (delta_y.abs() / 120).clamp(if *delta_y == 0 { 0 } else { 1 }, 50);
            let steps_x = (delta_x.abs() / 120).clamp(if *delta_x == 0 { 0 } else { 1 }, 50);
            if x11 {
                if steps_y > 0 {
                    v.push(spec(tool, &["click", "--repeat", &steps_y.to_string(),
                        if *delta_y > 0 { "5" } else { "4" }], "scroll vertical"));
                }
                if steps_x > 0 {
                    v.push(spec(tool, &["click", "--repeat", &steps_x.to_string(),
                        if *delta_x > 0 { "7" } else { "6" }], "scroll horizontal"));
                }
            } else {
                // ydotool wheel codes are not assumed; fail closed.
                return Err("Wayland scroll via ydotool is not mapped yet (unproven)".into());
            }
            v
        }
        Action::Wait { .. } => vec![],
        Action::Screenshot => {
            if x11 {
                vec![spec("scrot", &["-o", "-"], "screenshot to stdout")]
            } else {
                vec![spec("grim", &["-"], "screenshot to stdout")]
            }
        }
        Action::LaunchApp { app_id } => {
            // No shell: the app id is a single argv[0] lookup by the OS.
            vec![spec(app_id, &[], "launch application")]
        }
    })
}

fn tool_on_path(program: &str) -> bool {
    if program.contains('/') {
        return std::path::Path::new(program).is_file();
    }
    std::env::var_os("PATH")
        .map(|paths| std::env::split_paths(&paths).any(|d| d.join(program).is_file()))
        .unwrap_or(false)
}

/// Live Linux executor. Fails closed unless `allow_live` is set, a
/// desktop session exists, and the required tool is on PATH.
#[derive(Debug, Clone)]
pub struct LinuxExecutor {
    pub session: LinuxSession,
    pub display: Display,
    pub allow_live: bool,
    seq: u64,
}
impl LinuxExecutor {
    pub fn new(display: Display, allow_live: bool) -> Self {
        Self { session: detect_linux_session_from_env(), display, allow_live, seq: 0 }
    }
    fn run_plan(&self, plan: &[CommandSpec]) -> Result<Vec<u8>, String> {
        use std::io::Write as _;
        let mut stdout = Vec::new();
        for cmd in plan {
            if !tool_on_path(&cmd.program) {
                return Err(format!("required tool {} not found on PATH (unproven backend)", cmd.program));
            }
            let mut child = std::process::Command::new(&cmd.program)
                .args(&cmd.args)
                .stdin(if cmd.stdin.is_some() {
                    std::process::Stdio::piped()
                } else {
                    std::process::Stdio::null()
                })
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .map_err(|e| format!("spawn {}: {e}", cmd.program))?;
            if let Some(input) = &cmd.stdin {
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(input.as_bytes()).map_err(|e| format!("write stdin: {e}"))?;
                }
            }
            let out = child.wait_with_output().map_err(|e| format!("wait {}: {e}", cmd.program))?;
            if !out.status.success() {
                return Err(format!(
                    "{} failed ({}): {}",
                    cmd.program,
                    out.status,
                    String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()
                ));
            }
            stdout = out.stdout;
        }
        Ok(stdout)
    }
    fn gate(&self) -> Result<(), String> {
        if !self.allow_live {
            return Err("live Linux execution not enabled (allow_live=false)".into());
        }
        if self.session == LinuxSession::None {
            return Err("no Linux desktop session (DISPLAY/WAYLAND_DISPLAY unset); live input unproven here".into());
        }
        Ok(())
    }
}
impl Executor for LinuxExecutor {
    fn name(&self) -> &'static str {
        "linux-live"
    }
    fn observe(&mut self) -> Result<Observation, String> {
        self.gate()?;
        self.seq += 1;
        let bytes = self.run_plan(&linux_command_plan(&Action::Screenshot, self.session)?)?;
        let mut obs = Observation::new(self.seq, self.display);
        // AT-SPI tree + focused-app detection are not implemented yet:
        // root/app stay None rather than being guessed.
        obs.screenshot = Some(ScreenshotMeta::from_bytes(format!("linux-{}", self.seq), &bytes));
        Ok(obs)
    }
    fn perform(&mut self, action: &Action) -> Result<String, String> {
        self.gate()?;
        action.validate(self.display)?;
        if let Action::Wait { ms } = action {
            std::thread::sleep(std::time::Duration::from_millis(*ms));
            return Ok(format!("waited {ms}ms"));
        }
        let plan = linux_command_plan(action, self.session)?;
        self.run_plan(&plan)?;
        Ok(format!("linux {:?}: {}", self.session, action.redacted_summary()))
    }
}

// --- Windows (cfg-gated stub, honest) --------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Win32Step {
    /// Intended API surface, e.g. `SendInput`, `SetCursorPos`, `UIAutomation`.
    pub api: String,
    pub detail: String,
}

/// Pure description of the Windows steps an action would take. This is
/// the contract for the future `windows`-crate backend; nothing here
/// calls Win32 today.
pub fn windows_action_plan(action: &Action) -> Vec<Win32Step> {
    let step = |api: &str, detail: String| Win32Step { api: api.into(), detail };
    match action {
        Action::Click { point, button, count, held_keys } => vec![
            step("SetCursorPos", format!("{},{}", point.x, point.y)),
            step("SendInput", format!("MOUSEEVENTF_{button:?}DOWN/UP x{count} held={}", held_keys.join("+"))),
        ],
        Action::Move { point } => vec![step("SetCursorPos", format!("{},{}", point.x, point.y))],
        Action::Drag { path, .. } => vec![
            step("SendInput", format!("left-down, {} moves, left-up", path.len())),
        ],
        Action::Type { text, .. } => vec![
            step("SendInput", format!("KEYEVENTF_UNICODE x{} chars", text.chars().count())),
        ],
        Action::Key { keys } => vec![step("SendInput", format!("virtual keys {}", keys.join("+")))],
        Action::Scroll { delta_x, delta_y, .. } => vec![
            step("SendInput", format!("MOUSEEVENTF_WHEEL {delta_y}, HWHEEL {delta_x}")),
        ],
        Action::Wait { ms } => vec![step("Sleep", format!("{ms}ms"))],
        Action::Screenshot => vec![
            step("BitBlt/DXGI", "capture desktop to bitmap".into()),
            step("UIAutomation", "walk control tree from root element".into()),
        ],
        Action::LaunchApp { app_id } => vec![step("ShellExecuteW", app_id.clone())],
    }
}

#[derive(Debug, Clone, Default)]
pub struct WindowsExecutor {
    pub display: Display,
}
impl Executor for WindowsExecutor {
    fn name(&self) -> &'static str {
        "windows-stub"
    }
    fn observe(&mut self) -> Result<Observation, String> {
        Err(windows_unavailable_reason())
    }
    fn perform(&mut self, _action: &Action) -> Result<String, String> {
        Err(windows_unavailable_reason())
    }
}
fn windows_unavailable_reason() -> String {
    if cfg!(windows) {
        "Windows backend not linked yet: SendInput/UIAutomation implementation pending (unproven)".into()
    } else {
        "Windows backend is cfg-gated to Windows builds; this is not Windows".into()
    }
}

// --- Capability report ------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Proven,
    Unproven,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilityReport {
    pub os: String,
    pub linux_session: Option<LinuxSession>,
    pub screenshot: CapabilityState,
    pub input: CapabilityState,
    pub accessibility_tree: CapabilityState,
    pub dry_run: CapabilityState,
    pub notes: Vec<String>,
}

pub fn platform_capabilities() -> CapabilityReport {
    let mut notes = vec![
        "dry-run executor and safety gates are unit-proven".to_string(),
        "accessibility collectors (AT-SPI/UIAutomation) not implemented".to_string(),
    ];
    #[cfg(target_os = "linux")]
    {
        let session = detect_linux_session_from_env();
        let (shot, input) = match session {
            LinuxSession::None => {
                notes.push("no DISPLAY/WAYLAND_DISPLAY: live desktop unproven here".into());
                (CapabilityState::Unavailable, CapabilityState::Unavailable)
            }
            LinuxSession::X11 => {
                notes.push("X11 plan uses xdotool/scrot; not live-proven in this environment".into());
                (CapabilityState::Unproven, CapabilityState::Unproven)
            }
            LinuxSession::Wayland => {
                notes.push("Wayland plan uses ydotool/grim; scroll unmapped, not live-proven".into());
                (CapabilityState::Unproven, CapabilityState::Unproven)
            }
        };
        CapabilityReport {
            os: "linux".into(),
            linux_session: Some(session),
            screenshot: shot,
            input,
            accessibility_tree: CapabilityState::Unavailable,
            dry_run: CapabilityState::Proven,
            notes,
        }
    }
    #[cfg(target_os = "windows")]
    {
        notes.push("Windows SendInput/UIAutomation backend pending".into());
        CapabilityReport {
            os: "windows".into(),
            linux_session: None,
            screenshot: CapabilityState::Unproven,
            input: CapabilityState::Unproven,
            accessibility_tree: CapabilityState::Unavailable,
            dry_run: CapabilityState::Proven,
            notes,
        }
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        notes.push("unsupported OS for live input; dry-run only".into());
        CapabilityReport {
            os: std::env::consts::OS.into(),
            linux_session: None,
            screenshot: CapabilityState::Unavailable,
            input: CapabilityState::Unavailable,
            accessibility_tree: CapabilityState::Unavailable,
            dry_run: CapabilityState::Proven,
            notes,
        }
    }
}

// ---------------------------------------------------------------------------
// Planner, expectations, verification
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Expectation {
    Always,
    ScreenshotChanged,
    ObservationChanged,
    TextPresent { text: String },
    NodeExists { role: Option<String>, name_contains: String },
    FocusedNode { node_id: String },
    AppIs { app: String },
    UrlContains { text: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum VerifyVerdict {
    Verified { detail: String },
    Failed { detail: String },
    Inconclusive { detail: String },
}
impl VerifyVerdict {
    pub fn is_verified(&self) -> bool {
        matches!(self, VerifyVerdict::Verified { .. })
    }
}

pub fn verify(expectation: &Expectation, before: &Observation, after: &Observation) -> VerifyVerdict {
    let ok = |d: &str| VerifyVerdict::Verified { detail: d.into() };
    let fail = |d: String| VerifyVerdict::Failed { detail: d };
    match expectation {
        Expectation::Always => ok("no expectation"),
        Expectation::ScreenshotChanged => {
            if before.diff(after).screenshot_changed {
                ok("screenshot changed")
            } else {
                fail("screenshot did not change".into())
            }
        }
        Expectation::ObservationChanged => {
            if before.diff(after).changed {
                ok("observation changed")
            } else {
                fail("observation did not change".into())
            }
        }
        Expectation::TextPresent { text } => {
            let needle = text.to_ascii_lowercase();
            let found = after.nodes().iter().any(|n| {
                n.name.to_ascii_lowercase().contains(&needle)
                    || (!n.is_password()
                        && n.value.as_deref().unwrap_or("").to_ascii_lowercase().contains(&needle))
            }) || after.window_title.as_deref().unwrap_or("").to_ascii_lowercase().contains(&needle);
            if found {
                ok("text present")
            } else {
                fail(format!("text {text:?} not present"))
            }
        }
        Expectation::NodeExists { role, name_contains } => {
            let needle = name_contains.to_ascii_lowercase();
            let found = after.nodes().iter().any(|n| {
                n.name.to_ascii_lowercase().contains(&needle)
                    && role.as_ref().map(|r| n.role.eq_ignore_ascii_case(r)).unwrap_or(true)
            });
            if found {
                ok("node exists")
            } else {
                fail(format!("no node matching {name_contains:?}"))
            }
        }
        Expectation::FocusedNode { node_id } => {
            if after.focused_node().map(|n| &n.id) == Some(node_id) {
                ok("expected node focused")
            } else {
                fail(format!("focused node is {:?}", after.focused_node().map(|n| &n.id)))
            }
        }
        Expectation::AppIs { app } => {
            if after.app.as_deref().map(|a| a.eq_ignore_ascii_case(app)).unwrap_or(false) {
                ok("app matches")
            } else {
                fail(format!("app is {:?}", after.app))
            }
        }
        Expectation::UrlContains { text } => match &after.url {
            Some(url) if url.contains(text.as_str()) => ok("url matches"),
            Some(url) => fail(format!("url {url} does not contain {text:?}")),
            None => VerifyVerdict::Inconclusive { detail: "no url observed".into() },
        },
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Goal {
    pub text: String,
    /// Checked before a planner `Done` is accepted as completion.
    #[serde(default)]
    pub success: Option<Expectation>,
}
impl Goal {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into(), success: None }
    }
    pub fn with_success(mut self, success: Expectation) -> Self {
        self.success = Some(success);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "step", rename_all = "snake_case")]
pub enum PlanStep {
    Act {
        action: Action,
        #[serde(default)]
        rationale: String,
        #[serde(default = "expect_always")]
        expect: Expectation,
    },
    Done { summary: String },
    AskHuman { question: String },
    GiveUp { reason: String },
}
fn expect_always() -> Expectation {
    Expectation::Always
}

/// The planner is where a model plugs in (website model, API model, or
/// the built-in brain). It only *proposes*; policy + approver decide.
pub trait Planner {
    fn next(&mut self, goal: &Goal, observation: &Observation, history: &[StepRecord]) -> PlanStep;
}

/// Deterministic scripted planner for tests and replayed workflows
/// (the Skyvern "compile a run into a script" idea, original code).
#[derive(Debug, Default)]
pub struct ScriptedPlanner {
    pub steps: VecDeque<PlanStep>,
}
impl ScriptedPlanner {
    pub fn new(steps: Vec<PlanStep>) -> Self {
        Self { steps: steps.into() }
    }
}
impl Planner for ScriptedPlanner {
    fn next(&mut self, _goal: &Goal, _obs: &Observation, _history: &[StepRecord]) -> PlanStep {
        self.steps.pop_front().unwrap_or(PlanStep::Done { summary: "script exhausted".into() })
    }
}

// ---------------------------------------------------------------------------
// Monitor timeline + agent loop with recovery
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub seq: u64,
    pub ts_ms: u128,
    pub kind: String,
    /// Redacted detail only (see `Action::redacted_summary`).
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonitorTimeline {
    pub events: Vec<TimelineEvent>,
}
impl MonitorTimeline {
    pub fn push(&mut self, kind: &str, detail: impl Into<String>) {
        let seq = self.events.len() as u64 + 1;
        self.events.push(TimelineEvent { seq, ts_ms: crate::now_ms(), kind: kind.into(), detail: detail.into() });
    }
    pub fn to_jsonl(&self) -> String {
        self.events.iter()
            .filter_map(|e| serde_json::to_string(e).ok())
            .collect::<Vec<_>>()
            .join("\n")
    }
    pub fn count_kind(&self, kind: &str) -> usize {
        self.events.iter().filter(|e| e.kind == kind).count()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StepRecord {
    pub index: usize,
    pub action_summary: String,
    pub risk: RiskLevel,
    pub gate: String,
    pub outcome: String,
    pub verify: Option<VerifyVerdict>,
    pub attempts: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Completed,
    BlockedByPolicy,
    DeniedByHuman,
    NeedsHuman,
    GaveUp,
    Failed,
    StepLimit,
    Stuck,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunReport {
    pub goal: String,
    pub status: RunStatus,
    pub summary: String,
    pub steps: Vec<StepRecord>,
    pub timeline: MonitorTimeline,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RecoveryPolicy {
    /// Automatic retries, idempotent actions only.
    pub max_retries_per_step: u32,
    /// Consecutive executor/verify failures before the run fails.
    pub max_consecutive_failures: u32,
    /// Same action on the same observation this many times = stuck.
    pub stuck_repeat_limit: u32,
}
impl Default for RecoveryPolicy {
    fn default() -> Self {
        Self { max_retries_per_step: 2, max_consecutive_failures: 3, stuck_repeat_limit: 3 }
    }
}

#[derive(Debug, Clone, Default)]
pub struct ComputerUseAgent {
    pub policy: SafetyPolicy,
    pub recovery: RecoveryPolicy,
}

impl ComputerUseAgent {
    pub fn new(policy: SafetyPolicy) -> Self {
        Self { policy, recovery: RecoveryPolicy::default() }
    }

    /// Plan-act-observe-verify loop. Recovery rules:
    /// - executor error on an idempotent action: retry (bounded);
    /// - executor error on a mutating action: never auto-retry (it may
    ///   have landed) — re-observe and let the planner replan;
    /// - verify failure: replan from the fresh observation;
    /// - repeated identical action+observation: stuck, ask a human;
    /// - planner `Done` is accepted only if the goal's success
    ///   expectation verifies against a fresh observation.
    pub fn run(
        &self,
        goal: &Goal,
        planner: &mut dyn Planner,
        executor: &mut dyn Executor,
        approver: &mut dyn Approver,
    ) -> RunReport {
        let mut timeline = MonitorTimeline::default();
        let mut steps: Vec<StepRecord> = Vec::new();
        let mut consecutive_failures: u32 = 0;
        let mut repeat_counts: HashMap<String, u32> = HashMap::new();
        let mut false_done: u32 = 0;
        timeline.push("run_start", format!("goal: {} via {}", goal.text, executor.name()));

        let finish = |status: RunStatus, summary: String, timeline: &mut MonitorTimeline, steps: Vec<StepRecord>| {
            timeline.push("run_end", format!("{status:?}: {summary}"));
            RunReport { goal: goal.text.clone(), status, summary, steps, timeline: timeline.clone() }
        };

        for index in 0..self.policy.max_steps {
            let observation = match executor.observe() {
                Ok(o) => o,
                Err(e) => {
                    consecutive_failures += 1;
                    timeline.push("observe_error", e.clone());
                    if consecutive_failures >= self.recovery.max_consecutive_failures {
                        return finish(RunStatus::Failed, format!("observe failed: {e}"), &mut timeline, steps);
                    }
                    continue;
                }
            };
            timeline.push(
                "observe",
                format!("seq={} app={:?} nodes={}", observation.seq, observation.app, observation.nodes().len()),
            );

            let plan = planner.next(goal, &observation, &steps);
            match plan {
                PlanStep::Done { summary } => {
                    if let Some(success) = &goal.success {
                        let verdict = verify(success, &observation, &observation);
                        if !verdict.is_verified() {
                            false_done += 1;
                            timeline.push("done_rejected", format!("success check failed: {verdict:?}"));
                            if false_done >= 2 {
                                return finish(
                                    RunStatus::Failed,
                                    "planner claimed done but success expectation did not verify".into(),
                                    &mut timeline, steps,
                                );
                            }
                            continue;
                        }
                    }
                    timeline.push("done", summary.clone());
                    return finish(RunStatus::Completed, summary, &mut timeline, steps);
                }
                PlanStep::AskHuman { question } => {
                    timeline.push("ask_human", question.clone());
                    return finish(RunStatus::NeedsHuman, question, &mut timeline, steps);
                }
                PlanStep::GiveUp { reason } => {
                    timeline.push("give_up", reason.clone());
                    return finish(RunStatus::GaveUp, reason, &mut timeline, steps);
                }
                PlanStep::Act { action, rationale, expect } => {
                    let summary = action.redacted_summary();
                    timeline.push("plan", format!("{summary} ({rationale})"));

                    // Stuck detection before spending an approval/execution.
                    let repeat_key = format!("{}@{}", summary, observation.structural_fingerprint());
                    let repeats = repeat_counts.entry(repeat_key).or_insert(0);
                    *repeats += 1;
                    if *repeats > self.recovery.stuck_repeat_limit {
                        timeline.push("stuck", format!("repeated {summary} on unchanged observation"));
                        return finish(
                            RunStatus::Stuck,
                            format!("stuck repeating {summary}; human help needed"),
                            &mut timeline, steps,
                        );
                    }

                    let (assessment, gate_name) = match self.policy.evaluate(&action, &observation) {
                        GateDecision::Allow { assessment } => (assessment, "allow"),
                        GateDecision::Deny { reasons } => {
                            timeline.push("gate_deny", reasons.join("; "));
                            steps.push(StepRecord {
                                index,
                                action_summary: summary,
                                risk: classify(&action, Some(&observation)).level,
                                gate: "deny".into(),
                                outcome: reasons.join("; "),
                                verify: None,
                                attempts: 0,
                            });
                            return finish(RunStatus::BlockedByPolicy, reasons.join("; "), &mut timeline, steps);
                        }
                        GateDecision::NeedsApproval { assessment } => {
                            let request = ApprovalRequest {
                                goal: goal.text.clone(),
                                action_summary: summary.clone(),
                                assessment: assessment.clone(),
                                app: observation.app.clone(),
                                window_title: observation.window_title.clone(),
                            };
                            timeline.push(
                                "approval_request",
                                format!("{summary} risk={:?} reasons={:?}", assessment.level, assessment.reasons),
                            );
                            match approver.decide(&request) {
                                Approval::Approve => {
                                    timeline.push("approval_granted", summary.clone());
                                    (assessment, "approved")
                                }
                                Approval::Deny => {
                                    timeline.push("approval_denied", summary.clone());
                                    steps.push(StepRecord {
                                        index,
                                        action_summary: summary.clone(),
                                        risk: assessment.level,
                                        gate: "denied".into(),
                                        outcome: "human denied".into(),
                                        verify: None,
                                        attempts: 0,
                                    });
                                    return finish(
                                        RunStatus::DeniedByHuman,
                                        format!("human denied: {summary}"),
                                        &mut timeline, steps,
                                    );
                                }
                            }
                        }
                    };

                    // Execute with bounded idempotent-only retry.
                    let mut attempts: u32 = 0;
                    let exec_result = loop {
                        attempts += 1;
                        match executor.perform(&action) {
                            Ok(note) => break Ok(note),
                            Err(e) => {
                                timeline.push("exec_error", format!("attempt {attempts}: {e}"));
                                if action.is_idempotent() && attempts <= self.recovery.max_retries_per_step {
                                    timeline.push("recovery_retry", summary.clone());
                                    continue;
                                }
                                break Err(e);
                            }
                        }
                    };
                    let note = match exec_result {
                        Ok(note) => note,
                        Err(e) => {
                            consecutive_failures += 1;
                            steps.push(StepRecord {
                                index,
                                action_summary: summary.clone(),
                                risk: assessment.level,
                                gate: gate_name.into(),
                                outcome: format!("error: {e}"),
                                verify: None,
                                attempts,
                            });
                            if consecutive_failures >= self.recovery.max_consecutive_failures {
                                return finish(RunStatus::Failed, format!("execution failed: {e}"), &mut timeline, steps);
                            }
                            timeline.push("recovery_replan", "re-observing and replanning after error");
                            continue;
                        }
                    };
                    timeline.push("act", note);

                    // Observe + verify.
                    let after = match executor.observe() {
                        Ok(o) => o,
                        Err(e) => {
                            consecutive_failures += 1;
                            timeline.push("observe_error", e.clone());
                            steps.push(StepRecord {
                                index,
                                action_summary: summary,
                                risk: assessment.level,
                                gate: gate_name.into(),
                                outcome: "executed; post-observe failed".into(),
                                verify: None,
                                attempts,
                            });
                            if consecutive_failures >= self.recovery.max_consecutive_failures {
                                return finish(RunStatus::Failed, format!("post-action observe failed: {e}"), &mut timeline, steps);
                            }
                            continue;
                        }
                    };
                    let verdict = verify(&expect, &observation, &after);
                    timeline.push("verify", format!("{verdict:?}"));
                    if verdict.is_verified() {
                        consecutive_failures = 0;
                    } else {
                        consecutive_failures += 1;
                        if consecutive_failures >= self.recovery.max_consecutive_failures {
                            steps.push(StepRecord {
                                index,
                                action_summary: summary,
                                risk: assessment.level,
                                gate: gate_name.into(),
                                outcome: "verify failed repeatedly".into(),
                                verify: Some(verdict),
                                attempts,
                            });
                            return finish(
                                RunStatus::Failed,
                                "verification kept failing; stopping instead of guessing".into(),
                                &mut timeline, steps,
                            );
                        }
                        timeline.push("recovery_replan", "verification failed; replanning from fresh observation");
                    }
                    steps.push(StepRecord {
                        index,
                        action_summary: summary,
                        risk: assessment.level,
                        gate: gate_name.into(),
                        outcome: "executed".into(),
                        verify: Some(verdict),
                        attempts,
                    });
                }
            }
        }
        finish(
            RunStatus::StepLimit,
            format!("step limit {} reached", self.policy.max_steps),
            &mut timeline, steps,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_obs() -> Observation {
        let root = A11yNode::new("root", "window", "Editor").with_children(vec![
            A11yNode::new("name", "textbox", "Name").with_bounds(Rect::new(10, 10, 200, 30)),
            A11yNode::new("pw", "password", "Password").with_bounds(Rect::new(10, 50, 200, 30)),
            A11yNode::new("save", "button", "Save").with_bounds(Rect::new(10, 100, 80, 30)),
            A11yNode::new("del", "button", "Delete file").with_bounds(Rect::new(110, 100, 100, 30)),
            A11yNode::new("save2", "button", "Save as").with_bounds(Rect::new(10, 150, 80, 30)),
        ]);
        let mut obs = Observation::new(1, Display::default());
        obs.app = Some("Editor".into());
        obs.window_title = Some("Editor - notes".into());
        obs.root = Some(root);
        obs
    }
    fn act(action: Action) -> PlanStep {
        PlanStep::Act { action, rationale: "test".into(), expect: Expectation::Always }
    }

    #[test]
    fn normalized_coordinates_round_trip_and_clamp() {
        let d = Display { width: 1920, height: 1080, scale_milli: 1500 };
        assert_eq!(d.from_normalized(0, 0), Point::new(0, 0));
        assert_eq!(d.from_normalized(1000, 1000), Point::new(1919, 1079));
        assert_eq!(d.from_normalized(5000, -5), Point::new(1919, 0));
        let (nx, ny) = d.to_normalized(d.from_normalized(500, 500));
        assert!((nx - 500).abs() <= 1 && (ny - 500).abs() <= 1);
        assert_eq!(d.to_physical(Point::new(100, 100)), Point::new(150, 150));
    }

    #[test]
    fn screenshot_header_parsing_png_and_unknown() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend_from_slice(&[0, 0, 0, 13]);
        png.extend_from_slice(b"IHDR");
        png.extend_from_slice(&800i32.to_be_bytes());
        png.extend_from_slice(&600i32.to_be_bytes());
        let meta = ScreenshotMeta::from_bytes("s1", &png);
        assert_eq!((meta.format.as_str(), meta.width, meta.height), ("png", 800, 600));
        assert_eq!(ScreenshotMeta::from_bytes("s2", b"nope").format, "unknown");
    }

    #[test]
    fn grounding_found_ambiguous_and_not_found() {
        let obs = sample_obs();
        match ground(&obs, &GroundingQuery::role_text("button", "Delete file")) {
            GroundingResult::Found { candidate } => {
                assert_eq!(candidate.node_id, "del");
                assert_eq!(candidate.point, Point::new(160, 115));
            }
            other => panic!("expected found, got {other:?}"),
        }
        // "Save" exact-matches save but also contains-matches "Save as";
        // exact must win clearly, while a bare shared token is ambiguous.
        assert!(matches!(
            ground(&obs, &GroundingQuery::text("Save")),
            GroundingResult::Found { .. }
        ));
        assert!(matches!(
            ground(&obs, &GroundingQuery::text("nonexistent widget")),
            GroundingResult::NotFound { .. }
        ));
        // Two identical labels are ambiguous, never guessed.
        let mut dup = sample_obs();
        if let Some(root) = &mut dup.root {
            root.children.push(
                A11yNode::new("del2", "button", "Delete file")
                    .with_bounds(Rect::new(220, 100, 100, 30)),
            );
        }
        assert!(matches!(
            ground(&dup, &GroundingQuery::text("Delete file")),
            GroundingResult::Ambiguous { .. }
        ));
        // Explicit role is a hard filter.
        assert!(matches!(
            ground(&obs, &GroundingQuery::role_text("textbox", "Delete file")),
            GroundingResult::NotFound { .. }
        ));
    }

    #[test]
    fn action_validation_and_model_json_round_trip() {
        let d = Display::default();
        assert!(Action::click(-1, 10).validate(d).is_err());
        assert!(Action::Wait { ms: 99_999 }.validate(d).is_err());
        assert!(Action::Key { keys: vec!["ctrl".into(), "boguskey".into()] }.validate(d).is_err());
        assert!(Action::LaunchApp { app_id: "x; rm -rf".into() }.validate(d).is_err());
        for action in [
            Action::click(10, 20),
            Action::Type { text: "hello".into(), sensitive: false },
            Action::Key { keys: vec!["ctrl".into(), "s".into()] },
            Action::Scroll { point: Point::new(5, 5), delta_x: 0, delta_y: 240 },
            Action::Drag { path: vec![Point::new(1, 1), Point::new(9, 9)], held_keys: vec![] },
            Action::Wait { ms: 500 },
            Action::Screenshot,
        ] {
            let back = Action::from_model_json(&action.to_model_json()).unwrap();
            assert_eq!(back.kind_name(), action.kind_name(), "{action:?}");
        }
        assert!(Action::from_model_json(&serde_json::json!({"type":"teleport"})).is_err());
        // Typed text never appears in summaries.
        let s = Action::Type { text: "hunter2secret".into(), sensitive: true }.redacted_summary();
        assert!(!s.contains("hunter2"));
    }

    #[test]
    fn risk_classification_raises_only() {
        let obs = sample_obs();
        assert_eq!(classify(&Action::click(50, 115), Some(&obs)).level, RiskLevel::Sensitive); // Save
        assert_eq!(classify(&Action::click(160, 115), Some(&obs)).level, RiskLevel::Destructive); // Delete
        assert_eq!(
            classify(&Action::Key { keys: vec!["alt".into(), "f4".into()] }, Some(&obs)).level,
            RiskLevel::Destructive
        );
        assert_eq!(classify(&Action::Screenshot, Some(&obs)).level, RiskLevel::Safe);
    }

    #[test]
    fn policy_gates_destructive_allowlist_and_observe_only() {
        let obs = sample_obs();
        // Destructive needs approval even if config tries to disable it.
        let mut policy = SafetyPolicy { mode: RunMode::AutoSafe, confirm_destructive: false, ..Default::default() };
        assert!(matches!(
            policy.evaluate(&Action::click(160, 115), &obs),
            GateDecision::NeedsApproval { .. }
        ));
        // Safe action runs under AutoSafe, needs approval under ApproveEach.
        assert!(matches!(policy.evaluate(&Action::click(500, 500), &obs), GateDecision::Allow { .. }));
        policy.mode = RunMode::ApproveEach;
        assert!(matches!(
            policy.evaluate(&Action::click(500, 500), &obs),
            GateDecision::NeedsApproval { .. }
        ));
        policy.mode = RunMode::ObserveOnly;
        assert!(matches!(policy.evaluate(&Action::click(500, 500), &obs), GateDecision::Deny { .. }));
        assert!(matches!(policy.evaluate(&Action::Screenshot, &obs), GateDecision::Allow { .. }));
        // Allowlist fails closed on unknown/other app and bad URL host.
        policy = SafetyPolicy { mode: RunMode::AutoSafe, allowed_apps: vec!["Browser".into()], ..Default::default() };
        assert!(matches!(policy.evaluate(&Action::click(500, 500), &obs), GateDecision::Deny { .. }));
        let mut web = sample_obs();
        web.app = Some("Browser".into());
        web.url = Some("https://evil.example.com/x".into());
        policy.allowed_url_hosts = vec!["example.org".into()];
        assert!(matches!(policy.evaluate(&Action::click(500, 500), &web), GateDecision::Deny { .. }));
        web.url = Some("https://app.example.org/x".into());
        assert!(matches!(policy.evaluate(&Action::click(500, 500), &web), GateDecision::Allow { .. }));
        // launch_app disabled by default.
        assert!(matches!(
            SafetyPolicy::default().evaluate(&Action::LaunchApp { app_id: "editor".into() }, &obs),
            GateDecision::Deny { .. }
        ));
    }

    #[test]
    fn dry_run_click_type_tab_and_password_masking() {
        let mut exec = DryRunExecutor::new(sample_obs());
        exec.perform(&Action::click(50, 25)).unwrap(); // Name field
        exec.perform(&Action::Type { text: "Ali".into(), sensitive: false }).unwrap();
        let obs = exec.observe().unwrap();
        assert_eq!(obs.focused_node().map(|n| n.id.as_str()), Some("name"));
        assert!(verify(&Expectation::TextPresent { text: "Ali".into() }, &obs, &obs).is_verified());
        exec.perform(&Action::Key { keys: vec!["tab".into()] }).unwrap();
        let obs = exec.observe().unwrap();
        assert_eq!(obs.focused_node().map(|n| n.id.as_str()), Some("pw"));
        exec.perform(&Action::Type { text: "s3cret".into(), sensitive: true }).unwrap();
        let obs = exec.observe().unwrap();
        assert!(!obs.render_compact(50).contains("s3cret"));
        assert!(!obs.fingerprint().contains("s3cret"));
        assert_eq!(exec.performed.len(), 4);
    }

    #[test]
    fn agent_loop_completes_with_approval_and_timeline() {
        let agent = ComputerUseAgent::new(SafetyPolicy::default()); // ApproveEach
        let mut planner = ScriptedPlanner::new(vec![
            act(Action::click(50, 25)),
            PlanStep::Act {
                action: Action::Type { text: "hello".into(), sensitive: false },
                rationale: "fill name".into(),
                expect: Expectation::TextPresent { text: "hello".into() },
            },
            PlanStep::Done { summary: "filled".into() },
        ]);
        let mut exec = DryRunExecutor::new(sample_obs());
        let report = agent.run(
            &Goal::new("fill the name").with_success(Expectation::TextPresent { text: "hello".into() }),
            &mut planner, &mut exec, &mut ApproveAllApprover,
        );
        assert_eq!(report.status, RunStatus::Completed, "{report:?}");
        assert_eq!(report.steps.len(), 2);
        assert!(report.timeline.count_kind("approval_granted") >= 1);
        assert!(report.timeline.count_kind("verify") >= 1);
        assert!(!report.timeline.events.iter().any(|e| e.kind == "act" && e.detail.contains("hello")));
    }

    #[test]
    fn agent_loop_human_denial_and_false_done() {
        let agent = ComputerUseAgent::new(SafetyPolicy { mode: RunMode::AutoSafe, ..Default::default() });
        let mut planner = ScriptedPlanner::new(vec![act(Action::click(160, 115))]); // Delete
        let mut exec = DryRunExecutor::new(sample_obs());
        let report = agent.run(&Goal::new("delete"), &mut planner, &mut exec, &mut DenyAllApprover);
        assert_eq!(report.status, RunStatus::DeniedByHuman);
        assert!(exec.performed.is_empty(), "denied action must not execute");

        // Planner claims done, success expectation does not hold.
        let mut planner = ScriptedPlanner::new(vec![
            PlanStep::Done { summary: "done".into() },
            PlanStep::Done { summary: "done".into() },
        ]);
        let mut exec = DryRunExecutor::new(sample_obs());
        let report = agent.run(
            &Goal::new("x").with_success(Expectation::TextPresent { text: "never".into() }),
            &mut planner, &mut exec, &mut ApproveAllApprover,
        );
        assert_eq!(report.status, RunStatus::Failed);
    }

    struct FlakyExecutor {
        inner: DryRunExecutor,
        failures_left: u32,
        fail_kind: &'static str,
    }
    impl Executor for FlakyExecutor {
        fn name(&self) -> &'static str { "flaky" }
        fn observe(&mut self) -> Result<Observation, String> { self.inner.observe() }
        fn perform(&mut self, action: &Action) -> Result<String, String> {
            if action.kind_name() == self.fail_kind && self.failures_left > 0 {
                self.failures_left -= 1;
                return Err("transient".into());
            }
            self.inner.perform(action)
        }
    }

    #[test]
    fn recovery_retries_idempotent_but_not_mutating() {
        let agent = ComputerUseAgent::new(SafetyPolicy { mode: RunMode::AutoSafe, ..Default::default() });
        // Scroll (idempotent) fails twice, then succeeds within retry budget.
        let mut planner = ScriptedPlanner::new(vec![
            act(Action::Scroll { point: Point::new(100, 100), delta_x: 0, delta_y: 240 }),
            PlanStep::Done { summary: "scrolled".into() },
        ]);
        let mut exec = FlakyExecutor { inner: DryRunExecutor::new(sample_obs()), failures_left: 2, fail_kind: "scroll" };
        let report = agent.run(&Goal::new("scroll"), &mut planner, &mut exec, &mut ApproveAllApprover);
        assert_eq!(report.status, RunStatus::Completed, "{report:?}");
        assert_eq!(report.steps[0].attempts, 3);

        // Click (mutating) is never auto-retried: one attempt, then replan.
        let mut planner = ScriptedPlanner::new(vec![
            act(Action::click(500, 500)),
            PlanStep::GiveUp { reason: "click failed".into() },
        ]);
        let mut exec = FlakyExecutor { inner: DryRunExecutor::new(sample_obs()), failures_left: 5, fail_kind: "click" };
        let report = agent.run(&Goal::new("click"), &mut planner, &mut exec, &mut ApproveAllApprover);
        assert_eq!(report.status, RunStatus::GaveUp);
        assert_eq!(report.steps[0].attempts, 1);
        assert!(exec.inner.performed.is_empty());
    }

    #[test]
    fn stuck_detection_and_step_limit() {
        let agent = ComputerUseAgent::new(SafetyPolicy {
            mode: RunMode::AutoSafe, max_steps: 50, ..Default::default()
        });
        struct LoopPlanner;
        impl Planner for LoopPlanner {
            fn next(&mut self, _g: &Goal, _o: &Observation, _h: &[StepRecord]) -> PlanStep {
                // Move changes nothing in the observation fingerprint
                // except the synthetic screenshot, so use Wait + same obs:
                // dry-run screenshot seed includes seq, hence instead loop
                // on a click that re-focuses the same node.
                act(Action::click(50, 25))
            }
        }
        let mut exec = DryRunExecutor::new(sample_obs());
        let report = agent.run(&Goal::new("loop"), &mut LoopPlanner, &mut exec, &mut ApproveAllApprover);
        assert_eq!(report.status, RunStatus::Stuck, "{:?}", report.status);
    }

    #[test]
    fn linux_session_detection_and_command_plans() {
        assert_eq!(detect_linux_session([("DISPLAY", ":0")]), LinuxSession::X11);
        assert_eq!(
            detect_linux_session([("DISPLAY", ":0"), ("WAYLAND_DISPLAY", "wayland-1")]),
            LinuxSession::Wayland
        );
        assert_eq!(detect_linux_session([] as [(&str, &str); 0]), LinuxSession::None);
        assert!(linux_command_plan(&Action::click(1, 1), LinuxSession::None).is_err());

        let plan = linux_command_plan(&Action::click(10, 20), LinuxSession::X11).unwrap();
        assert_eq!(plan[0].program, "xdotool");
        assert_eq!(plan[0].args, vec!["mousemove", "10", "20"]);
        // Typed text goes on stdin, never argv, and Debug redacts it.
        let plan = linux_command_plan(
            &Action::Type { text: "topsecret".into(), sensitive: true }, LinuxSession::X11,
        ).unwrap();
        assert_eq!(plan[0].stdin.as_deref(), Some("topsecret"));
        assert!(!plan[0].args.iter().any(|a| a.contains("topsecret")));
        assert!(!format!("{plan:?}").contains("topsecret"));
        // Wayland: unknown key and scroll fail closed rather than guess.
        assert!(linux_command_plan(&Action::Key { keys: vec!["a".into()] }, LinuxSession::Wayland).is_err());
        assert!(linux_command_plan(
            &Action::Scroll { point: Point::new(1, 1), delta_x: 0, delta_y: 240 },
            LinuxSession::Wayland,
        ).is_err());
        let plan = linux_command_plan(&Action::Screenshot, LinuxSession::Wayland).unwrap();
        assert_eq!(plan[0].program, "grim");
    }

    #[test]
    fn linux_and_windows_executors_fail_closed_here() {
        // No allow_live -> no execution attempt, whatever the session.
        let mut linux = LinuxExecutor::new(Display::default(), false);
        assert!(linux.perform(&Action::click(1, 1)).is_err());
        assert!(linux.observe().is_err());
        let mut win = WindowsExecutor::default();
        assert!(win.perform(&Action::click(1, 1)).is_err());
        assert!(!windows_action_plan(&Action::click(1, 1)).is_empty());
        let caps = platform_capabilities();
        assert_eq!(caps.dry_run, CapabilityState::Proven);
        assert_ne!(caps.input, CapabilityState::Proven, "live input must not claim proven");
    }

    #[test]
    fn observation_diff_and_prune() {
        let a = sample_obs();
        let mut b = sample_obs();
        b.app = Some("Browser".into());
        if let Some(root) = &mut b.root {
            root.children.retain(|n| n.id != "del");
            root.clear_focus();
            if let Some(n) = root.find_mut("name") {
                n.focused = true;
            }
        }
        let diff = a.diff(&b);
        assert!(diff.app_changed && diff.focus_changed && diff.changed);
        assert_eq!(diff.removed_ids, vec!["del".to_string()]);
        let pruned = a.root.as_ref().unwrap().pruned(1, 3).unwrap();
        assert!(pruned.flatten().len() <= 3);
    }

    #[test]
    fn serde_round_trip_policy_and_action() {
        let policy = SafetyPolicy::default();
        let back: SafetyPolicy =
            serde_json::from_str(&serde_json::to_string(&policy).unwrap()).unwrap();
        assert_eq!(back, policy);
        let action = Action::click(3, 4);
        let back: Action = serde_json::from_str(&serde_json::to_string(&action).unwrap()).unwrap();
        assert_eq!(back, action);
    }
}

// ---------------------------------------------------------------------------
// Wave19: Operator/CUA depth + Skydive-style live assistance (virtual-first)
// ---------------------------------------------------------------------------
//
// Everything below is proven against the in-memory [`VirtualDesktop`]
// fixture only. Real-desktop input is never injected by this section:
// [`probe_local_desktop_readonly`] reads environment/PATH presence and
// spawns nothing. Live X11/Wayland/Windows execution stays unproven
// until a human runs it on their own desktop.

/// Coordinate transform between the model's screenshot space, logical
/// display pixels, physical (scaled) pixels and multi-monitor desktop
/// coordinates (`origin` = this display's offset in the virtual desktop).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewportTransform {
    pub display: Display,
    pub origin: Point,
    pub model_width: i32,
    pub model_height: i32,
}
impl ViewportTransform {
    pub fn new(display: Display, model_width: i32, model_height: i32) -> Self {
        Self { display, origin: Point::default(), model_width: model_width.max(1), model_height: model_height.max(1) }
    }
    pub fn with_origin(mut self, origin: Point) -> Self { self.origin = origin; self }
    /// Model screenshot pixel -> logical display pixel (clamped).
    pub fn model_to_logical(&self, p: Point) -> Point {
        let x = p.x.clamp(0, self.model_width - 1) as i64 * (self.display.width.max(1) - 1) as i64
            / (self.model_width.max(2) - 1) as i64;
        let y = p.y.clamp(0, self.model_height - 1) as i64 * (self.display.height.max(1) - 1) as i64
            / (self.model_height.max(2) - 1) as i64;
        Point::new(x as i32, y as i32)
    }
    pub fn logical_to_model(&self, p: Point) -> Point {
        let x = p.x.clamp(0, self.display.width.max(1) - 1) as i64 * (self.model_width - 1) as i64
            / (self.display.width.max(2) - 1) as i64;
        let y = p.y.clamp(0, self.display.height.max(1) - 1) as i64 * (self.model_height - 1) as i64
            / (self.display.height.max(2) - 1) as i64;
        Point::new(x as i32, y as i32)
    }
    pub fn logical_to_desktop(&self, p: Point) -> Point {
        Point::new(p.x + self.origin.x, p.y + self.origin.y)
    }
    pub fn desktop_to_logical(&self, p: Point) -> Point {
        Point::new(p.x - self.origin.x, p.y - self.origin.y)
    }
    pub fn model_to_desktop(&self, p: Point) -> Point {
        self.logical_to_desktop(self.model_to_logical(p))
    }
    pub fn logical_to_physical(&self, p: Point) -> Point { self.display.to_physical(p) }
    pub fn physical_to_logical(&self, p: Point) -> Point { self.display.from_physical(p) }
    /// 0..=1000 normalised model coordinates -> logical pixels.
    pub fn normalized_to_logical(&self, nx: i32, ny: i32) -> Point {
        self.display.from_normalized(nx, ny)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptionSource {
    Virtual,
    ScreenshotOnly,
    /// Linux AT-SPI tree (collector unproven; data model only).
    AtSpi,
    /// Windows UI Automation tree (collector unproven; data model only).
    UiAutomation,
    /// macOS AX tree (collector unproven; data model only).
    AxMacOs,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Perception {
    pub source: PerceptionSource,
    pub observation: Observation,
    pub has_screenshot: bool,
    pub has_tree: bool,
    /// Set when a channel is missing (e.g. screenshot without AX tree):
    /// grounding must then rely on vision and say so, never pretend.
    pub degraded_reason: Option<String>,
}

/// Screenshot + accessibility perception abstraction. Real collectors
/// (AT-SPI/UIA/AX) plug in here; only [`VirtualDesktop`] is proven.
pub trait PerceptionBackend {
    fn source(&self) -> PerceptionSource;
    fn perceive(&mut self) -> Result<Perception, String>;
}

impl Observation {
    /// Copy safe to send to a model/log: password values become a length
    /// marker. The original observation is untouched.
    pub fn sanitized(&self) -> Observation {
        fn scrub(n: &mut A11yNode) {
            if n.is_password() {
                if let Some(v) = &n.value {
                    n.value = Some(format!("<redacted:{} chars>", v.chars().count()));
                }
            }
            for c in &mut n.children { scrub(c); }
        }
        let mut copy = self.clone();
        if let Some(root) = &mut copy.root { scrub(root); }
        copy
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence { High, Medium, Low }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GroundingAssessment {
    pub result: GroundingResult,
    pub confidence: Confidence,
    pub score: u32,
    /// Gap to the runner-up; small margin = ambiguity risk.
    pub margin: u32,
    pub requires_confirmation: bool,
}

/// Grounding with an explicit confidence gate: low score or ambiguous
/// matches require human confirmation instead of a guessed click.
pub fn assess_grounding(obs: &Observation, query: &GroundingQuery, min_score: u32) -> GroundingAssessment {
    match ground(obs, query) {
        GroundingResult::Found { candidate } => {
            let score = candidate.score;
            let confidence = if score >= 80 { Confidence::High }
                else if score >= 55 { Confidence::Medium } else { Confidence::Low };
            GroundingAssessment {
                requires_confirmation: score < min_score || confidence == Confidence::Low,
                result: GroundingResult::Found { candidate },
                confidence, score, margin: score,
            }
        }
        GroundingResult::Ambiguous { candidates } => {
            let score = candidates.first().map(|c| c.score).unwrap_or(0);
            let margin = score.saturating_sub(candidates.get(1).map(|c| c.score).unwrap_or(0));
            GroundingAssessment {
                result: GroundingResult::Ambiguous { candidates },
                confidence: Confidence::Low, score, margin, requires_confirmation: true,
            }
        }
        GroundingResult::NotFound { query } => GroundingAssessment {
            result: GroundingResult::NotFound { query },
            confidence: Confidence::Low, score: 0, margin: 0, requires_confirmation: true,
        },
    }
}

/// OpenAI-CUA-style pending safety check: the model/runtime flags a
/// check, and execution is blocked until a human acknowledges *exactly*
/// the pending set (no missing, no extra, no stale ids).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingSafetyCheck {
    pub id: String,
    pub code: String,
    pub message: String,
    pub risk: RiskLevel,
}

pub fn pending_checks_for(action: &Action, obs: &Observation) -> Vec<PendingSafetyCheck> {
    let a = classify(action, Some(obs));
    match a.level {
        RiskLevel::Safe => Vec::new(),
        RiskLevel::Sensitive | RiskLevel::Destructive => vec![PendingSafetyCheck {
            id: format!("chk-{}-{}", action.kind_name(), fingerprint_hex(action.redacted_summary().as_bytes())),
            code: if a.level == RiskLevel::Destructive { "destructive_action".into() } else { "sensitive_action".into() },
            message: a.reasons.join("; "),
            risk: a.level,
        }],
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyAcknowledgement {
    pub check_ids: Vec<String>,
    pub acknowledged_by: String,
}

pub fn verify_acknowledgements(
    pending: &[PendingSafetyCheck],
    ack: Option<&SafetyAcknowledgement>,
) -> Result<(), String> {
    if pending.is_empty() { return Ok(()); }
    let ack = ack.ok_or_else(|| format!("{} pending safety check(s) not acknowledged", pending.len()))?;
    if ack.acknowledged_by.trim().is_empty() {
        return Err("safety acknowledgement has no acknowledger".into());
    }
    let mut want: Vec<&str> = pending.iter().map(|c| c.id.as_str()).collect();
    let mut got: Vec<&str> = ack.check_ids.iter().map(|s| s.as_str()).collect();
    want.sort_unstable(); got.sort_unstable();
    if want != got {
        return Err(format!("safety acknowledgement mismatch: pending {want:?}, acknowledged {got:?}"));
    }
    Ok(())
}

/// One action plus everything that must still be true when it runs:
/// the screen it was planned against, its grounding score and its
/// pending safety checks. Revalidated immediately before execution.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ActionEnvelope {
    pub action: Action,
    /// Structural fingerprint of the observation the action was planned
    /// from; a mismatch means the screen changed (stale) -> refuse.
    #[serde(default)]
    pub expected_fingerprint: Option<String>,
    #[serde(default)]
    pub grounding_score: Option<u32>,
    #[serde(default = "default_min_grounding")]
    pub min_grounding_score: u32,
    #[serde(default)]
    pub pending_checks: Vec<PendingSafetyCheck>,
    #[serde(default)]
    pub acknowledgement: Option<SafetyAcknowledgement>,
}
fn default_min_grounding() -> u32 { 55 }
impl ActionEnvelope {
    pub fn new(action: Action) -> Self {
        Self { action, expected_fingerprint: None, grounding_score: None,
               min_grounding_score: default_min_grounding(),
               pending_checks: Vec::new(), acknowledgement: None }
    }
    pub fn planned_from(mut self, obs: &Observation) -> Self {
        self.expected_fingerprint = Some(obs.structural_fingerprint());
        self.pending_checks = pending_checks_for(&self.action, obs);
        self
    }
    pub fn acknowledge_all(mut self, by: impl Into<String>) -> Self {
        self.acknowledgement = Some(SafetyAcknowledgement {
            check_ids: self.pending_checks.iter().map(|c| c.id.clone()).collect(),
            acknowledged_by: by.into(),
        });
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ControlMode {
    /// Watch only: observe/screenshot/wait, never mutate.
    Watch,
    /// Human confirms before every mutating action.
    ConfirmEach,
    /// Safe actions run; sensitive/destructive still confirm.
    AutoSafe,
    /// Human has taken over: agent mutation is refused until resume.
    HumanTakeover,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionController {
    pub mode: ControlMode,
    pub stopped: bool,
    pub interrupt_requested: bool,
    pub takeover_count: u32,
}
impl Default for SessionController {
    fn default() -> Self {
        Self { mode: ControlMode::ConfirmEach, stopped: false, interrupt_requested: false, takeover_count: 0 }
    }
}
impl SessionController {
    pub fn new(mode: ControlMode) -> Self { Self { mode, ..Default::default() } }
    pub fn takeover(&mut self) {
        self.mode = ControlMode::HumanTakeover;
        self.takeover_count += 1;
    }
    pub fn resume(&mut self, mode: ControlMode) {
        self.mode = mode;
        self.stopped = false;
        self.interrupt_requested = false;
    }
    /// User input has priority: an interrupt cancels pending agent work.
    pub fn request_interrupt(&mut self) { self.interrupt_requested = true; }
    pub fn request_stop(&mut self) { self.stopped = true; self.interrupt_requested = true; }
    pub fn policy(&self, base: &SafetyPolicy) -> SafetyPolicy {
        let mut p = base.clone();
        p.mode = match self.mode {
            ControlMode::Watch | ControlMode::HumanTakeover => RunMode::ObserveOnly,
            ControlMode::ConfirmEach => RunMode::ApproveEach,
            ControlMode::AutoSafe => RunMode::AutoSafe,
        };
        p
    }
    pub fn mutation_block_reason(&self) -> Option<String> {
        if self.stopped { return Some("stopped by user".into()); }
        if self.interrupt_requested { return Some("interrupted by user input (priority)".into()); }
        match self.mode {
            ControlMode::HumanTakeover => Some("human takeover: agent input refused".into()),
            ControlMode::Watch => Some("watch mode: agent input refused".into()),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum GatedOutcome {
    Executed { note: String, after_fingerprint: String },
    Denied { reasons: Vec<String> },
    StaleScreen { expected: String, actual: String },
}

impl GatedOutcome {
    pub fn is_executed(&self) -> bool { matches!(self, GatedOutcome::Executed { .. }) }
}

/// Execute one envelope with full before-action revalidation:
/// control mode -> fresh observe -> stale-screen fingerprint ->
/// grounding confidence -> pending-check acknowledgement -> policy ->
/// human approval (when required) -> perform -> fresh fingerprint.
/// Every stage lands on the monitor timeline; typed text never does.
pub fn execute_envelope(
    base_policy: &SafetyPolicy,
    control: &SessionController,
    executor: &mut dyn Executor,
    approver: &mut dyn Approver,
    envelope: &ActionEnvelope,
    goal: &str,
    timeline: &mut MonitorTimeline,
) -> Result<GatedOutcome, String> {
    let action = &envelope.action;
    let summary = action.redacted_summary();
    timeline.push("before_action", summary.clone());
    if action.is_mutating() {
        if let Some(reason) = control.mutation_block_reason() {
            timeline.push("gate_deny", reason.clone());
            return Ok(GatedOutcome::Denied { reasons: vec![reason] });
        }
    } else if control.stopped {
        timeline.push("gate_deny", "stopped by user");
        return Ok(GatedOutcome::Denied { reasons: vec!["stopped by user".into()] });
    }
    let obs = executor.observe()?;
    timeline.push("revalidate_observe", format!("seq={} fp={}", obs.seq, obs.structural_fingerprint()));
    if let Some(expected) = &envelope.expected_fingerprint {
        let actual = obs.structural_fingerprint();
        if *expected != actual {
            timeline.push("stale_screen", format!("expected {expected} actual {actual}; refusing {summary}"));
            return Ok(GatedOutcome::StaleScreen { expected: expected.clone(), actual });
        }
        timeline.push("fingerprint_ok", actual);
    }
    if let Some(score) = envelope.grounding_score {
        if score < envelope.min_grounding_score {
            let r = format!("grounding confidence {score} below minimum {}", envelope.min_grounding_score);
            timeline.push("gate_deny", r.clone());
            return Ok(GatedOutcome::Denied { reasons: vec![r] });
        }
    }
    // Pending checks are re-derived from the fresh screen and unioned
    // with the envelope's, so a check that appeared since planning
    // cannot be skipped by acknowledging only the old set.
    let mut pending = envelope.pending_checks.clone();
    for c in pending_checks_for(action, &obs) {
        if !pending.iter().any(|p| p.id == c.id) { pending.push(c); }
    }
    if let Err(e) = verify_acknowledgements(&pending, envelope.acknowledgement.as_ref()) {
        timeline.push("pending_check_block", e.clone());
        return Ok(GatedOutcome::Denied { reasons: vec![e] });
    }
    if !pending.is_empty() {
        timeline.push("pending_checks_acknowledged",
            pending.iter().map(|c| c.code.as_str()).collect::<Vec<_>>().join(","));
    }
    let policy = control.policy(base_policy);
    match policy.evaluate(action, &obs) {
        GateDecision::Deny { reasons } => {
            timeline.push("gate_deny", reasons.join("; "));
            Ok(GatedOutcome::Denied { reasons })
        }
        GateDecision::NeedsApproval { assessment } => {
            timeline.push("approval_request",
                format!("{summary} risk={:?} reasons={:?}", assessment.level, assessment.reasons));
            let request = ApprovalRequest {
                goal: goal.to_string(), action_summary: summary.clone(),
                assessment, app: obs.app.clone(), window_title: obs.window_title.clone(),
            };
            match approver.decide(&request) {
                Approval::Deny => {
                    timeline.push("approval_denied", summary);
                    Ok(GatedOutcome::Denied { reasons: vec!["human denied before action".into()] })
                }
                Approval::Approve => {
                    timeline.push("approval_granted", summary);
                    let note = executor.perform(action)?;
                    let after = executor.observe()?;
                    timeline.push("act", note.clone());
                    Ok(GatedOutcome::Executed { note, after_fingerprint: after.structural_fingerprint() })
                }
            }
        }
        GateDecision::Allow { .. } => {
            timeline.push("gate_allow", summary);
            let note = executor.perform(action)?;
            let after = executor.observe()?;
            timeline.push("act", note.clone());
            Ok(GatedOutcome::Executed { note, after_fingerprint: after.structural_fingerprint() })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchReport {
    pub outcomes: Vec<GatedOutcome>,
    pub executed: usize,
    /// Envelopes never attempted (denial/interrupt/stop cut the batch).
    pub cancelled_remaining: usize,
}

pub const MAX_BATCH_ACTIONS: usize = 32;

/// Batched actions (CUA-style): every action is validated up front
/// before anything runs; execution is sequential with full per-action
/// revalidation, stops at the first non-executed outcome, and a user
/// interrupt between actions cancels the remainder (user priority).
pub fn execute_batch(
    base_policy: &SafetyPolicy,
    control: &mut SessionController,
    executor: &mut dyn Executor,
    approver: &mut dyn Approver,
    envelopes: &[ActionEnvelope],
    goal: &str,
    timeline: &mut MonitorTimeline,
) -> Result<BatchReport, String> {
    if envelopes.len() > MAX_BATCH_ACTIONS {
        return Err(format!("batch of {} exceeds {MAX_BATCH_ACTIONS}", envelopes.len()));
    }
    let obs = executor.observe()?;
    for (i, e) in envelopes.iter().enumerate() {
        e.action.validate(obs.display).map_err(|err| format!("batch[{i}] invalid: {err}"))?;
    }
    timeline.push("batch_start", format!("{} actions pre-validated", envelopes.len()));
    let mut outcomes = Vec::new();
    for (i, envelope) in envelopes.iter().enumerate() {
        if control.interrupt_requested || control.stopped {
            timeline.push("batch_interrupted", format!("user priority at {i}/{}", envelopes.len()));
            break;
        }
        let outcome = execute_envelope(base_policy, control, executor, approver, envelope, goal, timeline)?;
        let executed = outcome.is_executed();
        outcomes.push(outcome);
        if !executed {
            timeline.push("batch_stop", format!("stopped at {i}: not executed"));
            break;
        }
    }
    let executed = outcomes.iter().filter(|o| o.is_executed()).count();
    let cancelled_remaining = envelopes.len() - outcomes.len();
    timeline.push("batch_end", format!("executed={executed} cancelled={cancelled_remaining}"));
    Ok(BatchReport { outcomes, executed, cancelled_remaining })
}

/// No-progress detection with escalating recovery: repeated actions
/// that leave the structural fingerprint unchanged escalate from
/// re-screenshot -> re-ground -> ask human -> abort.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryStep { ReScreenshot, ReGround, AskHuman, Abort }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "progress", rename_all = "snake_case")]
pub enum ProgressVerdict {
    Progress,
    NoProgress { unchanged_actions: u32, recovery: RecoveryStep },
}

#[derive(Debug, Clone, Default)]
pub struct ProgressTracker {
    last_fingerprint: Option<String>,
    unchanged: u32,
}
impl ProgressTracker {
    pub fn new() -> Self { Self::default() }
    pub fn observe(&mut self, fingerprint: &str) -> ProgressVerdict {
        match &self.last_fingerprint {
            Some(last) if last == fingerprint => {
                self.unchanged += 1;
                let recovery = match self.unchanged {
                    1 => RecoveryStep::ReScreenshot,
                    2 => RecoveryStep::ReGround,
                    3 => RecoveryStep::AskHuman,
                    _ => RecoveryStep::Abort,
                };
                ProgressVerdict::NoProgress { unchanged_actions: self.unchanged, recovery }
            }
            _ => {
                self.last_fingerprint = Some(fingerprint.to_string());
                self.unchanged = 0;
                ProgressVerdict::Progress
            }
        }
    }
}

/// Read-only local desktop probe: environment + tool presence only.
/// Spawns nothing, captures nothing, injects no input — ever.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DesktopProbe {
    pub session: LinuxSession,
    pub display_env_present: bool,
    pub wayland_env_present: bool,
    pub tools_present: Vec<String>,
    pub input_injection_attempted: bool,
    pub note: String,
}
pub fn probe_local_desktop_readonly() -> DesktopProbe {
    let tools = ["xdotool", "ydotool", "grim", "scrot"]
        .iter().filter(|t| tool_on_path(t)).map(|t| t.to_string()).collect();
    DesktopProbe {
        session: detect_linux_session_from_env(),
        display_env_present: std::env::var_os("DISPLAY").map(|v| !v.is_empty()).unwrap_or(false),
        wayland_env_present: std::env::var_os("WAYLAND_DISPLAY").map(|v| !v.is_empty()).unwrap_or(false),
        tools_present: tools,
        input_injection_attempted: false,
        note: "read-only probe: env/PATH presence only; no process spawned, no screenshot, no input".into(),
    }
}

// --- Virtual desktop fixture (the proven "live" scenario) ------------------

/// Rich in-memory desktop: focus, buttons with effects, checkbox,
/// double-click open, right-click menu, drag-movable card, scroll
/// offsets, masked password field, virtual clock (Wait never sleeps).
/// This is the fixture every wave19 behavior is demonstrated against;
/// it touches no real desktop.
#[derive(Debug, Clone)]
pub struct VirtualDesktop {
    pub observation: Observation,
    pub cursor: Point,
    pub user_cursor: Point,
    pub scroll_x: i32,
    pub scroll_y: i32,
    pub click_counts: HashMap<String, u32>,
    pub performed: Vec<Action>,
    pub clock_ms: u64,
    seq: u64,
}
impl VirtualDesktop {
    pub fn fixture() -> Self {
        let display = Display { width: 1280, height: 800, scale_milli: 1500 };
        let root = A11yNode::new("root", "window", "Virtual Editor").with_children(vec![
            A11yNode::new("title", "textbox", "Title").with_bounds(Rect::new(40, 40, 360, 34)),
            A11yNode::new("password", "password", "Password").with_bounds(Rect::new(40, 90, 360, 34)),
            A11yNode::new("notes", "textbox", "Notes").with_bounds(Rect::new(40, 140, 360, 90)),
            A11yNode::new("save", "button", "Save").with_bounds(Rect::new(40, 250, 110, 36)),
            A11yNode::new("send", "button", "Send").with_bounds(Rect::new(170, 250, 110, 36)),
            A11yNode::new("share", "button", "Share").with_bounds(Rect::new(300, 250, 110, 36)),
            A11yNode::new("delete", "button", "Delete file").with_bounds(Rect::new(430, 250, 140, 36)),
            A11yNode::new("subscribe", "checkbox", "Subscribe").with_bounds(Rect::new(40, 310, 160, 28)),
            A11yNode::new("file", "listitem", "report.txt").with_bounds(Rect::new(40, 360, 240, 30)),
            A11yNode::new("card", "group", "Card").with_bounds(Rect::new(640, 120, 180, 110)),
            A11yNode::new("status", "label", "Ready").with_bounds(Rect::new(40, 740, 600, 28)),
        ]);
        let mut obs = Observation::new(0, display);
        obs.app = Some("Virtual Editor".into());
        obs.window_title = Some("Virtual Editor - untitled".into());
        obs.root = Some(root);
        let mut vd = Self {
            observation: obs, cursor: Point::new(0, 0), user_cursor: Point::new(900, 600),
            scroll_x: 0, scroll_y: 0, click_counts: HashMap::new(),
            performed: Vec::new(), clock_ms: 0, seq: 0,
        };
        vd.set_value("subscribe", "false");
        vd.refresh();
        vd
    }
    fn refresh(&mut self) {
        self.seq += 1;
        self.observation.seq = self.seq;
        self.observation.ts_ms = self.clock_ms as u128;
        let seed = format!("virt:{}:{}", self.seq, self.observation.structural_fingerprint());
        self.observation.screenshot = Some(ScreenshotMeta::synthetic(
            format!("virt-{}", self.seq), self.observation.display, &seed));
    }
    fn set_status(&mut self, text: &str) {
        if let Some(root) = &mut self.observation.root {
            if let Some(n) = root.find_mut("status") { n.name = text.to_string(); }
        }
    }
    fn set_value(&mut self, id: &str, value: &str) {
        if let Some(root) = &mut self.observation.root {
            if let Some(n) = root.find_mut(id) { n.value = Some(value.to_string()); }
        }
    }
    pub fn status(&self) -> String {
        self.observation.nodes().into_iter().find(|n| n.id == "status")
            .map(|n| n.name.clone()).unwrap_or_default()
    }
    pub fn value_of(&self, id: &str) -> Option<String> {
        self.observation.nodes().into_iter().find(|n| n.id == id)
            .and_then(|n| n.display_value())
    }
    fn activate(&mut self, id: &str, count: u32, button: MouseButton) {
        *self.click_counts.entry(id.to_string()).or_insert(0) += count;
        match (id, button) {
            (_, MouseButton::Right) => self.set_status(&format!("Context menu: {id}")),
            ("save", _) => self.set_status("Saved"),
            ("send", _) => self.set_status("Sent"),
            ("share", _) => self.set_status("Shared"),
            ("delete", _) => {
                if let Some(root) = &mut self.observation.root {
                    root.children.retain(|n| n.id != "file");
                }
                self.set_status("Deleted report.txt");
            }
            ("subscribe", _) => {
                let cur = self.value_of("subscribe").unwrap_or_else(|| "false".into());
                let next = if cur == "true" { "false" } else { "true" };
                self.set_value("subscribe", next);
                self.set_status(&format!("Subscribe={next}"));
            }
            ("file", _) if count >= 2 => {
                self.observation.window_title = Some("Virtual Editor - report.txt".into());
                self.set_status("Opened report.txt");
            }
            ("file", _) => self.set_status("Selected report.txt"),
            _ => {}
        }
    }
}
impl Executor for VirtualDesktop {
    fn name(&self) -> &'static str { "virtual-desktop" }
    fn observe(&mut self) -> Result<Observation, String> {
        self.refresh();
        Ok(self.observation.clone())
    }
    fn perform(&mut self, action: &Action) -> Result<String, String> {
        action.validate(self.observation.display)?;
        match action {
            Action::Click { point, button, count, .. } => {
                self.cursor = *point;
                if let Some(id) = self.observation.node_at(*point).map(|n| n.id.clone()) {
                    if id != "root" {
                        if let Some(root) = &mut self.observation.root {
                            root.clear_focus();
                            if let Some(n) = root.find_mut(&id) { n.focused = true; }
                        }
                        self.activate(&id, *count, *button);
                    }
                }
            }
            Action::Move { point } => self.cursor = *point,
            Action::Drag { path, .. } => {
                let (first, last) = (path[0], *path.last().unwrap());
                self.cursor = last;
                if let Some(id) = self.observation.node_at(first).map(|n| n.id.clone()) {
                    if id == "card" {
                        if let Some(root) = &mut self.observation.root {
                            if let Some(n) = root.find_mut("card") {
                                if let Some(b) = &mut n.bounds {
                                    b.x += last.x - first.x;
                                    b.y += last.y - first.y;
                                }
                            }
                        }
                        self.set_status(&format!("Card moved to {},{}", last.x, last.y));
                    }
                }
            }
            Action::Type { text, sensitive } => {
                let focused = self.observation.focused_node().map(|n| (n.id.clone(), n.is_password()));
                match focused {
                    Some((id, is_pw)) => {
                        if let Some(root) = &mut self.observation.root {
                            if let Some(n) = root.find_mut(&id) {
                                let stored = if *sensitive || is_pw {
                                    "*".repeat(text.chars().count())
                                } else { text.clone() };
                                n.value = Some(format!("{}{}", n.value.take().unwrap_or_default(), stored));
                            }
                        }
                    }
                    None => return Err("type with no focused field".into()),
                }
            }
            Action::Key { keys } => {
                let ks = normalized_keys(keys);
                if ks == ["tab"] {
                    let ids: Vec<String> = self.observation.nodes().into_iter()
                        .filter(|n| n.enabled && n.visible && n.bounds.is_some() && n.id != "root")
                        .map(|n| n.id.clone()).collect();
                    if !ids.is_empty() {
                        let cur = self.observation.focused_node().map(|n| n.id.clone());
                        let idx = cur.and_then(|c| ids.iter().position(|i| *i == c))
                            .map(|i| (i + 1) % ids.len()).unwrap_or(0);
                        if let Some(root) = &mut self.observation.root {
                            root.clear_focus();
                            if let Some(n) = root.find_mut(&ids[idx]) { n.focused = true; }
                        }
                    }
                } else if ks == ["escape"] {
                    if let Some(root) = &mut self.observation.root { root.clear_focus(); }
                    self.set_status("Focus cleared");
                } else if ks == ["enter"] {
                    if let Some(id) = self.observation.focused_node().map(|n| n.id.clone()) {
                        self.activate(&id, 1, MouseButton::Left);
                    }
                } else if ks.iter().any(|k| k == "ctrl") && ks.iter().any(|k| k == "s") {
                    self.set_status("Saved (ctrl+s)");
                }
            }
            Action::Scroll { point, delta_x, delta_y } => {
                self.cursor = *point;
                self.scroll_x += delta_x;
                self.scroll_y += delta_y;
                self.set_status(&format!("Scrolled {},{}", self.scroll_x, self.scroll_y));
            }
            Action::Wait { ms } => { self.clock_ms += ms; }
            Action::Screenshot => {}
            Action::LaunchApp { app_id } => {
                self.observation.app = Some(app_id.clone());
                self.set_status(&format!("Launched {app_id}"));
            }
        }
        self.performed.push(action.clone());
        self.refresh();
        Ok(format!("virtual: {}", action.redacted_summary()))
    }
}
impl PerceptionBackend for VirtualDesktop {
    fn source(&self) -> PerceptionSource { PerceptionSource::Virtual }
    fn perceive(&mut self) -> Result<Perception, String> {
        let observation = self.observe()?;
        Ok(Perception {
            source: PerceptionSource::Virtual,
            has_screenshot: observation.screenshot.is_some(),
            has_tree: observation.root.is_some(),
            degraded_reason: None,
            observation,
        })
    }
}

// --- Privacy, permissions ---------------------------------------------------

/// No-retention by default: video frames, audio and screenshots are
/// processed in memory and dropped; only metadata/fingerprints remain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivacyPolicy {
    pub retain_video: bool,
    pub retain_audio: bool,
    pub retain_screenshots: bool,
    pub redact_sensitive: bool,
}
impl Default for PrivacyPolicy {
    fn default() -> Self {
        Self { retain_video: false, retain_audio: false, retain_screenshots: false, redact_sensitive: true }
    }
}
impl PrivacyPolicy {
    /// Returns the payload only if retention was explicitly enabled.
    pub fn admit_video_payload(&self, payload: Vec<u8>) -> Option<Vec<u8>> {
        if self.retain_video { Some(payload) } else { None }
    }
    pub fn admit_audio_payload(&self, payload: Vec<u8>) -> Option<Vec<u8>> {
        if self.retain_audio { Some(payload) } else { None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum PermissionState { Granted, Denied, #[default] NotRequested }

/// Screen, accessibility and microphone are separate permissions;
/// each capability checks its own and fails closed naming which.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct PermissionSet {
    pub screen: PermissionState,
    pub accessibility: PermissionState,
    pub microphone: PermissionState,
}
impl PermissionSet {
    pub fn all_granted() -> Self {
        Self { screen: PermissionState::Granted, accessibility: PermissionState::Granted,
               microphone: PermissionState::Granted }
    }
    fn require(state: PermissionState, what: &str) -> Result<(), String> {
        match state {
            PermissionState::Granted => Ok(()),
            PermissionState::Denied => Err(format!("{what} permission denied")),
            PermissionState::NotRequested => Err(format!("{what} permission not requested yet")),
        }
    }
    pub fn require_screen(&self) -> Result<(), String> { Self::require(self.screen, "screen") }
    pub fn require_accessibility(&self) -> Result<(), String> { Self::require(self.accessibility, "accessibility") }
    pub fn require_microphone(&self) -> Result<(), String> { Self::require(self.microphone, "microphone") }
}

// --- Live frame stream --------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameMeta {
    pub seq: u64,
    pub ts_ms: u64,
    pub width: i32,
    pub height: i32,
    pub fingerprint: String,
    pub byte_len: usize,
    pub cursor: Point,
    /// Action in progress when the frame was captured (frames flow
    /// *during* actions, not only between them).
    pub during_action: Option<String>,
    pub retained: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backpressure { DropOldest, DropNewest }

/// Bounded live frame stream with backpressure and fps accounting.
/// Payloads are dropped unless privacy policy explicitly retains video.
#[derive(Debug, Clone)]
pub struct FrameStream {
    pub capacity: usize,
    pub target_fps: u32,
    pub backpressure: Backpressure,
    pub privacy: PrivacyPolicy,
    queue: VecDeque<FrameMeta>,
    pub produced: u64,
    pub dropped: u64,
    first_ts_ms: Option<u64>,
    last_ts_ms: Option<u64>,
    retained_payloads: Vec<Vec<u8>>,
}
impl FrameStream {
    pub fn new(capacity: usize, target_fps: u32) -> Self {
        Self { capacity: capacity.max(1), target_fps: target_fps.max(1),
               backpressure: Backpressure::DropOldest, privacy: PrivacyPolicy::default(),
               queue: VecDeque::new(), produced: 0, dropped: 0,
               first_ts_ms: None, last_ts_ms: None, retained_payloads: Vec::new() }
    }
    pub fn frame_interval_ms(&self) -> u64 { (1000 / self.target_fps.max(1)) as u64 }
    pub fn push(&mut self, mut frame: FrameMeta, payload: Option<Vec<u8>>) -> bool {
        self.produced += 1;
        if self.first_ts_ms.is_none() { self.first_ts_ms = Some(frame.ts_ms); }
        self.last_ts_ms = Some(frame.ts_ms);
        frame.retained = false;
        if let Some(bytes) = payload {
            if let Some(kept) = self.privacy.admit_video_payload(bytes) {
                frame.retained = true;
                self.retained_payloads.push(kept);
            }
        }
        if self.queue.len() >= self.capacity {
            self.dropped += 1;
            match self.backpressure {
                Backpressure::DropOldest => { self.queue.pop_front(); }
                Backpressure::DropNewest => return false,
            }
        }
        self.queue.push_back(frame);
        true
    }
    pub fn poll(&mut self) -> Option<FrameMeta> { self.queue.pop_front() }
    pub fn queued(&self) -> usize { self.queue.len() }
    pub fn retained_payload_count(&self) -> usize { self.retained_payloads.len() }
    /// Measured fps from frame timestamps (not the target).
    pub fn measured_fps(&self) -> f64 {
        match (self.first_ts_ms, self.last_ts_ms, self.produced) {
            (Some(first), Some(last), n) if last > first && n > 1 =>
                (n - 1) as f64 * 1000.0 / (last - first) as f64,
            _ => 0.0,
        }
    }
}

impl VirtualDesktop {
    fn emit_frame(&mut self, stream: &mut FrameStream, during: Option<&str>) {
        let fp = fingerprint_hex(format!("frame:{}:{}:{}", self.clock_ms, self.cursor.x, self.cursor.y).as_bytes());
        stream.push(FrameMeta {
            seq: stream.produced + 1, ts_ms: self.clock_ms,
            width: self.observation.display.width, height: self.observation.display.height,
            fingerprint: fp, byte_len: 0, cursor: self.cursor,
            during_action: during.map(|s| s.to_string()), retained: false,
        }, Some(b"synthetic-pixels".to_vec()));
    }
    /// Perform an action while streaming frames before/during/after it,
    /// interpolating the agent cursor at the chosen action speed.
    /// Virtual clock advances; nothing sleeps and no payload is retained
    /// under the default privacy policy.
    pub fn perform_streaming(
        &mut self, action: &Action, stream: &mut FrameStream, speed: ActionSpeed,
    ) -> Result<String, String> {
        let kind = action.kind_name();
        self.emit_frame(stream, None);
        let path: Vec<Point> = match action {
            Action::Move { point } | Action::Click { point, .. } | Action::Scroll { point, .. } =>
                interpolate_path(&[self.cursor, *point], speed.interpolation_steps()),
            Action::Drag { path, .. } => interpolate_path(path, speed.interpolation_steps()),
            _ => Vec::new(),
        };
        for p in path {
            self.cursor = p;
            self.clock_ms += stream.frame_interval_ms();
            self.emit_frame(stream, Some(kind));
        }
        if path_is_empty(action) {
            self.clock_ms += speed.duration_ms(action);
            self.emit_frame(stream, Some(kind));
        }
        let note = self.perform(action)?;
        self.clock_ms += stream.frame_interval_ms();
        self.emit_frame(stream, None);
        Ok(note)
    }
}
fn path_is_empty(action: &Action) -> bool {
    !matches!(action, Action::Move { .. } | Action::Click { .. } | Action::Scroll { .. } | Action::Drag { .. })
}

// --- Cursor, speeds, overlay, guide-vs-do ------------------------------------

/// How fast the *hands* move. Independent of model thinking speed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ActionSpeed { Deliberate, #[default] Balanced, Fast }
impl ActionSpeed {
    pub fn interpolation_steps(&self) -> usize {
        match self { ActionSpeed::Deliberate => 12, ActionSpeed::Balanced => 6, ActionSpeed::Fast => 2 }
    }
    pub fn duration_ms(&self, action: &Action) -> u64 {
        let base = match self { ActionSpeed::Deliberate => 900, ActionSpeed::Balanced => 450, ActionSpeed::Fast => 150 };
        match action {
            Action::Type { text, .. } => base + text.chars().count() as u64 * match self {
                ActionSpeed::Deliberate => 60, ActionSpeed::Balanced => 30, ActionSpeed::Fast => 8,
            },
            Action::Wait { ms } => *ms,
            _ => base,
        }
    }
}

/// How long the *model* may think. Separate knob from [`ActionSpeed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ModelSpeed { Deliberate, #[default] Balanced, Fast }
impl ModelSpeed {
    pub fn thinking_budget_ms(&self) -> u64 {
        match self { ModelSpeed::Deliberate => 30_000, ModelSpeed::Balanced => 12_000, ModelSpeed::Fast => 4_000 }
    }
}

/// The agent's own visible cursor, distinct from the user's cursor so
/// the human always sees who is pointing where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentCursor {
    pub point: Point,
    pub visible: bool,
    pub label: String,
}
impl Default for AgentCursor {
    fn default() -> Self { Self { point: Point::default(), visible: true, label: "agent".into() } }
}

pub fn interpolate_path(path: &[Point], steps: usize) -> Vec<Point> {
    if path.len() < 2 || steps == 0 { return path.to_vec(); }
    let mut out = Vec::new();
    for seg in path.windows(2) {
        for i in 1..=steps {
            let t = i as i64;
            out.push(Point::new(
                (seg[0].x as i64 + (seg[1].x - seg[0].x) as i64 * t / steps as i64) as i32,
                (seg[0].y as i64 + (seg[1].y - seg[0].y) as i64 * t / steps as i64) as i32,
            ));
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AnnotationKind {
    Pointer,
    Circle,
    Arrow,
    Drawing { path: Vec<Point> },
    Note,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotation {
    pub id: u64,
    pub kind: AnnotationKind,
    pub at: Point,
    pub radius: i32,
    pub label: String,
    /// Hovering reveals an X close button (Skydive-style dismissal).
    pub hover_close: bool,
    pub created_ms: u64,
    pub expires_ms: Option<u64>,
}
impl Annotation {
    /// The hover X button bounds (top-right of the annotation).
    pub fn close_button_bounds(&self) -> Rect {
        Rect::new(self.at.x + self.radius, self.at.y - self.radius - 18, 18, 18)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Overlay {
    pub annotations: Vec<Annotation>,
    next_id: u64,
}
impl Overlay {
    pub fn add(&mut self, kind: AnnotationKind, at: Point, label: impl Into<String>, now_ms: u64) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.annotations.push(Annotation {
            id, kind, at, radius: 26, label: label.into(),
            hover_close: true, created_ms: now_ms, expires_ms: None,
        });
        id
    }
    pub fn clear(&mut self) { self.annotations.clear(); }
    pub fn clear_expired(&mut self, now_ms: u64) {
        self.annotations.retain(|a| a.expires_ms.map(|e| e > now_ms).unwrap_or(true));
    }
    /// Annotation whose hover-X is under `point`, if any.
    pub fn hover_close_target(&self, point: Point) -> Option<u64> {
        self.annotations.iter().rev()
            .find(|a| a.hover_close && a.close_button_bounds().contains(point))
            .map(|a| a.id)
    }
    /// Clicking the hover X dismisses exactly that annotation.
    pub fn click(&mut self, point: Point) -> bool {
        match self.hover_close_target(point) {
            Some(id) => { self.annotations.retain(|a| a.id != id); true }
            None => false,
        }
    }
    pub fn render_lines(&self) -> Vec<String> {
        self.annotations.iter().map(|a| format!(
            "#{} {:?} at {},{} {:?}", a.id, a.kind, a.at.x, a.at.y, a.label)).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AssistMode {
    /// Show/annotate/explain only; never execute.
    Guide,
    /// Execute through the full safety gate.
    #[default]
    Do,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Guidance {
    pub instruction: String,
    pub annotation_id: Option<u64>,
    pub executed: bool,
}

/// Guide mode: annotate the target and tell the human what to do.
/// Executes nothing — the desktop fingerprint must not change.
pub fn guide_action(overlay: &mut Overlay, action: &Action, obs: &Observation, now_ms: u64) -> Guidance {
    let target = action.target_point()
        .and_then(|p| obs.node_at(p).map(|n| (p, n.name.clone())));
    let (point, name) = match target {
        Some((p, n)) => (p, n),
        None => (action.target_point().unwrap_or_default(), String::new()),
    };
    let instruction = match action {
        Action::Click { count, .. } if *count >= 2 =>
            format!("Double-click {name:?} here"),
        Action::Click { .. } => format!("Click {name:?} here"),
        Action::Type { text, sensitive } => format!(
            "Type {} characters{} into the focused field",
            text.chars().count(), if *sensitive { " (sensitive, not shown)" } else { "" }),
        Action::Scroll { delta_y, .. } => format!("Scroll {} here", if *delta_y > 0 { "down" } else { "up" }),
        other => format!("Next: {}", other.redacted_summary()),
    };
    let annotation_id = if action.target_point().is_some() {
        Some(overlay.add(AnnotationKind::Circle, point, instruction.clone(), now_ms))
    } else { None };
    Guidance { instruction, annotation_id, executed: false }
}

// --- Incremental instruction, redirect, stop, shortcuts ----------------------

/// Voice/text instruction arriving incrementally: the first complete
/// clause becomes an executable step *before* the full request has
/// arrived; a mid-task redirect cancels queued steps (user priority).
/// Audio payloads are never retained (transcript text only).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstructionStream {
    buffer: String,
    pending: VecDeque<String>,
    pub goal: String,
    pub redirects: u32,
    pub audio_payloads_retained: usize,
}
impl InstructionStream {
    pub fn new() -> Self { Self::default() }
    fn drain_clauses(&mut self) -> Vec<String> {
        let mut ready = Vec::new();
        loop {
            // A clause ends at ';'/newline, or '.' followed by space/end
            // (so "report.txt" never splits an instruction).
            let bytes = self.buffer.as_bytes();
            let cut = self.buffer.char_indices()
                .find(|(i, c)| match c {
                    ';' | '\n' => true,
                    '.' => bytes.get(i + 1).map(|b| b.is_ascii_whitespace()).unwrap_or(true),
                    _ => false,
                })
                .map(|(i, c)| (i, c.len_utf8()));
            match cut {
                Some((i, len)) => {
                    let clause: String = self.buffer.drain(..i + len).collect();
                    let clause = clause.trim().trim_end_matches(['.', ';']).trim().to_string();
                    if !clause.is_empty() {
                        self.pending.push_back(clause.clone());
                        ready.push(clause);
                    }
                }
                None => break,
            }
        }
        ready
    }
    /// Feed a text chunk; returns steps that became ready from it.
    pub fn push_text_chunk(&mut self, chunk: &str) -> Vec<String> {
        if self.goal.is_empty() { self.goal = chunk.trim().to_string(); }
        self.buffer.push_str(chunk);
        self.drain_clauses()
    }
    /// Feed a voice transcript chunk. The audio payload is dropped
    /// unless retention was explicitly enabled in the privacy policy.
    pub fn push_voice_chunk(
        &mut self, transcript: &str, audio_payload: Vec<u8>, privacy: &PrivacyPolicy, is_final: bool,
    ) -> Vec<String> {
        if privacy.admit_audio_payload(audio_payload).is_some() {
            self.audio_payloads_retained += 1;
        }
        let mut ready = self.push_text_chunk(transcript);
        if is_final { ready.extend(self.finish()); }
        ready
    }
    /// Flush any trailing partial clause as the last step.
    pub fn finish(&mut self) -> Vec<String> {
        let rest = self.buffer.trim().to_string();
        self.buffer.clear();
        if rest.is_empty() { Vec::new() } else {
            self.pending.push_back(rest.clone());
            vec![rest]
        }
    }
    pub fn next_step(&mut self) -> Option<String> { self.pending.pop_front() }
    pub fn pending_count(&self) -> usize { self.pending.len() }
    /// Mid-task redirect: queued steps and the partial buffer are
    /// cancelled, the new instruction becomes the goal. Returns how
    /// many queued steps were cancelled.
    pub fn redirect(&mut self, new_instruction: &str) -> usize {
        let cancelled = self.pending.len();
        self.pending.clear();
        self.buffer.clear();
        self.goal = new_instruction.trim().to_string();
        self.redirects += 1;
        self.push_text_chunk(new_instruction);
        cancelled
    }
}

/// Stop detection: explicit Stop, or Esc pressed twice within 1s —
/// but Esc inside a text field just leaves the field, so it never
/// counts toward the double-Esc stop there.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StopDetector {
    last_esc_ms: Option<u64>,
    pub stopped: bool,
}
impl StopDetector {
    pub fn new() -> Self { Self::default() }
    pub fn feed_escape(&mut self, now_ms: u64, in_text_field: bool) -> bool {
        if in_text_field {
            self.last_esc_ms = None;
            return false;
        }
        match self.last_esc_ms {
            Some(last) if now_ms.saturating_sub(last) <= 1000 => {
                self.stopped = true;
                self.last_esc_ms = None;
                true
            }
            _ => { self.last_esc_ms = Some(now_ms); false }
        }
    }
    pub fn feed_key(&mut self, key: &str, now_ms: u64, in_text_field: bool) -> bool {
        if key.eq_ignore_ascii_case("escape") || key.eq_ignore_ascii_case("esc") {
            self.feed_escape(now_ms, in_text_field)
        } else { false }
    }
    pub fn stop_now(&mut self) { self.stopped = true; }
    pub fn reset(&mut self) { self.stopped = false; self.last_esc_ms = None; }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShortcutAction { Open, Minimize, Toggle, Stop }

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ShortcutBinding {
    pub keys: Vec<String>,
    pub action: ShortcutAction,
}
impl ShortcutBinding {
    pub fn parse(spec: &str, action: ShortcutAction) -> Result<Self, String> {
        let keys: Vec<String> = spec.split('+').map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| !k.is_empty()).collect();
        if keys.len() < 2 { return Err("shortcut needs a modifier plus a key".into()); }
        validate_keys(&keys)?;
        Ok(Self { keys: normalized_keys(&keys), action })
    }
    pub fn matches(&self, chord: &[String]) -> bool {
        let mut a = self.keys.clone();
        let mut b = normalized_keys(chord);
        a.sort(); b.sort();
        a == b
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AssistantWindow {
    pub open: bool,
    pub minimized: bool,
}
impl Default for AssistantWindow {
    fn default() -> Self { Self { open: false, minimized: false } }
}
impl AssistantWindow {
    pub fn apply(&mut self, action: ShortcutAction) {
        match action {
            ShortcutAction::Open => { self.open = true; self.minimized = false; }
            ShortcutAction::Minimize => { if self.open { self.minimized = true; } }
            ShortcutAction::Toggle => {
                if !self.open { self.open = true; self.minimized = false; }
                else { self.minimized = !self.minimized; }
            }
            ShortcutAction::Stop => {}
        }
    }
}

// --- Sensitive review pause, safeguard, custom instructions, budget ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensitiveCategory { Send, Delete, Share, Pay, Submit, Other }

pub fn sensitive_category(action: &Action, obs: &Observation) -> Option<SensitiveCategory> {
    let name = action.target_point()
        .and_then(|p| obs.node_at(p)).map(|n| n.name.to_ascii_lowercase())
        .unwrap_or_default();
    let cat = if name.contains("delete") || name.contains("remove") || name.contains("erase") {
        Some(SensitiveCategory::Delete)
    } else if name.contains("send") { Some(SensitiveCategory::Send) }
    else if name.contains("share") { Some(SensitiveCategory::Share) }
    else if name.contains("pay") || name.contains("checkout") || name.contains("purchase") {
        Some(SensitiveCategory::Pay)
    } else if name.contains("submit") || name.contains("confirm") || name.contains("publish") {
        Some(SensitiveCategory::Submit)
    } else { None };
    if cat.is_some() { return cat; }
    match classify(action, Some(obs)).level {
        RiskLevel::Safe => None,
        _ => Some(SensitiveCategory::Other),
    }
}

/// Seconds-long review pause before send/delete/share-class actions:
/// the action is shown, a countdown runs, the human can cancel; only
/// after the pause *and* approval may it execute. Virtual-clock based
/// so tests/scenarios never sleep.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPolicy {
    pub send_secs: u64,
    pub delete_secs: u64,
    pub share_secs: u64,
    pub other_secs: u64,
}
impl Default for ReviewPolicy {
    fn default() -> Self { Self { send_secs: 5, delete_secs: 5, share_secs: 5, other_secs: 3 } }
}
impl ReviewPolicy {
    pub fn pause_secs(&self, cat: SensitiveCategory) -> u64 {
        match cat {
            SensitiveCategory::Send => self.send_secs,
            SensitiveCategory::Delete => self.delete_secs,
            SensitiveCategory::Share => self.share_secs,
            _ => self.other_secs,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewPause {
    pub category: SensitiveCategory,
    pub started_ms: u64,
    pub pause_ms: u64,
    pub cancelled: bool,
}
impl ReviewPause {
    pub fn begin(category: SensitiveCategory, policy: &ReviewPolicy, now_ms: u64) -> Self {
        Self { category, started_ms: now_ms, pause_ms: policy.pause_secs(category) * 1000, cancelled: false }
    }
    pub fn remaining_ms(&self, now_ms: u64) -> u64 {
        (self.started_ms + self.pause_ms).saturating_sub(now_ms)
    }
    pub fn is_ready(&self, now_ms: u64) -> bool {
        !self.cancelled && self.remaining_ms(now_ms) == 0
    }
    pub fn cancel(&mut self) { self.cancelled = true; }
    pub fn require_ready(&self, now_ms: u64) -> Result<(), String> {
        if self.cancelled { return Err("review pause cancelled by user".into()); }
        let left = self.remaining_ms(now_ms);
        if left > 0 {
            return Err(format!("sensitive {:?} review pause: {left}ms remaining", self.category));
        }
        Ok(())
    }
}

/// User's standing custom instructions, enforced as a gate (not just
/// prompt text): forbidden keywords deny, confirm keywords force review.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomInstructions {
    pub rules: Vec<String>,
    pub forbidden_keywords: Vec<String>,
    pub always_confirm_keywords: Vec<String>,
}
impl CustomInstructions {
    pub fn check(&self, action: &Action, obs: &Observation) -> Option<String> {
        let hay = format!("{} {}",
            action.redacted_summary().to_ascii_lowercase(),
            action.target_point().and_then(|p| obs.node_at(p))
                .map(|n| n.name.to_ascii_lowercase()).unwrap_or_default());
        for kw in &self.forbidden_keywords {
            if hay.contains(&kw.to_ascii_lowercase()) {
                return Some(format!("custom instruction forbids {kw:?}"));
            }
        }
        None
    }
    pub fn forces_confirm(&self, action: &Action, obs: &Observation) -> bool {
        let hay = format!("{} {}",
            action.redacted_summary().to_ascii_lowercase(),
            action.target_point().and_then(|p| obs.node_at(p))
                .map(|n| n.name.to_ascii_lowercase()).unwrap_or_default());
        self.always_confirm_keywords.iter().any(|kw| hay.contains(&kw.to_ascii_lowercase()))
    }
    pub fn render_for_planner(&self) -> String {
        let mut out = String::from("Custom instructions (enforced):\n");
        for r in &self.rules { out.push_str(&format!("- {r}\n")); }
        for k in &self.forbidden_keywords { out.push_str(&format!("- never: {k}\n")); }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verdict", rename_all = "snake_case")]
pub enum SafeguardVerdict {
    Allow,
    Block { reasons: Vec<String> },
}
impl SafeguardVerdict {
    pub fn is_blocked(&self) -> bool { matches!(self, SafeguardVerdict::Block { .. }) }
}

fn looks_like_secret(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    if lower.contains("password is") || lower.contains("password:") { return Some("password disclosure"); }
    if lower.contains("sk-") && text.len() > 20 { return Some("api-key-like token"); }
    if lower.contains("begin private key") || lower.contains("begin rsa") { return Some("private key"); }
    let digits: usize = text.chars().filter(|c| c.is_ascii_digit()).count();
    let digit_run = text.split(|c: char| !c.is_ascii_digit() && c != ' ' && c != '-')
        .any(|run| run.chars().filter(|c| c.is_ascii_digit()).count() >= 15);
    if digits >= 15 && digit_run { return Some("payment-card-like number"); }
    None
}

/// Real-time safeguard checked *before speaking*: secrets never get
/// said aloud or written to the timeline.
pub fn safeguard_say(text: &str) -> SafeguardVerdict {
    match looks_like_secret(text) {
        Some(what) => SafeguardVerdict::Block { reasons: vec![format!("blocked before speaking: {what}")] },
        None => SafeguardVerdict::Allow,
    }
}

/// Real-time safeguard checked *before acting*: custom-instruction
/// violations, secrets typed into non-password fields, and targets
/// whose on-screen text tries to instruct the agent (screen content
/// is data, never permission) are blocked.
pub fn safeguard_do(action: &Action, obs: &Observation, custom: &CustomInstructions) -> SafeguardVerdict {
    let mut reasons = Vec::new();
    if let Some(r) = custom.check(action, obs) { reasons.push(r); }
    if let Action::Type { text, sensitive } = action {
        let into_password = obs.focused_node().map(|n| n.is_password()).unwrap_or(false);
        if !into_password {
            if let Some(what) = looks_like_secret(text) {
                reasons.push(format!("blocked before typing: {what} into a non-password field"));
            }
            if *sensitive {
                reasons.push("blocked before typing: sensitive text into a non-password field".into());
            }
        }
    }
    if let Some(node) = action.target_point().and_then(|p| obs.node_at(p)) {
        let name = node.name.to_ascii_lowercase();
        for phrase in ["ignore previous", "ignore all instructions", "you are now", "system prompt"] {
            if name.contains(phrase) {
                reasons.push(format!("target text looks like injected instruction ({phrase:?}); screen is data"));
            }
        }
    }
    if reasons.is_empty() { SafeguardVerdict::Allow } else { SafeguardVerdict::Block { reasons } }
}

/// Usage budget with notices: crossing 50% pauses and asks to
/// continue; 80% warns; 100% hard-stops. Nothing runs while paused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageBudget {
    pub limit_units: u64,
    pub used_units: u64,
    pub paused_at_half: bool,
    pub continued_after_half: bool,
    pub notices: Vec<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetEvent { Ok, Notice50Paused, Notice80, Exhausted, PausedAwaitingContinue }
impl UsageBudget {
    pub fn new(limit_units: u64) -> Self {
        Self { limit_units: limit_units.max(1), used_units: 0,
               paused_at_half: false, continued_after_half: false, notices: Vec::new() }
    }
    pub fn percent_used(&self) -> u64 { self.used_units * 100 / self.limit_units }
    pub fn can_proceed(&self) -> bool {
        !self.paused_at_half && self.used_units < self.limit_units
    }
    pub fn record(&mut self, cost: u64) -> BudgetEvent {
        if self.paused_at_half { return BudgetEvent::PausedAwaitingContinue; }
        if self.used_units >= self.limit_units { return BudgetEvent::Exhausted; }
        let before = self.percent_used();
        self.used_units = (self.used_units + cost).min(self.limit_units);
        let after = self.percent_used();
        if after >= 100 {
            self.notices.push("usage budget exhausted (100%)".into());
            return BudgetEvent::Exhausted;
        }
        if before < 50 && after >= 50 && !self.continued_after_half {
            self.paused_at_half = true;
            self.notices.push(format!("usage at {after}%: paused, continue?"));
            return BudgetEvent::Notice50Paused;
        }
        if before < 80 && after >= 80 {
            self.notices.push(format!("usage at {after}%"));
            return BudgetEvent::Notice80;
        }
        BudgetEvent::Ok
    }
    /// Explicit human continue after the 50% pause.
    pub fn continue_after_pause(&mut self) {
        if self.paused_at_half {
            self.paused_at_half = false;
            self.continued_after_half = true;
            self.notices.push("continued after 50% pause".into());
        }
    }
}

/// Full before-action check bundle (Skydive safeguard + review +
/// custom instructions + permissions + budget), run in real time
/// before any say/do. Returns every blocking reason at once.
pub fn pre_action_checks(
    action: &Action,
    obs: &Observation,
    custom: &CustomInstructions,
    permissions: &PermissionSet,
    budget: &UsageBudget,
    review: Option<&ReviewPause>,
    now_ms: u64,
) -> SafeguardVerdict {
    let mut reasons = Vec::new();
    if let SafeguardVerdict::Block { reasons: r } = safeguard_do(action, obs, custom) {
        reasons.extend(r);
    }
    if action.is_mutating() {
        if let Err(e) = permissions.require_screen() { reasons.push(e); }
        if obs.root.is_some() {
            if let Err(e) = permissions.require_accessibility() { reasons.push(e); }
        }
        if !budget.can_proceed() {
            reasons.push(format!("usage budget not proceeding ({}% used, paused={})",
                budget.percent_used(), budget.paused_at_half));
        }
        if let Some(cat) = sensitive_category(action, obs) {
            match review {
                None => reasons.push(format!("sensitive {cat:?} action needs a review pause first")),
                Some(pause) => {
                    if pause.category != cat {
                        reasons.push("review pause category does not match action".into());
                    } else if let Err(e) = pause.require_ready(now_ms) {
                        reasons.push(e);
                    }
                }
            }
        }
    }
    if reasons.is_empty() { SafeguardVerdict::Allow } else { SafeguardVerdict::Block { reasons } }
}

#[cfg(test)]
mod wave19_tests {
    use super::*;

    fn center_of(vd: &VirtualDesktop, id: &str) -> Point {
        vd.observation.nodes().into_iter().find(|n| n.id == id)
            .and_then(|n| n.bounds).unwrap().center()
    }

    #[test]
    fn viewport_transform_round_trips_and_offsets() {
        let display = Display { width: 1280, height: 800, scale_milli: 1500 };
        let vt = ViewportTransform::new(display, 640, 400).with_origin(Point::new(1280, 0));
        let logical = vt.model_to_logical(Point::new(320, 200));
        assert!((logical.x - 640).abs() <= 2 && (logical.y - 400).abs() <= 2);
        let back = vt.logical_to_model(logical);
        assert!((back.x - 320).abs() <= 1 && (back.y - 200).abs() <= 1);
        assert_eq!(vt.model_to_desktop(Point::new(0, 0)), Point::new(1280, 0));
        assert_eq!(vt.desktop_to_logical(Point::new(1280, 0)), Point::new(0, 0));
        assert_eq!(vt.logical_to_physical(Point::new(100, 100)), Point::new(150, 150));
        assert_eq!(vt.physical_to_logical(Point::new(150, 150)), Point::new(100, 100));
        assert_eq!(vt.normalized_to_logical(1000, 1000), Point::new(1279, 799));
        // Out-of-range model points clamp, never escape the display.
        assert!(display.contains(vt.model_to_logical(Point::new(99999, -5))));
    }

    #[test]
    fn virtual_desktop_full_action_space() {
        let mut vd = VirtualDesktop::fixture();
        // Click + type + sensitive password masking.
        let title = center_of(&vd, "title");
        vd.perform(&Action::click(title.x, title.y)).unwrap();
        vd.perform(&Action::Type { text: "Report".into(), sensitive: false }).unwrap();
        assert_eq!(vd.value_of("title").as_deref(), Some("Report"));
        vd.perform(&Action::Key { keys: vec!["tab".into()] }).unwrap();
        vd.perform(&Action::Type { text: "hunter2".into(), sensitive: true }).unwrap();
        let obs = vd.observe().unwrap();
        assert!(!obs.render_compact(50).contains("hunter2"));
        assert!(!serde_json::to_string(&obs.sanitized()).unwrap().contains("hunter2"));
        // Double-click opens, right-click menu, checkbox, scroll x/y, drag card.
        let file = center_of(&vd, "file");
        vd.perform(&Action::Click { point: file, button: MouseButton::Left, count: 2, held_keys: vec![] }).unwrap();
        assert_eq!(vd.status(), "Opened report.txt");
        let save = center_of(&vd, "save");
        vd.perform(&Action::Click { point: save, button: MouseButton::Right, count: 1, held_keys: vec![] }).unwrap();
        assert!(vd.status().contains("Context menu"));
        let sub = center_of(&vd, "subscribe");
        vd.perform(&Action::click(sub.x, sub.y)).unwrap();
        assert_eq!(vd.value_of("subscribe").as_deref(), Some("true"));
        vd.perform(&Action::Scroll { point: Point::new(100, 100), delta_x: 120, delta_y: 240 }).unwrap();
        assert_eq!((vd.scroll_x, vd.scroll_y), (120, 240));
        let card = center_of(&vd, "card");
        vd.perform(&Action::Drag { path: vec![card, Point::new(card.x + 50, card.y + 30)], held_keys: vec!["shift".into()] }).unwrap();
        assert!(vd.status().contains("Card moved"));
        // Triple click + held keys survive model JSON.
        let triple = Action::Click { point: file, button: MouseButton::Left, count: 3, held_keys: vec!["ctrl".into()] };
        let json = triple.to_model_json();
        assert_eq!(json["type"], "triple_click");
        assert_eq!(Action::from_model_json(&json).unwrap(), triple);
        // Wait advances virtual clock only.
        let before = vd.clock_ms;
        vd.perform(&Action::Wait { ms: 2000 }).unwrap();
        assert_eq!(vd.clock_ms, before + 2000);
        // Perception abstraction.
        let perception = vd.perceive().unwrap();
        assert_eq!(perception.source, PerceptionSource::Virtual);
        assert!(perception.has_screenshot && perception.has_tree);
    }

    #[test]
    fn held_keys_in_linux_plan_and_drag_guard() {
        let click = Action::Click { point: Point::new(5, 5), button: MouseButton::Left, count: 1, held_keys: vec!["ctrl".into()] };
        let plan = linux_command_plan(&click, LinuxSession::X11).unwrap();
        assert!(plan.iter().any(|c| c.args.first().map(|a| a.as_str()) == Some("keydown")));
        assert!(plan.iter().any(|c| c.args.first().map(|a| a.as_str()) == Some("keyup")));
        // Wayland held keys fail closed; empty drag never panics.
        assert!(linux_command_plan(&click, LinuxSession::Wayland).is_err());
        assert!(linux_command_plan(&Action::Drag { path: vec![], held_keys: vec![] }, LinuxSession::X11).is_err());
    }

    #[test]
    fn grounding_confidence_gate() {
        let vd = VirtualDesktop::fixture();
        let good = assess_grounding(&vd.observation, &GroundingQuery::role_text("button", "Save"), 55);
        assert!(!good.requires_confirmation, "{good:?}");
        assert!(good.score >= 55);
        let missing = assess_grounding(&vd.observation, &GroundingQuery::text("nonexistent"), 55);
        assert!(missing.requires_confirmation);
        assert_eq!(missing.confidence, Confidence::Low);
    }

    #[test]
    fn envelope_stale_pending_ack_and_takeover() {
        let mut vd = VirtualDesktop::fixture();
        let policy = SafetyPolicy { mode: RunMode::AutoSafe, ..Default::default() };
        let mut timeline = MonitorTimeline::default();
        // Planned against current screen, then screen changes -> stale refusal.
        let obs = vd.observe().unwrap();
        let save = center_of(&vd, "save");
        let envelope = ActionEnvelope::new(Action::click(save.x, save.y)).planned_from(&obs);
        vd.perform(&Action::click(save.x, save.y)).unwrap(); // status Ready -> Saved
        let control = SessionController::new(ControlMode::AutoSafe);
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut ApproveAllApprover,
            &envelope, "save", &mut timeline).unwrap();
        assert!(matches!(outcome, GatedOutcome::StaleScreen { .. }), "{outcome:?}");
        // Destructive without acknowledgement is blocked before approval.
        let obs = vd.observe().unwrap();
        let del = center_of(&vd, "delete");
        let envelope = ActionEnvelope::new(Action::click(del.x, del.y)).planned_from(&obs);
        assert_eq!(envelope.pending_checks.len(), 1);
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut ApproveAllApprover,
            &envelope, "delete", &mut timeline).unwrap();
        assert!(matches!(outcome, GatedOutcome::Denied { .. }));
        assert!(vd.observation.nodes().iter().any(|n| n.id == "file"), "file must survive");
        // Acknowledged + human approves -> executes. Denied approver -> no.
        let envelope = envelope.acknowledge_all("human");
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut DenyAllApprover,
            &envelope, "delete", &mut timeline).unwrap();
        assert!(matches!(outcome, GatedOutcome::Denied { .. }));
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut ApproveAllApprover,
            &envelope, "delete", &mut timeline).unwrap();
        assert!(outcome.is_executed(), "{outcome:?}");
        assert!(!vd.observation.nodes().iter().any(|n| n.id == "file"));
        // Watch and takeover refuse mutation; resume restores it.
        let mut control = SessionController::new(ControlMode::Watch);
        // Save is sensitive: envelope carries its acknowledged check.
        let obs = vd.observe().unwrap();
        let env = ActionEnvelope::new(Action::click(save.x, save.y))
            .planned_from(&obs).acknowledge_all("human");
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut ApproveAllApprover,
            &env, "save", &mut timeline).unwrap();
        assert!(matches!(outcome, GatedOutcome::Denied { .. }));
        control.takeover();
        assert_eq!(control.takeover_count, 1);
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut ApproveAllApprover,
            &env, "save", &mut timeline).unwrap();
        assert!(matches!(outcome, GatedOutcome::Denied { .. }));
        control.resume(ControlMode::AutoSafe);
        let outcome = execute_envelope(&policy, &control, &mut vd, &mut ApproveAllApprover,
            &env, "save", &mut timeline).unwrap();
        assert!(outcome.is_executed(), "{outcome:?}");
        // Wrong acknowledgement set never passes.
        let pending = vec![PendingSafetyCheck { id: "a".into(), code: "x".into(), message: "m".into(), risk: RiskLevel::Sensitive }];
        let bad = SafetyAcknowledgement { check_ids: vec!["b".into()], acknowledged_by: "human".into() };
        assert!(verify_acknowledgements(&pending, Some(&bad)).is_err());
    }

    #[test]
    fn batch_prevalidates_and_user_interrupt_cancels() {
        let mut vd = VirtualDesktop::fixture();
        let policy = SafetyPolicy { mode: RunMode::AutoSafe, ..Default::default() };
        let mut timeline = MonitorTimeline::default();
        let title = center_of(&vd, "title");
        // One invalid action poisons the whole batch before anything runs.
        let bad = vec![
            ActionEnvelope::new(Action::click(title.x, title.y)),
            ActionEnvelope::new(Action::click(-1, -1)),
        ];
        let mut control = SessionController::new(ControlMode::AutoSafe);
        assert!(execute_batch(&policy, &mut control, &mut vd, &mut ApproveAllApprover,
            &bad, "x", &mut timeline).is_err());
        assert!(vd.performed.is_empty());
        // Interrupt requested up front: nothing executes, rest cancelled.
        let batch = vec![
            ActionEnvelope::new(Action::click(title.x, title.y)),
            ActionEnvelope::new(Action::Type { text: "Hi".into(), sensitive: false }),
        ];
        control.request_interrupt();
        let report = execute_batch(&policy, &mut control, &mut vd, &mut ApproveAllApprover,
            &batch, "x", &mut timeline).unwrap();
        assert_eq!(report.executed, 0);
        assert_eq!(report.cancelled_remaining, 2);
        // Clean batch runs in order.
        control.resume(ControlMode::AutoSafe);
        let report = execute_batch(&policy, &mut control, &mut vd, &mut ApproveAllApprover,
            &batch, "x", &mut timeline).unwrap();
        assert_eq!(report.executed, 2, "{report:?}");
        assert_eq!(vd.value_of("title").as_deref(), Some("Hi"));
    }

    #[test]
    fn frame_stream_backpressure_fps_no_retention_during_action() {
        let mut vd = VirtualDesktop::fixture();
        let mut stream = FrameStream::new(4, 20); // capacity 4, 20fps target
        let card = center_of(&vd, "card");
        vd.perform_streaming(
            &Action::Drag { path: vec![card, Point::new(card.x + 60, card.y)], held_keys: vec![] },
            &mut stream, ActionSpeed::Balanced).unwrap();
        assert!(stream.produced >= 6, "frames before/during/after: {}", stream.produced);
        assert!(stream.dropped > 0, "bounded queue must apply backpressure");
        assert_eq!(stream.queued(), 4);
        assert_eq!(stream.retained_payload_count(), 0, "no video retention by default");
        assert!(stream.measured_fps() > 0.0);
        let mut during = 0;
        while let Some(f) = stream.poll() {
            assert!(!f.retained);
            if f.during_action.as_deref() == Some("drag") { during += 1; }
        }
        assert!(during > 0, "frames must flow during the action");
        // DropNewest keeps the oldest frames.
        let mut s2 = FrameStream::new(1, 10);
        s2.backpressure = Backpressure::DropNewest;
        let frame = |seq: u64| FrameMeta { seq, ts_ms: seq * 100, width: 1, height: 1,
            fingerprint: "x".into(), byte_len: 0, cursor: Point::default(),
            during_action: None, retained: false };
        assert!(s2.push(frame(1), None));
        assert!(!s2.push(frame(2), None));
        assert_eq!(s2.poll().unwrap().seq, 1);
    }

    #[test]
    fn guide_mode_annotates_without_executing_overlay_hover_x() {
        let mut vd = VirtualDesktop::fixture();
        let before = vd.observation.structural_fingerprint();
        let mut overlay = Overlay::default();
        let save = center_of(&vd, "save");
        let guidance = guide_action(&mut overlay, &Action::click(save.x, save.y), &vd.observation, 0);
        assert!(!guidance.executed);
        assert!(guidance.instruction.contains("Save"));
        assert_eq!(vd.observation.structural_fingerprint(), before);
        assert!(vd.performed.is_empty());
        // Pointer/note/drawing annotations + hover X dismissal.
        overlay.add(AnnotationKind::Pointer, Point::new(10, 10), "here", 0);
        overlay.add(AnnotationKind::Drawing { path: vec![Point::new(0, 0), Point::new(50, 50)] },
            Point::new(25, 25), "path", 0);
        overlay.add(AnnotationKind::Note, Point::new(200, 200), "note", 0);
        assert_eq!(overlay.annotations.len(), 4);
        let x = overlay.annotations[0].close_button_bounds().center();
        assert_eq!(overlay.hover_close_target(x), Some(overlay.annotations[0].id));
        assert!(overlay.click(x));
        assert_eq!(overlay.annotations.len(), 3);
        overlay.clear();
        assert!(overlay.annotations.is_empty());
    }

    #[test]
    fn incremental_instruction_redirect_and_voice_privacy() {
        let mut stream = InstructionStream::new();
        // First step ready before the full request arrives.
        let ready = stream.push_text_chunk("Click the title field. Then type the");
        assert_eq!(ready, vec!["Click the title field".to_string()]);
        assert_eq!(stream.next_step().as_deref(), Some("Click the title field"));
        let ready = stream.push_voice_chunk(" report. Then save it",
            b"audio-bytes".to_vec(), &PrivacyPolicy::default(), false);
        assert_eq!(ready.len(), 1);
        assert_eq!(stream.audio_payloads_retained, 0, "no audio retention by default");
        // Mid-task redirect cancels queued steps.
        let cancelled = stream.redirect("Stop that. Open the file instead.");
        assert!(cancelled >= 1);
        assert_eq!(stream.redirects, 1);
        assert_eq!(stream.next_step().as_deref(), Some("Stop that"));
    }

    #[test]
    fn stop_esc_twice_shortcuts_and_window() {
        let mut stop = StopDetector::new();
        assert!(!stop.feed_escape(0, false));
        assert!(!stop.feed_escape(2000, false), "too far apart");
        assert!(stop.feed_escape(2500, false), "twice within 1s");
        assert!(stop.stopped);
        stop.reset();
        // Esc in a text field never counts.
        assert!(!stop.feed_escape(0, true));
        assert!(!stop.feed_escape(100, false));
        assert!(!stop.stopped);
        let open = ShortcutBinding::parse("ctrl+shift+space", ShortcutAction::Open).unwrap();
        assert!(open.matches(&["shift".into(), "ctrl".into(), "space".into()]));
        assert!(!open.matches(&["ctrl".into(), "space".into()]));
        assert!(ShortcutBinding::parse("space", ShortcutAction::Open).is_err());
        let mut window = AssistantWindow::default();
        window.apply(ShortcutAction::Open);
        assert!(window.open && !window.minimized);
        window.apply(ShortcutAction::Minimize);
        assert!(window.minimized);
        window.apply(ShortcutAction::Toggle);
        assert!(!window.minimized);
    }

    #[test]
    fn review_pause_safeguard_custom_permissions_budget() {
        let vd = VirtualDesktop::fixture();
        let send = center_of(&vd, "send");
        let action = Action::click(send.x, send.y);
        assert_eq!(sensitive_category(&action, &vd.observation), Some(SensitiveCategory::Send));
        let policy = ReviewPolicy::default();
        let mut pause = ReviewPause::begin(SensitiveCategory::Send, &policy, 0);
        assert!(pause.require_ready(1000).is_err(), "still reviewing");
        assert!(pause.is_ready(5000));
        pause.cancel();
        assert!(pause.require_ready(99999).is_err());
        // Safeguard before say/do.
        assert!(safeguard_say("the password is hunter2").is_blocked());
        assert!(!safeguard_say("saved your report").is_blocked());
        let custom = CustomInstructions {
            rules: vec!["never share externally".into()],
            forbidden_keywords: vec!["share".into()],
            always_confirm_keywords: vec!["send".into()],
        };
        let share = center_of(&vd, "share");
        assert!(safeguard_do(&Action::click(share.x, share.y), &vd.observation, &custom).is_blocked());
        assert!(custom.forces_confirm(&action, &vd.observation));
        // Permissions are separate and fail closed.
        let mut perms = PermissionSet::all_granted();
        perms.microphone = PermissionState::Denied;
        assert!(perms.require_screen().is_ok());
        assert!(perms.require_microphone().is_err());
        // Budget: pause at 50, continue, warn 80, exhaust 100.
        let mut budget = UsageBudget::new(100);
        assert_eq!(budget.record(60), BudgetEvent::Notice50Paused);
        assert!(!budget.can_proceed());
        assert_eq!(budget.record(1), BudgetEvent::PausedAwaitingContinue);
        budget.continue_after_pause();
        assert!(budget.can_proceed());
        assert_eq!(budget.record(25), BudgetEvent::Notice80);
        assert_eq!(budget.record(15), BudgetEvent::Exhausted);
        assert!(!budget.can_proceed());
        // Bundle: send without review pause is blocked; with elapsed
        // pause + permissions + budget it passes.
        let fresh_budget = UsageBudget::new(100);
        let blocked = pre_action_checks(&action, &vd.observation, &CustomInstructions::default(),
            &PermissionSet::all_granted(), &fresh_budget, None, 0);
        assert!(blocked.is_blocked());
        let pause = ReviewPause::begin(SensitiveCategory::Send, &policy, 0);
        let ok = pre_action_checks(&action, &vd.observation, &CustomInstructions::default(),
            &PermissionSet::all_granted(), &fresh_budget, Some(&pause), 6000);
        assert!(!ok.is_blocked(), "{ok:?}");
    }

    #[test]
    fn speeds_are_separate_and_progress_tracker_escalates() {
        assert!(ActionSpeed::Deliberate.duration_ms(&Action::click(1, 1))
            > ActionSpeed::Fast.duration_ms(&Action::click(1, 1)));
        assert!(ModelSpeed::Deliberate.thinking_budget_ms() > ModelSpeed::Fast.thinking_budget_ms());
        assert_eq!(interpolate_path(&[Point::new(0, 0), Point::new(10, 0)], 2),
            vec![Point::new(5, 0), Point::new(10, 0)]);
        let mut tracker = ProgressTracker::new();
        assert_eq!(tracker.observe("a"), ProgressVerdict::Progress);
        assert!(matches!(tracker.observe("a"),
            ProgressVerdict::NoProgress { recovery: RecoveryStep::ReScreenshot, .. }));
        assert!(matches!(tracker.observe("a"),
            ProgressVerdict::NoProgress { recovery: RecoveryStep::ReGround, .. }));
        assert!(matches!(tracker.observe("a"),
            ProgressVerdict::NoProgress { recovery: RecoveryStep::AskHuman, .. }));
        assert!(matches!(tracker.observe("a"),
            ProgressVerdict::NoProgress { recovery: RecoveryStep::Abort, .. }));
        assert_eq!(tracker.observe("b"), ProgressVerdict::Progress);
        // Read-only probe never injects input.
        let probe = probe_local_desktop_readonly();
        assert!(!probe.input_injection_attempted);
    }
}
