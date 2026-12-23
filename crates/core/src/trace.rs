//! Trace waterfall built from the ONE unified bug monitor (`bugs.jsonl`).
//!
//! Wave 8, lane K (research: observability runtime patterns, top-2/5 —
//! trace waterfall). No new event format and no second file: a *span* is
//! one `correlation_id` in the existing monitor, its parent is
//! `parent_correlation_id`, `phase=start` opens it, `phase=finish|error`
//! closes it, `phase=progress` events are counted but never close it.
//!
//! Honest flags, never silent repair:
//! - `orphan` — parent correlation referenced but absent from the slice
//!   (rotated away / never written); the span is shown as a root.
//! - `abandoned` — start with no terminal event, or terminal
//!   `outcome=abandoned` (guard dropped). Still-open spans are *not*
//!   given a fake duration: `duration_ms` stays `null`, `open=true`.
//! - `orphan_close` — terminal event with no start (lost start).
//! - `duplicate_terminal`, `cycle` (parent chain loops; broken at the
//!   span where the loop is detected), `clock_skew` (end before start,
//!   or child outside the parent's window), `self_parent`.
//!
//! Privacy: only structured monitor fields are copied (section/site/
//! kind/operation/model/code/outcome/timings). `details` is never copied
//! wholesale; the only detail lifted is a validated hex
//! `promptversion_hash` (legacy `prompt_version_hash`/`prompt_hash`) (hash-only link written by
//! [`crate::prompt_versions`]) — prompt text can never appear here.
//!
//! Caps (honest, reported in the output): at most [`MAX_EVENTS`] lines
//! and [`MAX_SPANS`] spans are read; excess sets `truncated=true`.
//!
//! # Integration note (console / gateway lane)
//! ```ignore
//! use unified_core::trace;
//! let forest = trace::build_from_file(&bug_monitor_path)?; // or build_from_jsonl(&text)
//! let json = forest.waterfall_json();          // nested roots + flat rows
//! let one  = forest.trace_json(root_corr_id);  // one trace, if present
//! print!("{}", forest.render_text(100));       // console waterfall bars
//! ```
//! Wiring requirement: children must be begun with
//! `begin_child(.., parent_correlation_id)` (or `guard.child(..)`) —
//! spans begun without a parent are separate roots, by design.

use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// Hard cap on monitor lines consumed per build.
pub const MAX_EVENTS: usize = 50_000;
/// Hard cap on distinct spans (correlation ids) per build.
pub const MAX_SPANS: usize = 10_000;
/// Hard cap on tree depth rendered (deeper spans are flattened to roots
/// with a `cycle`/depth flag rather than recursing unboundedly).
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct SpanFlags {
    /// Parent correlation id referenced but not present in the slice.
    pub orphan: bool,
    /// No terminal event, or terminal outcome `abandoned`.
    pub abandoned: bool,
    /// Terminal event without a start event.
    pub orphan_close: bool,
    /// More than one terminal (finish/error) event.
    pub duplicate_terminal: bool,
    /// Parent chain loops back to this span (or self-parent).
    pub cycle: bool,
    /// End before start, or child window outside parent window.
    pub clock_skew: bool,
    /// More than one start event for the correlation.
    pub duplicate_start: bool,
    /// Later events named a different parent than the first.
    pub parent_conflict: bool,
    /// Events disagree on section/kind/operation/site/model.
    pub identity_conflict: bool,
    /// An event arrived after the terminal event (file order).
    pub event_after_terminal: bool,
    /// Recorded `duration_ms` wildly disagrees with end-start.
    pub duration_mismatch: bool,
    /// Phase outside start/progress/finish/error.
    pub unknown_phase: bool,
    /// Re-rooted because the tree exceeded [`MAX_DEPTH`]; the span is
    /// still present in flat rows, never silently dropped.
    pub depth_capped: bool,
}

impl SpanFlags {
    pub fn any(&self) -> bool {
        self.orphan || self.abandoned || self.orphan_close
            || self.duplicate_terminal || self.cycle || self.clock_skew
            || self.duplicate_start || self.parent_conflict
            || self.identity_conflict || self.event_after_terminal
            || self.duration_mismatch || self.unknown_phase
            || self.depth_capped
    }
    pub fn names(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.orphan { v.push("orphan"); }
        if self.abandoned { v.push("abandoned"); }
        if self.orphan_close { v.push("orphan_close"); }
        if self.duplicate_terminal { v.push("duplicate_terminal"); }
        if self.cycle { v.push("cycle"); }
        if self.clock_skew { v.push("clock_skew"); }
        if self.duplicate_start { v.push("duplicate_start"); }
        if self.parent_conflict { v.push("parent_conflict"); }
        if self.identity_conflict { v.push("identity_conflict"); }
        if self.event_after_terminal { v.push("event_after_terminal"); }
        if self.duration_mismatch { v.push("duration_mismatch"); }
        if self.unknown_phase { v.push("unknown_phase"); }
        if self.depth_capped { v.push("depth_capped"); }
        v
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Span {
    pub correlation_id: String,
    pub parent_correlation_id: Option<String>,
    pub section: String,
    pub site: Option<String>,
    pub kind: String,
    pub operation: String,
    pub model: Option<String>,
    /// First event timestamp (start, else earliest event seen).
    pub start_ms: u64,
    /// Terminal event timestamp; `None` while still open.
    pub end_ms: Option<u64>,
    /// Terminal `duration_ms` if recorded, else end-start; `None` if open.
    pub duration_ms: Option<u64>,
    pub outcome: Option<String>,
    pub code: Option<String>,
    pub open: bool,
    /// Newest event timestamp for this span (progress included).
    pub last_activity_ms: u64,
    /// `end_ms - start_ms` when closed and not skewed; compare with
    /// recorded `duration_ms` (`duration_mismatch` flag).
    pub wall_ms: Option<u64>,
    pub event_count: usize,
    pub progress_count: usize,
    pub first_seq: Option<u64>,
    /// Hash-only prompt link (validated hex), never prompt text.
    pub prompt_version_hash: Option<String>,
    pub prompt_version: Option<u64>,
    pub flags: SpanFlags,
    #[serde(skip)]
    terminal_count: usize,
    #[serde(skip)]
    has_start: bool,
    #[serde(skip)]
    terminal_error: bool,
    /// Any terminal was an error under the summary definition
    /// (error phase, or finish + failure outcome + cause).
    #[serde(skip)]
    terminal_is_error: bool,
}

impl Span {
    /// One error definition for every trace view (summary count,
    /// query filter, flat rows, scoped summary): the summary's.
    pub fn is_error(&self) -> bool {
        self.terminal_is_error || self.terminal_error
            || matches!(self.outcome.as_deref(),
                Some("failed" | "error" | "abandoned"))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceNode {
    #[serde(flatten)]
    pub span: Span,
    /// Offset of `start_ms` from the earliest span in the forest.
    pub offset_ms: u64,
    pub depth: usize,
    pub children: Vec<TraceNode>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct TraceSummary {
    pub span_count: usize,
    pub root_count: usize,
    pub orphan_count: usize,
    pub abandoned_count: usize,
    pub orphan_close_count: usize,
    pub error_count: usize,
    pub open_count: usize,
    pub malformed_lines: usize,
    pub skipped_no_correlation: usize,
    pub duplicate_start_count: usize,
    pub event_after_terminal_count: usize,
    pub depth_capped_count: usize,
    pub unknown_phase_events: usize,
    pub flagged_count: usize,
    pub truncated: bool,
    pub window_start_ms: Option<u64>,
    pub window_end_ms: Option<u64>,
    pub window_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TraceForest {
    pub roots: Vec<TraceNode>,
    pub summary: TraceSummary,
}

/// Identifier field in safe-stored form: a hand-edited/legacy file
/// cannot leak secrets or message text through the waterfall.
fn s(v: &serde_json::Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str())
        .map(|x| if k == "correlation_id" || k == "parent_correlation_id" {
            crate::bug_monitor::safe_correlation_id(x)
        } else {
            crate::bug_monitor::safe_stored_identifier(x)
        })
        .filter(|x| !x.is_empty())
}
fn raw_s(v: &serde_json::Value, k: &str) -> Option<String> {
    v.get(k).and_then(|x| x.as_str()).map(str::to_string).filter(|x| !x.is_empty())
}
fn u(v: &serde_json::Value, k: &str) -> Option<u64> { v.get(k).and_then(|x| x.as_u64()) }

fn valid_hex_hash(x: &str) -> bool {
    (16..=64).contains(&x.len()) && x.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Build a trace forest from `bugs.jsonl` text.
pub fn build_from_jsonl(text: &str) -> TraceForest {
    let mut spans: BTreeMap<String, Span> = BTreeMap::new();
    let mut summary = TraceSummary::default();
    let mut lines_seen = 0usize;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() { continue; }
        lines_seen += 1;
        if lines_seen > MAX_EVENTS { summary.truncated = true; break; }
        let v: serde_json::Value = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(v) if v.is_object() => v,
            // Valid JSON that is not an event object is malformed,
            // not merely uncorrelated (wave 15).
            _ => {
                summary.malformed_lines += 1;
                continue;
            }
        };
        let Some(corr) = s(&v, "correlation_id") else {
            summary.skipped_no_correlation += 1;
            continue;
        };
        if !spans.contains_key(&corr) && spans.len() >= MAX_SPANS {
            summary.truncated = true;
            continue;
        }
        let ts = u(&v, "ts_ms").unwrap_or(0);
        let phase = raw_s(&v, "phase").unwrap_or_default();
        let span = spans.entry(corr.clone()).or_insert_with(|| Span {
            correlation_id: corr.clone(),
            parent_correlation_id: None,
            section: s(&v, "section").unwrap_or_default(),
            site: s(&v, "site"),
            kind: s(&v, "kind").unwrap_or_default(),
            operation: s(&v, "operation").unwrap_or_default(),
            model: s(&v, "model"),
            start_ms: ts,
            end_ms: None,
            duration_ms: None,
            outcome: None,
            code: None,
            open: true,
            last_activity_ms: ts,
            wall_ms: None,
            event_count: 0,
            progress_count: 0,
            first_seq: u(&v, "seq"),
            prompt_version_hash: None,
            prompt_version: None,
            flags: SpanFlags::default(),
            terminal_count: 0,
            has_start: false,
            terminal_error: false,
            terminal_is_error: false,
        });
        span.event_count += 1;
        span.last_activity_ms = span.last_activity_ms.max(ts);
        if let Some(seq) = u(&v, "seq") {
            span.first_seq = Some(span.first_seq.map_or(seq, |f| f.min(seq)));
        }
        if span.terminal_count > 0 && !matches!(phase.as_str(), "finish" | "error") {
            span.flags.event_after_terminal = true;
        }
        match (&span.parent_correlation_id, s(&v, "parent_correlation_id")) {
            (None, parent) => span.parent_correlation_id = parent,
            (Some(existing), Some(parent)) if *existing != parent => {
                span.flags.parent_conflict = true;
            }
            _ => {}
        }
        // Identity conflicts: the same correlation describing two
        // different operations. Stream lifecycle kind changes
        // (stream-open -> stream-end) are the contract, not conflict.
        let kind_compatible = |a: &str, b: &str| {
            a == b || (a.starts_with("stream") && b.starts_with("stream"))
        };
        for (existing, incoming, is_kind) in [
            (span.section.clone(), s(&v, "section"), false),
            (span.kind.clone(), s(&v, "kind"), true),
            (span.operation.clone(), s(&v, "operation"), false),
        ] {
            if let Some(incoming) = incoming {
                if !existing.is_empty() && existing != incoming
                    && !(is_kind && kind_compatible(&existing, &incoming)) {
                    span.flags.identity_conflict = true;
                }
            }
        }
        for (slot, incoming) in [(&mut span.site, s(&v, "site")),
                                 (&mut span.model, s(&v, "model"))] {
            match (&*slot, incoming) {
                (None, value) => *slot = value,
                (Some(existing), Some(value)) if *existing != value => {
                    span.flags.identity_conflict = true;
                }
                _ => {}
            }
        }
        // Hash-only prompt link: validated hex, nothing else from details.
        if span.prompt_version_hash.is_none() {
            if let Some(d) = v.get("details") {
                for key in ["promptversion_hash", "prompt_version_hash", "prompt_hash"] {
                    if let Some(h) = d.get(key).and_then(|x| x.as_str()) {
                        // Monitor stores it dash-grouped (redactor-safe);
                        // accept both forms, normalize to bare hex.
                        let bare: String = h.chars().filter(|c| *c != '-').collect();
                        if valid_hex_hash(&bare) {
                            span.prompt_version_hash = Some(bare.to_ascii_lowercase());
                        }
                    }
                }
                span.prompt_version = d.get("promptversion").and_then(|x| x.as_u64())
                    .or_else(|| d.get("prompt_version").and_then(|x| x.as_u64()));
            }
        }
        match phase.as_str() {
            "start" => {
                if span.has_start { span.flags.duplicate_start = true; }
                span.has_start = true;
                if ts < span.start_ms || span.event_count == 1 { span.start_ms = ts; }
                if span.section.is_empty() { span.section = s(&v, "section").unwrap_or_default(); }
                if span.operation.is_empty() { span.operation = s(&v, "operation").unwrap_or_default(); }
                if span.kind.is_empty() { span.kind = s(&v, "kind").unwrap_or_default(); }
            }
            "progress" => {
                span.progress_count += 1;
                if ts < span.start_ms { span.start_ms = ts; }
            }
            "finish" | "error" => {
                span.terminal_count += 1;
                if phase == "error" { span.terminal_error = true; }
                if phase == "error"
                    || (matches!(s(&v, "outcome").as_deref(),
                            Some("failed" | "refused" | "timeout" | "abandoned"))
                        && v.get("cause").map(|c| c.is_object()).unwrap_or(false)) {
                    span.terminal_is_error = true;
                }
                // First terminal wins for timing/outcome; extras are flagged.
                if span.terminal_count == 1 {
                    span.end_ms = Some(ts);
                    span.outcome = s(&v, "outcome")
                        .or_else(|| Some(if phase == "error" { "failed".into() } else { "ok".into() }));
                    span.code = s(&v, "code");
                    span.duration_ms = u(&v, "duration_ms")
                        .or_else(|| ts.checked_sub(span.start_ms));
                }
            }
            _ => {
                // Legacy/point events with a correlation id: count only,
                // never invent a start or a close for them. A phase
                // outside the vocabulary — or missing entirely, as
                // the summary already counts it — is flagged, not
                // silently treated as a point event.
                span.flags.unknown_phase = true;
                summary.unknown_phase_events += 1;
                if ts < span.start_ms { span.start_ms = ts; }
            }
        }
    }
    finish(spans, summary)
}

/// Build from a `bugs.jsonl` file. Missing file is an error, not an
/// empty forest — the caller must not mistake "no file" for "no spans".
pub fn build_from_file(path: &Path) -> Result<TraceForest, String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(build_from_jsonl(&text))
}

fn finish(mut spans: BTreeMap<String, Span>, mut summary: TraceSummary) -> TraceForest {
    let ids: HashSet<String> = spans.keys().cloned().collect();
    // Per-span flags that need the whole slice.
    let windows: HashMap<String, (u64, Option<u64>)> = spans.iter()
        .map(|(id, sp)| (id.clone(), (sp.start_ms, sp.end_ms))).collect();
    for span in spans.values_mut() {
        span.open = span.terminal_count == 0;
        span.flags.orphan_close = span.terminal_count > 0 && !span.has_start;
        span.flags.duplicate_terminal = span.terminal_count > 1;
        span.flags.abandoned = (span.has_start && span.open)
            || span.outcome.as_deref() == Some("abandoned");
        if let Some(end) = span.end_ms {
            if end < span.start_ms { span.flags.clock_skew = true; }
            span.wall_ms = end.checked_sub(span.start_ms);
            if let (Some(recorded), Some(wall)) = (span.duration_ms, span.wall_ms) {
                let diff = recorded.abs_diff(wall);
                if diff > 2_000 && diff > wall {
                    span.flags.duration_mismatch = true;
                }
            }
        }
        match &span.parent_correlation_id {
            Some(p) if p == &span.correlation_id => {
                span.flags.cycle = true;
                span.parent_correlation_id = None;
            }
            Some(p) if !ids.contains(p) => span.flags.orphan = true,
            Some(p) => {
                if let Some((p_start, p_end)) = windows.get(p) {
                    let child_end = span.end_ms.unwrap_or(span.start_ms);
                    if span.start_ms < *p_start
                        || p_end.map(|e| child_end > e).unwrap_or(false)
                    {
                        span.flags.clock_skew = true;
                    }
                }
            }
            None => {}
        }
    }
    // Children map; cycle members are detached to roots (flagged).
    let mut children: HashMap<String, Vec<String>> = HashMap::new();
    let mut roots: Vec<String> = Vec::new();
    let mut cycle_ids: Vec<String> = Vec::new();
    for span in spans.values() {
        let parent = span.parent_correlation_id.clone()
            .filter(|p| ids.contains(p));
        match parent {
            Some(p) if !creates_cycle(&spans, &span.correlation_id, &p) => {
                children.entry(p).or_default().push(span.correlation_id.clone());
            }
            Some(_) => {
                roots.push(span.correlation_id.clone());
                cycle_ids.push(span.correlation_id.clone());
            }
            None => roots.push(span.correlation_id.clone()),
        }
    }
    for id in &cycle_ids {
        if let Some(sp) = spans.get_mut(id) { sp.flags.cycle = true; }
    }
    let by_start = |spans: &BTreeMap<String, Span>, a: &String, b: &String| {
        let (x, y) = (&spans[a], &spans[b]);
        (x.start_ms, x.first_seq.unwrap_or(u64::MAX), a)
            .cmp(&(y.start_ms, y.first_seq.unwrap_or(u64::MAX), b))
    };
    roots.sort_by(|a, b| by_start(&spans, a, b));
    for kids in children.values_mut() { kids.sort_by(|a, b| by_start(&spans, a, b)); }
    // Depth cap without data loss: spans deeper than MAX_DEPTH are
    // re-rooted (flagged `depth_capped`) with their subtrees, so flat
    // rows always contain every span in `summary.span_count`.
    {
        let mut queue: Vec<(String, usize)> =
            roots.iter().map(|id| (id.clone(), 0)).collect();
        let mut visited: HashSet<String> = HashSet::new();
        let mut qi = 0;
        while qi < queue.len() {
            let (id, depth) = queue[qi].clone();
            qi += 1;
            if !visited.insert(id.clone()) { continue; }
            let kids = children.get(&id).cloned().unwrap_or_default();
            if depth >= MAX_DEPTH && !kids.is_empty() {
                children.remove(&id);
                for kid in kids {
                    if let Some(sp) = spans.get_mut(&kid) {
                        sp.flags.depth_capped = true;
                    }
                    roots.push(kid.clone());
                    queue.push((kid, 0));
                }
            } else {
                for kid in kids { queue.push((kid, depth + 1)); }
            }
        }
        roots.sort_by(|a, b| by_start(&spans, a, b));
        roots.dedup();
    }

    summary.span_count = spans.len();
    summary.root_count = roots.len();
    summary.orphan_count = spans.values().filter(|s| s.flags.orphan).count();
    summary.abandoned_count = spans.values().filter(|s| s.flags.abandoned).count();
    summary.orphan_close_count = spans.values().filter(|s| s.flags.orphan_close).count();
    summary.error_count = spans.values().filter(|s| s.is_error()).count();
    summary.open_count = spans.values().filter(|s| s.open).count();
    summary.duplicate_start_count =
        spans.values().filter(|s| s.flags.duplicate_start).count();
    summary.event_after_terminal_count =
        spans.values().filter(|s| s.flags.event_after_terminal).count();
    summary.depth_capped_count =
        spans.values().filter(|s| s.flags.depth_capped).count();
    summary.flagged_count = spans.values().filter(|s| s.flags.any()).count();
    summary.window_start_ms = spans.values().map(|s| s.start_ms).min();
    summary.window_end_ms = spans.values()
        .map(|s| s.end_ms.unwrap_or(s.last_activity_ms.max(s.start_ms))).max();
    summary.window_ms = match (summary.window_start_ms, summary.window_end_ms) {
        (Some(a), Some(b)) => Some(b.saturating_sub(a)),
        _ => None,
    };
    let origin = summary.window_start_ms.unwrap_or(0);
    let nodes = roots.iter()
        .map(|id| build_node(id, &spans, &children, origin, 0))
        .collect();
    TraceForest { roots: nodes, summary }
}

/// Would attaching `child` under `parent` loop? Walk parent's ancestors.
fn creates_cycle(spans: &BTreeMap<String, Span>, child: &str, parent: &str) -> bool {
    let mut cur = Some(parent.to_string());
    let mut seen = HashSet::new();
    while let Some(id) = cur {
        if id == child { return true; }
        if !seen.insert(id.clone()) { return true; }
        // Depth alone is not a cycle: deep legitimate chains are
        // re-rooted with `depth_capped`, never mislabelled `cycle`.
        if seen.len() > spans.len() { return true; }
        cur = spans.get(&id).and_then(|s| s.parent_correlation_id.clone());
    }
    false
}

fn build_node(
    id: &str,
    spans: &BTreeMap<String, Span>,
    children: &HashMap<String, Vec<String>>,
    origin: u64,
    depth: usize,
) -> TraceNode {
    let span = spans[id].clone();
    let kids = if depth >= MAX_DEPTH {
        Vec::new()
    } else {
        children.get(id).map(|ids| ids.iter()
            .map(|c| build_node(c, spans, children, origin, depth + 1)).collect())
            .unwrap_or_default()
    };
    TraceNode {
        offset_ms: span.start_ms.saturating_sub(origin),
        depth,
        span,
        children: kids,
    }
}

/// Frontend waterfall query: filter whole traces (a root is kept when
/// any span in its subtree matches), then paginate roots. Counts in
/// the response say exactly what was filtered/paginated away.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WaterfallQuery {
    pub section: Option<String>,
    pub site: Option<String>,
    pub only_errors: bool,
    pub only_flagged: bool,
    pub only_open: bool,
    pub min_duration_ms: Option<u64>,
    /// Case-insensitive substring over operation/kind/code.
    pub search: Option<String>,
    pub limit_roots: Option<usize>,
    pub offset_roots: usize,
}

impl WaterfallQuery {
    fn span_matches(&self, span: &Span) -> bool {
        if let Some(section) = &self.section {
            if span.section != section.trim().to_ascii_lowercase() { return false; }
        }
        if let Some(site) = &self.site {
            if span.site.as_deref() != Some(site.trim()) { return false; }
        }
        if self.only_errors && !span.is_error() {
            return false;
        }
        if self.only_flagged && !span.flags.any() { return false; }
        if self.only_open && !span.open { return false; }
        if let Some(min) = self.min_duration_ms {
            if span.duration_ms.map(|d| d < min).unwrap_or(true) { return false; }
        }
        if let Some(search) = &self.search {
            let needle = search.trim().to_ascii_lowercase();
            if !needle.is_empty()
                && !span.operation.to_ascii_lowercase().contains(&needle)
                && !span.kind.to_ascii_lowercase().contains(&needle)
                && !span.code.as_deref().unwrap_or_default()
                    .to_ascii_lowercase().contains(&needle) {
                return false;
            }
        }
        true
    }
    fn node_matches(&self, node: &TraceNode) -> bool {
        self.span_matches(&node.span)
            || node.children.iter().any(|c| self.node_matches(c))
    }
    fn is_unfiltered(&self) -> bool {
        self.section.is_none() && self.site.is_none() && !self.only_errors
            && !self.only_flagged && !self.only_open
            && self.min_duration_ms.is_none()
            && self.search.as_deref().map(str::trim).unwrap_or("").is_empty()
    }
}

impl TraceForest {
    /// Waterfall JSON for the console: summary + nested roots + flat
    /// pre-order rows (depth/offset/duration/flags) for bar rendering.
    pub fn waterfall_json(&self) -> serde_json::Value {
        self.waterfall_query_json(&WaterfallQuery::default())
    }

    /// Waterfall JSON for a frontend query (see [`WaterfallQuery`]).
    /// Flat rows carry everything bar rendering needs without client
    /// tree walks: `offset_ms`, `duration_ms`, `self_ms` (duration
    /// minus direct children), `child_count`, `subtree_span_count`,
    /// `subtree_error_count`, `has_error`, `offset_fraction` and
    /// `width_fraction` over the forest window, plus flags.
    pub fn waterfall_query_json(&self, query: &WaterfallQuery) -> serde_json::Value {
        let matched: Vec<&TraceNode> = if query.is_unfiltered() {
            self.roots.iter().collect()
        } else {
            self.roots.iter().filter(|r| query.node_matches(r)).collect()
        };
        let total_roots = self.roots.len();
        let matched_roots = matched.len();
        let page: Vec<&TraceNode> = matched.into_iter()
            .skip(query.offset_roots)
            .take(query.limit_roots.unwrap_or(usize::MAX))
            .collect();
        let returned_roots = page.len();
        let window = self.summary.window_ms.unwrap_or(0);
        let mut flat = Vec::new();
        for root in &page { flatten(root, window, &mut flat); }
        serde_json::json!({
            "v": 1,
            "kind": "trace-waterfall",
            "summary": self.summary,
            "roots": page,
            "flat": flat,
            "query": {
                "total_roots": total_roots,
                "matched_roots": matched_roots,
                "returned_roots": returned_roots,
                "offset_roots": query.offset_roots,
                "limit_roots": query.limit_roots,
                "truncated_by_limit": matched_roots
                    > query.offset_roots + returned_roots,
            },
        })
    }

    /// One trace (root + descendants) by any span's correlation id —
    /// walks up to its root first. `None` if the id is absent.
    pub fn trace_json(&self, correlation_id: &str) -> Option<serde_json::Value> {
        fn find<'a>(node: &'a TraceNode, id: &str) -> bool {
            node.span.correlation_id == id
                || node.children.iter().any(|c| find(c, id))
        }
        // Accept the id as written or in safe-stored form.
        let safe = crate::bug_monitor::safe_correlation_id(correlation_id);
        let root = self.roots.iter()
            .find(|r| find(r, correlation_id) || find(r, &safe))?;
        let window = self.summary.window_ms.unwrap_or(0);
        let mut flat = Vec::new();
        flatten(root, window, &mut flat);
        // Scoped summary for this one trace; `summary` stays the
        // whole-forest summary for compatibility.
        let trace_summary = serde_json::json!({
            "span_count": flat.len(),
            "error_count": flat.iter()
                .filter(|r| r["is_error"].as_bool().unwrap_or(false))
                .count(),
            "open_count": flat.iter()
                .filter(|r| r["open"].as_bool().unwrap_or(false)).count(),
            "flagged_count": flat.iter()
                .filter(|r| r["flags"].as_array()
                    .map(|f| !f.is_empty()).unwrap_or(false)).count(),
            "duration_ms": root.span.duration_ms,
            "start_ms": root.span.start_ms,
            "end_ms": root.span.end_ms,
        });
        Some(serde_json::json!({
            "v": 1,
            "kind": "trace-waterfall",
            "trace_id": root.span.correlation_id,
            "summary": self.summary,
            "trace_summary": trace_summary,
            "roots": [root],
            "flat": flat,
        }))
    }

    /// Console waterfall: one line per span, bar scaled to `width`
    /// columns over the forest window; flags appended honestly.
    pub fn render_text(&self, width: usize) -> String {
        let width = width.clamp(10, 200);
        let window = self.summary.window_ms.unwrap_or(0).max(1) as f64;
        let mut rows = Vec::new();
        for root in &self.roots {
            flatten(root, self.summary.window_ms.unwrap_or(0), &mut rows);
        }
        let mut out = String::new();
        for row in rows {
            let offset = row["offset_ms"].as_u64().unwrap_or(0) as f64;
            let dur = row["duration_ms"].as_u64().map(|d| d as f64);
            let lead = ((offset / window) * width as f64) as usize;
            let bar_len = dur.map(|d| (((d / window) * width as f64).ceil() as usize).max(1))
                .unwrap_or(1);
            let bar: String = std::iter::repeat_n(' ', lead.min(width))
                .chain(std::iter::repeat_n(
                    if row["open"].as_bool().unwrap_or(false) { '>' } else { '#' },
                    bar_len.min(width.saturating_sub(lead.min(width)).max(1)),
                )).collect();
            let flags = row["flags"].as_array()
                .map(|f| f.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(","))
                .unwrap_or_default();
            out.push_str(&format!(
                "{}{} {} {} [{}]{} {}\n",
                "  ".repeat(row["depth"].as_u64().unwrap_or(0) as usize),
                row["operation"].as_str().unwrap_or(""),
                row["section"].as_str().unwrap_or(""),
                match row["duration_ms"].as_u64() {
                    Some(d) => format!("{d}ms"),
                    None => "open".to_string(),
                },
                bar,
                if flags.is_empty() { String::new() } else { format!(" !{flags}") },
                row["correlation_id"].as_str().unwrap_or(""),
            ));
        }
        out
    }
}

fn flatten(node: &TraceNode, window_ms: u64, out: &mut Vec<serde_json::Value>)
    -> (usize, usize)
{
    let sp = &node.span;
    let row_at = out.len();
    out.push(serde_json::Value::Null); // filled after children (subtree counts)
    let mut subtree_spans = 1usize;
    let mut subtree_errors = usize::from(sp.is_error());
    let mut child_duration: u64 = 0;
    for child in &node.children {
        let (spans, errors) = flatten(child, window_ms, out);
        subtree_spans += spans;
        subtree_errors += errors;
        child_duration = child_duration
            .saturating_add(child.span.duration_ms.unwrap_or(0));
    }
    let self_ms = sp.duration_ms.map(|d| d.saturating_sub(child_duration));
    let fraction = |value: u64| {
        if window_ms == 0 { 0.0 } else { value as f64 / window_ms as f64 }
    };
    out[row_at] = serde_json::json!({
        "correlation_id": sp.correlation_id,
        "parent_correlation_id": sp.parent_correlation_id,
        "depth": node.depth,
        "offset_ms": node.offset_ms,
        "duration_ms": sp.duration_ms,
        "self_ms": self_ms,
        "wall_ms": sp.wall_ms,
        "child_count": node.children.len(),
        "subtree_span_count": subtree_spans,
        "subtree_error_count": subtree_errors,
        "has_error": subtree_errors > 0,
        "is_error": sp.is_error(),
        "offset_fraction": fraction(node.offset_ms),
        "width_fraction": sp.duration_ms.map(fraction),
        "start_ms": sp.start_ms,
        "end_ms": sp.end_ms,
        "last_activity_ms": sp.last_activity_ms,
        "section": sp.section,
        "site": sp.site,
        "kind": sp.kind,
        "operation": sp.operation,
        "model": sp.model,
        "outcome": sp.outcome,
        "code": sp.code,
        "open": sp.open,
        "event_count": sp.event_count,
        "progress_count": sp.progress_count,
        "first_seq": sp.first_seq,
        "prompt_version_hash": sp.prompt_version_hash,
        "prompt_version": sp.prompt_version,
        "flags": sp.flags.names(),
    });
    (subtree_spans, subtree_errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(seq: u64, ts: u64, corr: &str, parent: Option<&str>, phase: &str,
          op: &str, extra: &str) -> String {
        let parent = parent.map(|p| format!(r#","parent_correlation_id":"{p}""#))
            .unwrap_or_default();
        format!(r#"{{"seq":{seq},"ts_ms":{ts},"section":"gateway","kind":"gateway","operation":"{op}","phase":"{phase}","correlation_id":"{corr}"{parent}{extra}}}"#)
    }

    #[test]
    fn tree_waterfall_offsets_and_children() {
        let text = [
            ev(1, 1000, "root", None, "start", "chat", ""),
            ev(2, 1100, "child", Some("root"), "start", "dispatch", ""),
            ev(3, 1150, "child", Some("root"), "progress", "dispatch", ""),
            ev(4, 1300, "child", Some("root"), "finish", "dispatch",
               r#","duration_ms":200,"outcome":"ok""#),
            ev(5, 1500, "root", None, "finish", "chat",
               r#","duration_ms":500,"outcome":"ok""#),
            r#"{"seq":6,"ts_ms":1600,"section":"core","code":"legacy"}"#.into(),
            "not json".into(),
        ].join("\n");
        let f = build_from_jsonl(&text);
        assert_eq!(f.summary.span_count, 2);
        assert_eq!(f.summary.root_count, 1);
        assert_eq!(f.summary.malformed_lines, 1);
        assert_eq!(f.summary.skipped_no_correlation, 1);
        assert_eq!(f.summary.window_ms, Some(500));
        let root = &f.roots[0];
        assert_eq!(root.children.len(), 1);
        assert_eq!(root.children[0].offset_ms, 100);
        assert_eq!(root.children[0].depth, 1);
        assert_eq!(root.children[0].span.progress_count, 1);
        assert!(!root.span.flags.any());
        let j = f.waterfall_json();
        assert_eq!(j["flat"].as_array().unwrap().len(), 2);
        assert_eq!(j["flat"][1]["duration_ms"], 200);
        // Lookup by child id returns its whole trace.
        let one = f.trace_json("child").unwrap();
        assert_eq!(one["trace_id"], "root");
        assert!(f.trace_json("nope").is_none());
        let txt = f.render_text(50);
        assert!(txt.contains("chat") && txt.contains("500ms") && txt.contains('#'));
    }

    #[test]
    fn orphan_abandoned_orphan_close_flagged_honestly() {
        let text = [
            // Orphan: parent absent. Also abandoned (start, no terminal).
            ev(1, 100, "orphan", Some("gone"), "start", "chat", ""),
            // Orphan close: terminal, no start.
            ev(2, 200, "lost-start", None, "error", "chat",
               r#","duration_ms":5,"outcome":"failed","code":"X""#),
            // Abandoned outcome (guard dropped).
            ev(3, 300, "dropped", None, "start", "chat", ""),
            ev(4, 400, "dropped", None, "error", "chat",
               r#","outcome":"abandoned","code":"OPERATION_ABANDONED""#),
            // Duplicate terminal.
            ev(5, 500, "dup", None, "start", "chat", ""),
            ev(6, 600, "dup", None, "finish", "chat", r#","outcome":"ok""#),
            ev(7, 700, "dup", None, "finish", "chat", r#","outcome":"ok""#),
        ].join("\n");
        let f = build_from_jsonl(&text);
        assert_eq!(f.summary.orphan_count, 1);
        assert_eq!(f.summary.abandoned_count, 2);
        assert_eq!(f.summary.orphan_close_count, 1);
        assert_eq!(f.summary.open_count, 1);
        let orphan = f.roots.iter().find(|r| r.span.correlation_id == "orphan").unwrap();
        assert!(orphan.span.open && orphan.span.duration_ms.is_none());
        assert!(orphan.span.flags.orphan && orphan.span.flags.abandoned);
        let j = f.waterfall_json();
        let dup = j["flat"].as_array().unwrap().iter()
            .find(|r| r["correlation_id"] == "dup").unwrap();
        assert_eq!(dup["flags"], serde_json::json!(["duplicate_terminal"]));
        assert!(f.render_text(40).contains("!orphan,abandoned"));
    }

    #[test]
    fn cycle_and_clock_skew_do_not_hang_or_hide() {
        let text = [
            ev(1, 100, "a", Some("b"), "start", "op", ""),
            ev(2, 110, "b", Some("a"), "start", "op", ""),
            ev(3, 120, "self", Some("self"), "start", "op", ""),
            ev(4, 500, "skew", None, "start", "op", ""),
            ev(5, 400, "skew", None, "finish", "op", r#","outcome":"ok""#),
        ].join("\n");
        let f = build_from_jsonl(&text);
        assert_eq!(f.summary.span_count, 4);
        assert!(f.roots.iter().any(|r| r.span.flags.cycle));
        let skew = f.roots.iter().find(|r| r.span.correlation_id == "skew").unwrap();
        assert!(skew.span.flags.clock_skew);
    }

    #[test]
    fn prompt_hash_link_only_no_details_text() {
        let hash = "a".repeat(64);
        // As written by prompt_versions::apply_to_event: dash-grouped.
        let dashed = crate::prompt_versions::dashed_hash(&hash);
        let text = ev(1, 100, "r", None, "start", "chat",
            &format!(r#","details":{{"promptversion_hash":"{dashed}","promptversion":3,"prompt":"SECRET TEXT","note":"hello"}}"#));
        let f = build_from_jsonl(&text);
        assert_eq!(f.roots[0].span.prompt_version_hash.as_deref(), Some(hash.as_str()));
        assert_eq!(f.roots[0].span.prompt_version, Some(3));
        let j = f.waterfall_json().to_string();
        assert!(!j.contains("SECRET") && !j.contains("hello"));
        // Non-hex "hash" is refused, not propagated.
        let bad = ev(1, 100, "r", None, "start", "chat",
            r#","details":{"promptversion_hash":"not a hash!"}"#);
        assert!(build_from_jsonl(&bad).roots[0].span.prompt_version_hash.is_none());
    }

    #[test]
    fn empty_and_missing_file() {
        let f = build_from_jsonl("");
        assert_eq!(f.summary.span_count, 0);
        assert_eq!(f.waterfall_json()["flat"].as_array().unwrap().len(), 0);
        assert!(build_from_file(Path::new("/nonexistent/bugs.jsonl")).is_err());
    }
    #[test]
    fn wave11_flags_query_and_frontend_rows() {
        let text = [
            ev(1, 1000, "root", None, "start", "chat", ""),
            ev(2, 1100, "root", None, "start", "chat", ""),
            ev(3, 1200, "child", Some("root"), "start", "dispatch", ""),
            ev(4, 1400, "child", Some("other"), "error", "dispatch",
               r#","duration_ms":999999,"outcome":"failed","code":"UPSTREAM_TIMEOUT""#),
            ev(5, 1500, "child", Some("root"), "progress", "dispatch", ""),
            ev(6, 1600, "root", None, "finish", "chat",
               r#","duration_ms":600,"outcome":"ok""#),
            ev(7, 1700, "solo", None, "sideways", "chat", ""),
        ].join("\n");
        let f = build_from_jsonl(&text);
        let j = f.waterfall_json();
        let flat = j["flat"].as_array().unwrap();
        assert_eq!(flat.len(), f.summary.span_count);
        let root = flat.iter().find(|r| r["correlation_id"] == "root").unwrap();
        assert_eq!(root["child_count"], 1);
        assert_eq!(root["subtree_span_count"], 2);
        assert_eq!(root["subtree_error_count"], 1);
        assert_eq!(root["has_error"], true);
        assert!(root["self_ms"].as_u64().unwrap() <= 600);
        assert!(root["flags"].as_array().unwrap()
            .iter().any(|v| v == "duplicate_start"));
        let child = flat.iter().find(|r| r["correlation_id"] == "child").unwrap();
        let flags: Vec<&str> = child["flags"].as_array().unwrap()
            .iter().filter_map(|v| v.as_str()).collect();
        assert!(flags.contains(&"parent_conflict"), "{flags:?}");
        assert!(flags.contains(&"event_after_terminal"), "{flags:?}");
        assert!(flags.contains(&"duration_mismatch"), "{flags:?}");
        assert_eq!(f.summary.unknown_phase_events, 1);
        // Query: only error traces, paginated, counts honest.
        let q = f.waterfall_query_json(&WaterfallQuery {
            only_errors: true, limit_roots: Some(1), ..Default::default()
        });
        assert_eq!(q["query"]["matched_roots"], 1);
        assert_eq!(q["query"]["returned_roots"], 1);
        assert_eq!(q["query"]["total_roots"], 2);
        let one = f.trace_json("child").unwrap();
        assert_eq!(one["trace_summary"]["span_count"], 2);
        assert_eq!(one["trace_summary"]["error_count"], 1);
    }

    #[test]
    fn wave11_deep_chain_rerooted_not_dropped_or_cycle() {
        let mut lines = Vec::new();
        for i in 0..80 {
            let parent = if i == 0 { None } else { Some(format!("s{}", i - 1)) };
            lines.push(ev(i as u64 + 1, 1000 + i as u64 * 10,
                &format!("s{i}"), parent.as_deref(), "start", "op", ""));
        }
        let f = build_from_jsonl(&lines.join("\n"));
        assert_eq!(f.summary.span_count, 80);
        let flat = f.waterfall_json()["flat"].as_array().unwrap().len();
        assert_eq!(flat, 80, "no span dropped at the depth cap");
        assert!(f.summary.depth_capped_count >= 1);
        let flat = f.waterfall_json()["flat"].as_array().unwrap().clone();
        assert!(flat.iter().all(|r| !r["flags"].as_array().unwrap()
            .iter().any(|v| v == "cycle")));
    }
}
