//! Monitor-cycle fault-injection suite (wave 11, lane 10).
//!
//! Ali's monitor-cycle rule: test inside the sections' own shapes,
//! compare the monitor's findings against ground truth, upgrade the
//! monitor when it misses the exact problem, fix, and repeat. This
//! module is that comparison as runnable code, not a one-off test:
//!
//! - [`fault_catalog`] — ground-truth faults across all ten sections
//!   (simulated: written through the real [`BugMonitor`] to a caller
//!   path, then read back and compared field by field).
//! - [`run_missing_event_suite`] — mutations of a healthy file (dropped
//!   terminal/start/middle, duplicates, orphans, stale heartbeat, …);
//!   each must be detected by name, or the monitor is upgraded.
//! - [`classification_corpus`] — cause code → expected category /
//!   confidence / retryable, including conflict spellings.
//! - [`leak_corpus`] — adversarial secret/PII/message-text inputs that
//!   must never appear in `bugs.jsonl` or in any read-side view
//!   (summary, audit, issues, metrics, trace waterfall, text render).
//! - [`grouping_pairs`] — issue fingerprint merge/split quality pairs.
//!
//! Everything is simulated/local: no network, no real accounts, no
//! real secrets (canaries are synthetic). Live proof on Ali's machine
//! and signed-in sites remains separate and unproven here.

use crate::bug_monitor::{
    audit_events, classify_cause_code, is_sensitive_key, redact_text,
    sanitize_identifier, summarize_events, BugMonitor, BugMonitorConfig,
    Cause, EventKind, Outcome, Section, SummaryFilter,
};
use crate::monitor_issues::{
    analyze_monitor, fingerprint_event, render_metrics_text, IssueStore,
    MetricsSnapshot,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::path::Path;

/// Monitor capabilities before wave 11 (see [`MONITOR_CAPABILITIES`]:
/// the first this-many entries). Counted from the shipped core surface:
/// one file/seq/rotation/group-commit, pairing + stream guards,
/// classification, redaction family, summary/audit family, grouping +
/// sidecar + metrics, trace waterfall, prompt-hash link, alerts,
/// validate summary, missed-write counter.
pub const CAPABILITIES_BEFORE_WAVE11: usize = 28;

/// Every monitor capability after wave 11, in the order it arrived.
/// The wave-11 delta is `len() - CAPABILITIES_BEFORE_WAVE11`.
pub const MONITOR_CAPABILITIES: &[&str] = &[
    // --- before wave 11 (28) ---
    "one append-only bugs.jsonl for all sections",
    "monotonic seq with rotation and torn-line isolation",
    "group-commit sync (error events sync immediately)",
    "start/finish/error pairing guards with abandoned-on-drop",
    "stream lifecycle guards with seven exact stream faults",
    "cause classification: category, confidence, rule, retryable, HTTP status",
    "English next-step hints per cause",
    "free-text secret redaction",
    "sensitive detail keys refused (length only)",
    "message-text guard and text fingerprints for details",
    "identifier sanitization",
    "summary aggregation by section/site/kind/phase/outcome/code/category",
    "seq gap, duplicate and out-of-order detection",
    "orphan, duplicate, mismatched and missing-duration close detection",
    "taxonomy violations and sections-missing blind spots",
    "heartbeat staleness detection",
    "causality chains and root-cause attribution",
    "expected-vs-actual ground-truth audit",
    "self-check that self-records monitor blind spots",
    "issue grouping by fingerprint",
    "issue triage sidecar with regression and snooze",
    "Prometheus metrics with bounded labels",
    "trace waterfall forest with orphan/abandoned/cycle/skew flags",
    "trace text waterfall render",
    "hash-only prompt-version link in traces",
    "alert rules over monitor events",
    "validate bug-summary view",
    "missed-write counter",
    // --- wave 11 (22) ---
    "fault-injection ground-truth suite across all ten sections",
    "missing-event mutation suite with named detection verdicts",
    "classification corpus check with confidence accuracy",
    "leak adversarial corpus across write and read surfaces",
    "grouping quality merge/split pair suite",
    "canonical HTTP/stream grouping with derived low-confidence (grouping v2)",
    "route-slash, UUID and query signature normalization",
    "cookie-header, quoted-passphrase and auth-scheme redaction state machine",
    "concatenated, zero-width and percent-encoded secret-name detection",
    "IBAN, UUID, hex, padded-base64 and ungrouped-digit PII shapes",
    "safe correlation and stored-identifier read-side leak barrier",
    "structured last_error view (details never copied)",
    "last-activity staleness (idle time, not start age)",
    "correlation-reuse generations stay visible as open",
    "phase, outcome and cause-aware expected audit with detailed findings",
    "uncorrelated-start and unknown-phase detection",
    "trace duplicate-start, parent/identity conflict, event-after-terminal and duration-mismatch flags",
    "trace depth-cap re-rooting (no span silently dropped)",
    "waterfall query, filter and root pagination API for the frontend",
    "flat self-time, subtree counts and bar fractions for the frontend",
    "scoped trace_summary for a single trace",
    "capability registry with before/after counts",
    // --- wave 12 (1) ---
    "telegram as a first-class monitor section with fault ground truth",
    // --- wave 13 (5) ---
    "telegram-token, connection-string, PEM, fullwidth and grouped-PII redaction shapes",
    "stream-generation reuse, after-terminal, self-parent, seq-zero and codeless-error detection",
    "semantic HTTP synonym grouping (grouping v3) with telegram metric labels",
    "monotonic timestamps, directory-sync durability and retention-safe config merge",
    "memoized root-cause and causality-chain walks with bounded startup resume scan",
    // --- wave 14 (3) ---
    "dotted-token, fullwidth/entity/confusable-key, home-path and underscore-card redaction shapes",
    "empty-file and future-timestamp audit verdicts (no healthy-by-absence)",
    "monitor-cycle verdict includes every suite (wave13/wave14 cannot fail silently)",
    // --- wave 15 (1) ---
    "security audit: smuggling/SSRF gates, XML/bracket/PII redaction, progress/parent/outcome truthfulness",
    // --- wave 16 (5) ---
    "concatenated sensitive-key, grouped-phone and digest-nonce redaction",
    "read-side cause-code, signature, affected-set and log-section leak barrier",
    "cross-view error agreement across filter, audit chains and trace views",
    "particle-field malformed detection and outcome-vocabulary consistency",
    "verdict and blind-spot marker name every problem class; representative, retryable and stream-generation truth",
    // --- wave 19 (1) ---
    "agent-step timeline schema v1: goal/plan/observe/act/validate/retry/handoff/artifact, integer ms timing, UPPER_SNAKE cause/next codes, identifiers only (no secrets, prompt or page text), no-progress/retry-loop/missing-validate alerts",
    // --- wave 20 (3) ---
    "agent-timeline gate alerts: approval bypass, act after handoff, retry after refusal or without failure, vacuous validate, goal not first, role mismatch, missing cause code, seq gap from 1",
    "agent/workflow cause classification: no-progress, retry-loop, validation, approval, safety refusal, checkpoint, workspace lock, transfer incomplete",
    "webhook URL credential redaction: discord/slack/generic webhook path tokens never survive",
];

/// One ground-truth fault to inject through the real monitor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectedFault {
    pub section: Section,
    pub site: Option<&'static str>,
    pub kind: EventKind,
    pub operation: &'static str,
    pub code: &'static str,
    pub category: &'static str,
    pub confidence: &'static str,
    pub retryable: bool,
}

const fn fault(
    section: Section, site: Option<&'static str>, kind: EventKind,
    operation: &'static str, code: &'static str, category: &'static str,
    confidence: &'static str, retryable: bool,
) -> InjectedFault {
    InjectedFault { section, site, kind, operation, code, category, confidence, retryable }
}

/// Ground-truth faults across every section (simulated shapes of the
/// real sections: gateway provider errors, website particles, media,
/// news, scanner, installer, core, MCP, orchestration).
pub fn fault_catalog() -> Vec<InjectedFault> {
    use EventKind as K;
    use Section as S;
    vec![
        fault(S::Gateway, None, K::Gateway, "chat", "PROVIDER_HTTP_429", "rate-limited", "high", true),
        fault(S::Gateway, None, K::Gateway, "chat", "PROVIDER_QUOTA_EXCEEDED", "rate-limited", "high", true),
        fault(S::Gateway, None, K::Gateway, "chat", "TOO_MANY_REQUESTS", "rate-limited", "high", true),
        fault(S::Gateway, None, K::Gateway, "chat", "PROVIDER_HTTP_401", "auth", "high", false),
        fault(S::Gateway, None, K::Gateway, "chat", "INVALID_API_KEY", "auth", "high", false),
        fault(S::Gateway, None, K::Gateway, "chat", "UPSTREAM_TIMEOUT", "timeout", "high", true),
        fault(S::Gateway, None, K::Gateway, "chat", "BAD_GATEWAY", "network", "high", true),
        fault(S::Gateway, None, K::Gateway, "chat", "EMPTY_REPLY", "network", "medium", true),
        fault(S::Gateway, None, K::Gateway, "chat", "CONTEXT_LENGTH_EXCEEDED", "config", "medium", false),
        fault(S::Gateway, None, K::StreamEnd, "chat-stream", "STREAM_BACKPRESSURE_STALL", "busy", "high", true),
        fault(S::Gateway, None, K::StreamEnd, "chat-stream", "STREAM_FIRST_CHUNK_TIMEOUT", "timeout", "high", true),
        fault(S::Orchestration, None, K::Orchestration, "run-step", "TOOL_TIMEOUT", "timeout", "high", true),
        fault(S::Orchestration, None, K::Orchestration, "run-step", "OPERATION_CANCELLED", "cancelled", "high", false),
        fault(S::Orchestration, None, K::Storage, "checkpoint", "DISK_FULL", "io", "medium", false),
        fault(S::Website, Some("arena"), K::Dispatch, "chat", "SITE_REFUSED_HTTP_418", "site-refused", "high", false),
        fault(S::Website, Some("arena"), K::Verification, "human-check", "CAPTCHA_HTTP_403", "verification", "high", false),
        fault(S::Website, Some("duckai"), K::Login, "sign-in", "LOGIN_REQUIRED", "auth", "high", false),
        fault(S::Website, Some("duckai"), K::Cookie, "validate", "COOKIE_EXPIRED", "auth", "high", false),
        fault(S::Website, Some("gemma"), K::Dispatch, "chat", "SELECTOR_DRIFT", "mapping", "high", false),
        fault(S::Website, Some("gemma"), K::ModelSelect, "pick-model", "MODEL_NOT_FOUND", "mapping", "medium", false),
        fault(S::Website, Some("t3-chat"), K::Busy, "wait-reply", "SITE_BUSY", "busy", "high", true),
        fault(S::Website, Some("t3-chat"), K::Browser, "open-tab", "BROWSER_NOT_FOUND", "browser", "medium", true),
        fault(S::Media, None, K::Media, "transcode", "PARSE_FAILED", "parse", "high", false),
        fault(S::Media, None, K::Storage, "save", "PERMISSION_DENIED", "auth", "medium", false),
        fault(S::News, None, K::News, "fetch", "FEED_UNREACHABLE", "network", "high", true),
        fault(S::News, None, K::News, "parse", "MALFORMED_FEED", "parse", "high", false),
        fault(S::Scanner, None, K::Scanner, "probe", "CONNECTION_REFUSED", "network", "high", true),
        fault(S::Scanner, None, K::Scanner, "probe", "DNS_FAILED", "network", "high", true),
        fault(S::Telegram, Some("api.telegram.org"), K::Connect, "poll-updates", "TELEGRAM_HTTP_429", "rate-limited", "high", true),
        fault(S::Telegram, Some("api.telegram.org"), K::Tool, "moderate", "LOGIN_REQUIRED", "auth", "high", false),
        fault(S::Installer, None, K::Installer, "install", "CONFIG_MISSING", "config", "medium", false),
        fault(S::Installer, None, K::Storage, "write-files", "FILE_NOT_FOUND", "io", "medium", false),
        fault(S::Core, None, K::Monitor, "self-check", "MONITOR_BLIND_SPOT", "internal", "high", false),
        fault(S::Core, None, K::Config, "load", "INVALID_CONFIG", "config", "medium", false),
        fault(S::Mcp, None, K::Tool, "call-tool", "TOOL_NOT_WIRED", "tool", "medium", false),
        fault(S::Mcp, None, K::Dispatch, "call-tool", "UPSTREAM_HTTP_503", "network", "medium", true),
    ]
}

/// Outcome of one suite: scenarios run, passed, and named failures.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SuiteReport {
    pub scenarios: usize,
    pub passed: usize,
    pub failures: Vec<String>,
}

impl SuiteReport {
    fn check(&mut self, name: &str, ok: bool, detail: String) {
        self.scenarios += 1;
        if ok {
            self.passed += 1;
        } else {
            self.failures.push(format!("{name}: {detail}"));
        }
    }
    pub fn all_passed(&self) -> bool {
        self.passed == self.scenarios && self.failures.is_empty()
    }
}

/// Inject the whole fault catalog through a real monitor at `path`
/// (caller supplies a scratch path; the file is created/appended by
/// the monitor) and compare findings vs ground truth: per-fault
/// category/confidence/retryable in file order, summary category
/// totals, issue error count, and audit health.
pub fn run_fault_injection(path: &Path) -> SuiteReport {
    let catalog = fault_catalog();
    let monitor = BugMonitor::with_config(BugMonitorConfig {
        path: path.to_path_buf(),
        sync_on_write: false,
        ..BugMonitorConfig::default()
    });
    for item in &catalog {
        monitor.point(
            item.section.clone(), item.site, item.kind, item.operation,
            Outcome::Failed, Some(Cause::new(item.code)),
        );
    }
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let errors: Vec<serde_json::Value> = text.lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|event| event["phase"] == "error")
        .collect();
    let mut report = SuiteReport::default();
    report.check("fault-count", errors.len() == catalog.len(),
        format!("expected {} error events, found {}", catalog.len(), errors.len()));
    for (item, event) in catalog.iter().zip(errors.iter()) {
        let cause = &event["cause"];
        let ok = event["section"] == item.section.as_str()
            && cause["code"] == item.code
            && cause["category"] == item.category
            && cause["confidence"] == item.confidence
            && cause["retryable"] == item.retryable;
        report.check(item.code, ok, format!(
            "expected {}/{}/retryable={} in {}, found {}/{}/retryable={} in {}",
            item.category, item.confidence, item.retryable, item.section.as_str(),
            cause["category"], cause["confidence"], cause["retryable"],
            event["section"]));
    }
    // Summary category totals vs ground truth.
    let summary = summarize_events(&text, &SummaryFilter::default());
    let mut expected_categories: BTreeMap<String, usize> = BTreeMap::new();
    for item in &catalog {
        *expected_categories.entry(item.category.to_string()).or_insert(0) += 1;
    }
    report.check("summary-categories", summary.by_category == expected_categories,
        format!("expected {expected_categories:?}, found {:?}", summary.by_category));
    // Issue grouping sees every injected error exactly once.
    let analysis = analyze_monitor(&text, &IssueStore::default(), 0);
    report.check("issue-error-count",
        analysis.report.error_events == catalog.len() as u64,
        format!("expected {} grouped errors, found {}",
                catalog.len(), analysis.report.error_events));
    // Every section in the catalog reported; none is a blind spot.
    let catalog_sections: Vec<&str> =
        catalog.iter().map(|f| f.section.as_str()).collect();
    for section in Section::ALL {
        if catalog_sections.contains(&section.as_str()) {
            report.check(&format!("section-{}", section.as_str()),
                !summary.sections_missing.contains(&section.as_str().to_string()),
                "section reported faults but summary calls it missing".into());
        }
    }
    report
}

fn healthy_text() -> String {
    // A small healthy slice: paired gateway op, paired website error,
    // complete stream lifecycle, one heartbeat. Audit must be healthy.
    [
        r#"{"seq":1,"ts_ms":1000,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"g1","code":"chat"}"#,
        r#"{"seq":2,"ts_ms":1100,"section":"gateway","kind":"gateway","operation":"chat","phase":"finish","correlation_id":"g1","duration_ms":100,"outcome":"ok","code":"chat"}"#,
        r#"{"seq":3,"ts_ms":1200,"section":"website","site":"arena","kind":"dispatch","operation":"chat","phase":"start","correlation_id":"w1","code":"chat"}"#,
        r#"{"seq":4,"ts_ms":1300,"section":"website","site":"arena","kind":"dispatch","operation":"chat","phase":"error","correlation_id":"w1","duration_ms":100,"outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","retryable":false,"confidence":"high","http_status":418}}"#,
        r#"{"seq":5,"ts_ms":1400,"section":"gateway","kind":"stream-open","operation":"chat-stream","phase":"start","correlation_id":"s1","code":"chat-stream"}"#,
        r#"{"seq":6,"ts_ms":1500,"section":"gateway","kind":"stream-chunk","operation":"chat-stream","phase":"progress","correlation_id":"s1","outcome":"observed","code":"chat-stream"}"#,
        r#"{"seq":7,"ts_ms":1600,"section":"gateway","kind":"stream-end","operation":"chat-stream","phase":"finish","correlation_id":"s1","duration_ms":200,"outcome":"ok","code":"chat-stream"}"#,
        r#"{"seq":8,"ts_ms":1700,"section":"core","kind":"heartbeat","operation":"heartbeat","phase":"finish","outcome":"observed","code":"heartbeat"}"#,
    ].join("\n") + "\n"
}

/// Missing-event detection: mutate a healthy file one fault at a time
/// and require the audit/summary to name exactly that blind spot.
pub fn run_missing_event_suite() -> SuiteReport {
    let healthy = healthy_text();
    let mut report = SuiteReport::default();
    let audit = audit_events(&healthy, Some(2_000), 60_000);
    report.check("healthy-baseline", audit.healthy, audit.verdict_en.clone());

    let lines: Vec<&str> = healthy.lines().collect();
    let without = |index: usize| -> String {
        lines.iter().enumerate()
            .filter(|(i, _)| *i != index)
            .map(|(_, line)| *line).collect::<Vec<_>>().join("\n") + "\n"
    };
    let with_extra = |extra: &str| format!("{healthy}{extra}\n");
    let replace = |from: &str, to: &str| healthy.replacen(from, to, 1);

    // (name, mutated text, audit now, stale threshold, predicate detail)
    let cases: Vec<(&str, String, u64, Box<dyn Fn(&crate::bug_monitor::MonitorAudit) -> bool>)> = vec![
        ("dropped-terminal", without(1), 2_000,
            Box::new(|a| !a.healthy || a.summary.open_operations.contains(&"g1".to_string()))),
        ("dropped-terminal-stale", without(1), 1_000_000,
            Box::new(|a| a.stale_open_operations.iter().any(|op| op.correlation_id == "g1"))),
        ("dropped-start", without(0), 2_000,
            Box::new(|a| a.summary.orphan_closes.contains(&"g1".to_string()) && !a.healthy)),
        ("dropped-middle-seq-gap", without(2), 2_000,
            Box::new(|a| a.summary.seq_gap_count == 1 && !a.healthy)),
        ("duplicate-seq", replace(r#""seq":2"#, r#""seq":1"#), 2_000,
            Box::new(|a| a.summary.duplicate_seqs == [1] && !a.healthy)),
        ("duplicate-terminal", with_extra(
            r#"{"seq":9,"ts_ms":1800,"section":"gateway","kind":"gateway","operation":"chat","phase":"finish","correlation_id":"g1","duration_ms":100,"outcome":"ok","code":"chat"}"#),
            2_000, Box::new(|a| a.summary.duplicate_closes.contains(&"g1".to_string()) && !a.healthy)),
        ("duplicate-start", format!("{healthy}{}\n{}\n",
            r#"{"seq":9,"ts_ms":1800,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"x1","code":"chat"}"#,
            r#"{"seq":10,"ts_ms":1900,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"x1","code":"chat"}"#),
            2_000, Box::new(|a| a.summary.duplicate_starts.contains(&"x1".to_string()) && !a.healthy)),
        ("orphan-parent", replace(r#""correlation_id":"w1","code":"chat"}"#,
            r#""correlation_id":"w1","parent_correlation_id":"gone","code":"chat"}"#),
            2_000, Box::new(|a| a.summary.orphan_parents == ["gone"] && !a.healthy)),
        ("dangling-caused-by", replace(r#""correlation_id":"w1","code":"chat"}"#,
            r#""correlation_id":"w1","caused_by_seq":999,"code":"chat"}"#),
            2_000, Box::new(|a| a.summary.dangling_caused_by == [999] && !a.healthy)),
        ("future-caused-by", replace(r#""correlation_id":"w1","code":"chat"}"#,
            r#""correlation_id":"w1","caused_by_seq":4,"code":"chat"}"#),
            2_000, Box::new(|a| a.summary.dangling_caused_by == [4] && !a.healthy)),
        ("mismatched-close", replace(
            r#""kind":"gateway","operation":"chat","phase":"finish","correlation_id":"g1""#,
            r#""kind":"gateway","operation":"embed","phase":"finish","correlation_id":"g1""#),
            2_000, Box::new(|a| a.summary.mismatched_closes.contains(&"g1".to_string()) && !a.healthy)),
        ("missing-duration", replace(r#","duration_ms":100,"outcome":"ok""#, r#","outcome":"ok""#),
            2_000, Box::new(|a| a.summary.missing_duration_closes.contains(&"g1".to_string()) && !a.healthy)),
        ("duration-mismatch", replace(r#""duration_ms":100,"outcome":"ok""#,
            r#""duration_ms":999999,"outcome":"ok""#),
            2_000, Box::new(|a| a.summary.duration_mismatch_closes.contains(&"g1".to_string()) && !a.healthy)),
        ("taxonomy-violation", replace(
            r#""section":"website","site":"arena","kind":"dispatch""#,
            r#""section":"website","site":"arena","kind":"news""#),
            2_000, Box::new(|a| !a.summary.taxonomy_violations.is_empty() && !a.healthy)),
        ("low-confidence-cause",
            healthy.replace("SITE_REFUSED_HTTP_418", "WEIRD_FAILURE_XYZ")
                .replace(r#""confidence":"high""#, r#""confidence":"low""#),
            2_000, Box::new(|a| !a.summary.low_confidence_causes.is_empty() && !a.healthy)),
        ("stream-missing-open", without(4), 2_000,
            Box::new(|a| a.summary.streams_missing_open.contains(&"s1".to_string()) && !a.healthy)),
        ("stream-duplicate-terminal", with_extra(
            r#"{"seq":9,"ts_ms":1800,"section":"gateway","kind":"stream-end","operation":"chat-stream","phase":"finish","correlation_id":"s1","duration_ms":200,"outcome":"ok","code":"chat-stream"}"#),
            2_000, Box::new(|a| a.summary.duplicate_stream_terminals.contains(&"s1".to_string()) && !a.healthy)),
        ("stale-heartbeat", healthy.clone(), 1_000_000,
            Box::new(|a| a.stale_heartbeat_sections.contains(&"core".to_string()) && !a.healthy)),
        ("uncorrelated-start", with_extra(
            r#"{"seq":9,"ts_ms":1800,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","code":"chat"}"#),
            2_000, Box::new(|a| a.summary.uncorrelated_lifecycle_events == 1 && !a.healthy)),
        ("unknown-phase", with_extra(
            r#"{"seq":9,"ts_ms":1800,"section":"gateway","kind":"gateway","operation":"chat","phase":"sideways","correlation_id":"x1","code":"chat"}"#),
            2_000, Box::new(|a| a.summary.unknown_phase_events == 1 && !a.healthy)),
        ("malformed-line", with_extra("not json at all"), 2_000,
            Box::new(|a| a.summary.malformed_lines == 1 && !a.healthy)),
        ("out-of-order-seq", replace(r#""seq":8"#, r#""seq":0"#), 2_000,
            Box::new(|a| a.summary.out_of_order_events >= 1 && !a.healthy)),
    ];
    for (name, text, now, predicate) in cases {
        let audit = audit_events(&text, Some(now), 60_000);
        report.check(name, predicate(&audit), audit.verdict_en.clone());
    }

    // Stream closed by a non-stream terminal: proven missing terminal.
    let stream_broken = healthy.replacen(
        r#""kind":"stream-end","operation":"chat-stream","phase":"finish""#,
        r#""kind":"gateway","operation":"chat-stream","phase":"finish""#, 1);
    let audit = audit_events(&stream_broken, Some(2_000), 60_000);
    report.check("stream-missing-terminal",
        audit.summary.streams_missing_terminal.contains(&"s1".to_string()) && !audit.healthy,
        audit.verdict_en.clone());

    // Long but actively progressing: not stale (last-activity rule).
    let progressing = [
        r#"{"seq":1,"ts_ms":1000,"section":"gateway","kind":"stream-open","operation":"chat-stream","phase":"start","correlation_id":"s9","code":"chat-stream"}"#,
        r#"{"seq":2,"ts_ms":900000,"section":"gateway","kind":"stream-chunk","operation":"chat-stream","phase":"progress","correlation_id":"s9","outcome":"observed","code":"chat-stream"}"#,
    ].join("\n");
    let audit = audit_events(&progressing, Some(910_000), 60_000);
    report.check("progressing-not-stale",
        audit.stale_open_operations.is_empty() && audit.healthy,
        audit.verdict_en.clone());

    // Correlation reuse after close: second generation visible as open.
    let reused = [
        r#"{"seq":1,"ts_ms":1000,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"r1","code":"chat"}"#,
        r#"{"seq":2,"ts_ms":1100,"section":"gateway","kind":"gateway","operation":"chat","phase":"finish","correlation_id":"r1","duration_ms":100,"outcome":"ok","code":"chat"}"#,
        r#"{"seq":3,"ts_ms":1200,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"r1","code":"chat"}"#,
    ].join("\n");
    let audit = audit_events(&reused, Some(1_300), 60_000);
    report.check("correlation-reuse-open",
        audit.summary.open_operations == ["r1"] && audit.healthy,
        audit.verdict_en.clone());

    // Filtered summary is labelled slice-local.
    let filtered = summarize_events(&healthy, &SummaryFilter {
        section: Some("gateway".into()), ..Default::default()
    });
    report.check("filtered-labelled", filtered.filtered,
        "section-filtered summary must set filtered=true".into());
    report
}

/// Cause-code classification corpus: (code, category, confidence,
/// retryable). Includes conflict spellings where a neighbouring
/// category is the tempting wrong answer.
pub fn classification_corpus() -> Vec<(&'static str, &'static str, &'static str, bool)> {
    vec![
        ("PROVIDER_HTTP_429", "rate-limited", "high", true),
        ("PROVIDER_HTTP429", "rate-limited", "high", true),
        ("STATUS-503", "network", "medium", true),
        ("CAPTCHA_HTTP_403", "verification", "high", false),
        ("LOGIN_HTTP_403", "auth", "medium", false),
        ("SITE_REFUSED_HTTP_418", "site-refused", "high", false),
        ("CONNECTION_REFUSED", "network", "high", true),
        ("OPERATION_ABANDONED", "cancelled", "high", false),
        ("BROWSER_MAPPING_REQUIRED", "mapping", "high", false),
        ("SELECTOR_NOT_FOUND", "mapping", "high", false),
        ("ELEMENT_NOT_FOUND", "mapping", "medium", false),
        ("MODEL_NOT_FOUND", "mapping", "medium", false),
        ("INVALID_API_KEY", "auth", "high", false),
        ("API_KEY_EXPIRED", "auth", "high", false),
        ("TOKEN_EXPIRED", "auth", "high", false),
        ("COOKIE_EXPIRED", "auth", "high", false),
        ("QUOTA_EXCEEDED", "rate-limited", "high", true),
        ("TOO_MANY_REQUESTS", "rate-limited", "high", true),
        ("RATE_LIMITED", "rate-limited", "high", true),
        ("UPSTREAM_TIMEOUT", "timeout", "high", true),
        ("TIMED_OUT", "timeout", "high", true),
        ("SITE_BUSY", "busy", "high", true),
        ("CONTENT_FILTERED", "site-refused", "medium", false),
        ("EMPTY_RESPONSE", "network", "medium", true),
        ("BAD_GATEWAY", "network", "high", true),
        ("SERVICE_UNAVAILABLE", "network", "high", true),
        ("BROKEN_PIPE", "network", "high", true),
        ("CONTEXT_LENGTH_EXCEEDED", "config", "medium", false),
        ("DISK_FULL", "io", "medium", false),
        ("OUT_OF_MEMORY", "io", "medium", false),
        ("FILE_NOT_FOUND", "io", "medium", false),
        ("PERMISSION_DENIED", "auth", "medium", false),
        ("INVALID_CONFIG", "config", "medium", false),
        ("MALFORMED_JSON", "parse", "high", false),
        ("STREAM_BACKPRESSURE_STALL", "busy", "high", true),
        ("STREAM_CLIENT_DISCONNECT", "cancelled", "high", false),
        ("STREAM_MISSING_TERMINAL", "internal", "high", false),
        ("MONITOR_BLIND_SPOT", "internal", "high", false),
        ("PROVIDER_FAILED", "unknown", "low", false),
        ("WHATEVER_XYZ", "unknown", "low", false),
    ]
}

pub fn run_classification_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    for (code, category, confidence, retryable) in classification_corpus() {
        let found = classify_cause_code(code);
        let ok = found.category.as_str() == category
            && found.confidence.as_str() == confidence
            && found.retryable == retryable;
        report.check(code, ok, format!(
            "expected {category}/{confidence}/retryable={retryable}, found {}/{}/retryable={} via {}",
            found.category.as_str(), found.confidence.as_str(),
            found.retryable, found.matched_rule));
    }
    report
}

/// Adversarial leak corpus: (label, free-text input, needle that must
/// never survive redaction). All canaries are synthetic.
pub fn leak_corpus() -> Vec<(&'static str, String, &'static str)> {
    // Arabic-Indic digit fixture built at runtime from ASCII digits so
    // no Arabic-script byte cluster exists in the shipped binary
    // (English-only gate over release artifacts).
    let arabic_digits = |ascii: &str| -> String {
        ascii.chars().map(|c| match c.to_digit(10) {
            Some(d) => char::from_u32(0x660 + d).unwrap_or(c),
            None => c,
        }).collect()
    };
    let arabic_phone = format!("call {} now", arabic_digits("0700 123 4567"));
    let arabic_needle: &'static str =
        Box::leak(arabic_digits("123").into_boxed_str());
    vec![
        ("bearer", "Authorization: Bearer canarytokenvalue1".into(), "canarytokenvalue1"),
        ("auth-token-scheme", "Authorization: Token canarytokenvalue2".into(), "canarytokenvalue2"),
        ("auth-digest-scheme", "Authorization: Digest canarytokenvalue3".into(), "canarytokenvalue3"),
        ("password-is-colon", "password is: canarypassword1".into(), "canarypassword1"),
        ("pwd", "pwd: canarypassword2".into(), "canarypassword2"),
        ("quoted-passphrase", "password=\"canary horse battery staple\" end".into(), "horse battery"),
        ("cookie-second-pair", "Cookie: theme=dark; sessionid=canarycookievalue1".into(), "canarycookievalue1"),
        ("set-cookie-id", "Set-Cookie: id=canarycookievalue2; Path=/; HttpOnly".into(), "canarycookievalue2"),
        ("cookie-semicolon-one-token", "a=1;sessionid=canarycookievalue3".into(), "canarycookievalue3"),
        ("percent-encoded", "token%3Dcanarytokenvalue4".into(), "canarytokenvalue4"),
        ("zero-width", "pass\u{200b}word=canarypassword3".into(), "canarypassword3"),
        ("api-key-two-words", "api key is canarykeyvalue1".into(), "canarykeyvalue1"),
        ("json-password", "{\"password\":\"canarypassword4\"}".into(), "canarypassword4"),
        ("url-query", "see https://x.example/cb?token=canarytokenvalue5 now".into(), "canarytokenvalue5"),
        ("url-reset-path", "see https://x.example/reset/canarytokenvalue6 now".into(), "canarytokenvalue6"),
        ("email", "mail canary.user@example.com failed".into(), "canary.user@"),
        ("phone-ungrouped", "call 0700123456 now".into(), "0700123456"),
        ("ssn-ungrouped", "id 123456789 end".into(), "123456789"),
        ("iban", "iban DE89370400440532013000 end".into(), "DE89370400440532013000"),
        ("uuid-session", "session 550e8400-e29b-41d4-a716-446655440000 end".into(), "550e8400"),
        ("hex-session", "id abcdef1234567890abcdef12 end".into(), "abcdef1234567890abcdef12"),
        ("card-grouped", "card 4111 1111 1111 1111 end".into(), "4111"),
        ("otp", "otp: 123456 end".into(), "123456"),
        // Wave 13 adversarial shapes (synthetic canaries only).
        ("telegram-bot-token",
            "failed for 123456789:AAEcanaryTelegramTokenValue-1234567890ab end".into(),
            "AAEcanaryTelegramTokenValue"),
        ("telegram-bot-url",
            "see https://api.telegram.org/bot123456789:AAEcanaryTelegramTokenValue-1234567890ab/getMe end".into(),
            "AAEcanaryTelegramTokenValue"),
        ("hyphenated-opaque-token",
            "id AbC123xYz-9QwErTy456-UiOpAsDf789-GhJkL012 end".into(),
            "AbC123xYz-9QwErTy456"),
        ("connection-string-userinfo",
            "db postgres://svcuser:canarydbpassword1@db.example:5432/app failed".into(),
            "canarydbpassword1"),
        ("pem-private-key",
            // Assembled at runtime so shipped binaries never carry a
            // literal private-key header (release secret scan).
            ["-----BEGIN", "PRIVATE", "KEY-----",
             "canarypemmaterial0123456789",
             "-----END", "PRIVATE", "KEY-----"].join(" "),
            "canarypemmaterial0123456789"),
        ("fullwidth-separator",
            "password\u{ff1a}canarypassword9 end".into(), "canarypassword9"),
        ("dotted-card", "card 4111.1111.1111.1111 end".into(), "4111.1111"),
        ("parenthesized-phone", "call (070) 123 4567 now".into(), "123 4567"),
        // Wave 14 adversarial shapes (synthetic canaries only).
        ("refresh-token-armed", "refresh_token: canaryrefreshvalue1 end".into(),
            "canaryrefreshvalue1"),
        ("api-token-armed", "api_token: canaryapitokenvalue1 end".into(),
            "canaryapitokenvalue1"),
        ("private-key-armed", "private_key: canaryprivatekeyvalue1 end".into(),
            "canaryprivatekeyvalue1"),
        ("dotted-opaque-token",
            concat!("id MTIzNDU2Nzg5MDEyMzQ1Njc4OTA", ".GaBcDe.", "FgHiJkLmNoPqRsTuVwXyZ0123456789abcd end").into(),
            "FgHiJkLmNoPqRsTuVwXyZ"),
        ("fullwidth-digits-card",
            "card \u{ff14}\u{ff11}\u{ff11}\u{ff11} \u{ff11}\u{ff11}\u{ff11}\u{ff11} \u{ff11}\u{ff11}\u{ff11}\u{ff11} \u{ff11}\u{ff11}\u{ff11}\u{ff11} end".into(),
            "\u{ff14}\u{ff11}\u{ff11}\u{ff11}"),
        ("arabic-indic-digits-phone", arabic_phone, arabic_needle),
        ("fullwidth-key",
            "\u{ff50}\u{ff41}\u{ff53}\u{ff53}\u{ff57}\u{ff4f}\u{ff52}\u{ff44}\u{ff1d}canaryfullwidthvalue1 end".into(),
            "canaryfullwidthvalue1"),
        ("html-entity-separator", "password&#61;canaryentityvalue1 end".into(),
            "canaryentityvalue1"),
        ("html-entity-hex-separator", "token&#x3d;canaryentityvalue2 end".into(),
            "canaryentityvalue2"),
        ("confusable-key", "p\u{430}ssword=canaryconfusablevalue1 end".into(),
            "canaryconfusablevalue1"),
        ("windows-home-path",
            "open C:\\Users\\canaryuser\\AppData\\secret.txt failed".into(),
            "canaryuser"),
        ("unix-home-path", "open /home/canaryuser2/.config/app.json failed".into(),
            "canaryuser2"),
        ("underscore-card", "card 4111_1111_1111_1111 end".into(), "4111_1111"),
        ("assignment-then-trigger",
            "upstream failed api_key=canaryassignvalue1 password is canaryassignvalue2".into(),
            "canaryassignvalue2"),
        // Wave 15 adversarial shapes (synthetic canaries only).
        ("xml-password",
            "<password>canaryxmlvalue1</password> failed".into(),
            "canaryxmlvalue1"),
        ("bracket-key",
            "data[password]=canarybracketvalue1 failed".into(),
            "canarybracketvalue1"),
        ("cvv", "cvv: 987 end".into(), "987"),
        ("digest-response",
            "Authorization: Digest username=canaryuser1, response=canarydigestvalue1".into(),
            "canarydigestvalue1"),
        ("url-opaque-share-segment",
            "see https://x.example/share/AbC123xYz9QwErTy end".into(),
            "AbC123xYz9QwErTy"),
        ("paren-phone-nospace", "call (070)1234567 now".into(), "1234567"),
    ]
}

/// Leak suite: free-text corpus, sensitive keys, identifier shapes,
/// and every read-side view over a hand-edited file carrying canaries
/// in every field (operation/site/model/code/details/cause/next-step/
/// correlation). No needle may appear in any output.
pub fn run_leak_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    for (label, input, needle) in leak_corpus() {
        let redacted = redact_text(&input);
        report.check(label, !redacted.contains(needle),
            format!("needle survived redaction: {redacted}"));
    }
    for key in ["accessToken", "sessionid", "PHPSESSID", "mytoken",
                "userpassword", "csrf", "pwd", "connect.sid",
                "password_hash", "x-api-key", "set-cookie"] {
        report.check(&format!("sensitive-key-{key}"), is_sensitive_key(key),
            "key must be refused".into());
    }
    for key in ["author", "keyboard", "tokenizer", "prompt_len",
                "token_count", "prompt_fingerprint", "state"] {
        report.check(&format!("usable-key-{key}"), !is_sensitive_key(key),
            "key must stay usable".into());
    }
    for (label, value) in [
        ("identifier-email", "canary.user@example.com"),
        ("identifier-uuid", "550e8400-e29b-41d4-a716-446655440000"),
        ("identifier-abs-path", "/home/canaryuser/secret.txt"),
        ("identifier-sentence", "one two three four"),
    ] {
        report.check(label, sanitize_identifier(value) == "redacted",
            format!("got {}", sanitize_identifier(value)));
    }

    // Read-side: hand-edited file, canaries in every field.
    let text = concat!(
        r#"{"seq":1,"ts_ms":1000,"section":"website","site":"canary.user@example.com","kind":"dispatch","operation":"my canarymessage plan today","phase":"start","correlation_id":"550e8400-e29b-41d4-a716-446655440000","code":"chat"}"#, "\n",
        r#"{"seq":2,"ts_ms":1100,"section":"website","site":"canary.user@example.com","kind":"dispatch","operation":"my canarymessage plan today","phase":"error","correlation_id":"550e8400-e29b-41d4-a716-446655440000","duration_ms":100,"outcome":"failed","code":"UPSTREAM_TIMEOUT","model":"sk-canarymodelvalue1","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","retryable":true,"confidence":"high","detail":"token=canarydetailvalue1"},"next_step":{"en":"password is canarynextstep1","fa":"password is canarynextstep1"},"details":{"prompt":"canaryprompttext1","provider":"canary provider name"}}"#, "\n",
    );
    let needles = [
        "canarymessage", "canary.user@", "canarymodelvalue1",
        "canarydetailvalue1", "canarynextstep1", "canaryprompttext1",
        "550e8400", "canary provider",
    ];
    let summary = summarize_events(text, &SummaryFilter::default());
    let audit = audit_events(text, Some(2_000), 60_000);
    let analysis = analyze_monitor(text, &IssueStore::default(), 2_000);
    let metrics = render_metrics_text(
        text, &IssueStore::default(), &MetricsSnapshot::default(), 2_000);
    let forest = crate::trace::build_from_jsonl(text);
    let outputs: Vec<(&str, String)> = vec![
        ("summary-json", serde_json::to_string(&summary).unwrap_or_default()),
        ("summary-text", summary.render_text()),
        ("audit-json", serde_json::to_string(&audit).unwrap_or_default()),
        ("issues-json", serde_json::to_string(&analysis).unwrap_or_default()),
        ("metrics-text", metrics),
        ("trace-json", forest.waterfall_json().to_string()),
        ("trace-text", forest.render_text(80)),
        ("validate-json", crate::validate::summarize_bug_jsonl(text).to_pretty_json()),
        ("validate-text", crate::validate::summarize_bug_jsonl(text).render_text()),
    ];
    for (label, output) in outputs {
        for needle in needles {
            report.check(&format!("{label}-leak-{needle}"),
                !output.contains(needle),
                format!("needle leaked into {label}"));
        }
    }
    report
}

/// Grouping quality pairs: (label, event A, event B, should merge).
pub fn grouping_pairs() -> Vec<(&'static str, serde_json::Value, serde_json::Value, bool)> {
    let ev = |section: &str, kind: &str, operation: &str, site: Option<&str>,
              code: &str, confidence: Option<&str>| {
        let mut event = serde_json::json!({
            "seq": 1, "ts_ms": 1, "section": section, "kind": kind,
            "operation": operation, "phase": "error", "code": code,
            "cause": {"code": code},
        });
        if let Some(site) = site { event["site"] = serde_json::json!(site); }
        if let Some(confidence) = confidence {
            event["cause"]["confidence"] = serde_json::json!(confidence);
        }
        event
    };
    vec![
        ("volatile-operation-id",
            ev("website", "dispatch", "chat-987654", Some("arena"), "SITE_REFUSED_HTTP_418", Some("high")),
            ev("website", "dispatch", "chat-123456", Some("arena"), "SITE_REFUSED_HTTP_418", Some("high")), true),
        ("http-prefix-spellings",
            ev("website", "dispatch", "chat", Some("arena"), "SITE_REFUSED_HTTP_418", Some("high")),
            ev("website", "dispatch", "chat", Some("arena"), "HTTP_418", Some("high")), true),
        ("http-5xx-class",
            ev("gateway", "gateway", "chat", None, "PROVIDER_HTTP_502", Some("medium")),
            ev("gateway", "gateway", "chat", None, "UPSTREAM_HTTP_503", Some("medium")), true),
        ("stream-alias",
            ev("gateway", "stream-stall", "chat-stream", None, "STREAM_STALL_TIMEOUT", Some("high")),
            ev("gateway", "stream-end", "chat-stream", None, "STREAM_STALL_TIMEOUT", Some("high")), true),
        ("low-confidence-derived",
            ev("gateway", "gateway", "chat", None, "WEIRD_A", None),
            ev("gateway", "gateway", "chat", None, "WEIRD_B", None), true),
        ("uuid-operation",
            ev("gateway", "gateway", "req-550e8400-e29b-41d4-a716-446655440000", None, "UPSTREAM_TIMEOUT", Some("high")),
            ev("gateway", "gateway", "req-123e4567-e89b-12d3-a456-426614174000", None, "UPSTREAM_TIMEOUT", Some("high")), true),
        ("different-site",
            ev("website", "dispatch", "chat", Some("arena"), "SITE_REFUSED_HTTP_418", Some("high")),
            ev("website", "dispatch", "chat", Some("gemma"), "SITE_REFUSED_HTTP_418", Some("high")), false),
        ("different-section",
            ev("website", "dispatch", "chat", Some("arena"), "UPSTREAM_TIMEOUT", Some("high")),
            ev("gateway", "dispatch", "chat", Some("arena"), "UPSTREAM_TIMEOUT", Some("high")), false),
        ("route-slash-operations",
            ev("gateway", "gateway", "chat/completions", None, "UPSTREAM_TIMEOUT", Some("high")),
            ev("gateway", "gateway", "chat/embeddings", None, "UPSTREAM_TIMEOUT", Some("high")), false),
        ("different-http-status",
            ev("gateway", "gateway", "chat", None, "PROVIDER_HTTP_429", Some("high")),
            ev("gateway", "gateway", "chat", None, "PROVIDER_HTTP_401", Some("high")), false),
        ("captcha-vs-auth-403",
            ev("website", "verification", "chat", Some("arena"), "CAPTCHA_HTTP_403", Some("high")),
            ev("website", "verification", "chat", Some("arena"), "LOGIN_HTTP_403", Some("medium")), false),
        ("different-kind-particle",
            ev("website", "login", "chat", Some("arena"), "SITE_REFUSED_HTTP_418", Some("high")),
            ev("website", "dispatch", "chat", Some("arena"), "SITE_REFUSED_HTTP_418", Some("high")), false),
        ("different-operation",
            ev("website", "dispatch", "chat", Some("arena"), "UPSTREAM_TIMEOUT", Some("high")),
            ev("website", "dispatch", "upload", Some("arena"), "UPSTREAM_TIMEOUT", Some("high")), false),
        ("site-identity-digit",
            ev("website", "dispatch", "chat", Some("t3-chat"), "SITE_REFUSED_HTTP_418", Some("high")),
            ev("website", "dispatch", "chat", Some("t4-chat"), "SITE_REFUSED_HTTP_418", Some("high")), false),
        // Wave 13: semantic HTTP synonyms are one root cause.
        ("too-many-requests-is-429",
            ev("gateway", "gateway", "chat", None, "TOO_MANY_REQUESTS", Some("high")),
            ev("gateway", "gateway", "chat", None, "PROVIDER_HTTP_429", Some("high")), true),
        ("bad-gateway-is-5xx",
            ev("gateway", "gateway", "chat", None, "BAD_GATEWAY", Some("high")),
            ev("gateway", "gateway", "chat", None, "UPSTREAM_HTTP_503", Some("medium")), true),
        ("service-unavailable-is-5xx",
            ev("gateway", "gateway", "chat", None, "SERVICE_UNAVAILABLE", Some("high")),
            ev("gateway", "gateway", "chat", None, "PROVIDER_HTTP_502", Some("medium")), true),
        ("quota-is-not-429",
            ev("gateway", "gateway", "chat", None, "QUOTA_EXCEEDED", Some("high")),
            ev("gateway", "gateway", "chat", None, "PROVIDER_HTTP_429", Some("high")), false),
    ]
}

pub fn run_grouping_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    for (label, a, b, should_merge) in grouping_pairs() {
        let fa = fingerprint_event(&a).map(|(fp, _)| fp);
        let fb = fingerprint_event(&b).map(|(fp, _)| fp);
        let merged = fa.is_some() && fa == fb;
        report.check(label, merged == should_merge, format!(
            "expected merge={should_merge}, fingerprints {fa:?} vs {fb:?}"));
    }
    report
}

/// Wave-13 adversarial audit suite: faults the wave-11/12 suites did
/// not inject, compared against ground truth (monitor-cycle rule).
/// Covers stream correlation reuse, events after a terminal,
/// self-parenting, seq 0, codeless errors, telegram metrics labels,
/// discovery taxonomy, and identifier usability after the wider
/// secret-shape redaction (model names must survive).
pub fn run_wave13_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    let line = |seq: u64, ts: u64, section: &str, kind: &str, op: &str,
                phase: &str, corr: Option<&str>, extra: &str| {
        let corr = corr.map(|c| format!(r#","correlation_id":"{c}""#))
            .unwrap_or_default();
        format!(r#"{{"seq":{seq},"ts_ms":{ts},"section":"{section}","kind":"{kind}","operation":"{op}","phase":"{phase}"{corr}{extra}}}"#)
    };

    // Two stream generations reusing one correlation id: each opened
    // and terminated exactly once. Ground truth: healthy, no
    // duplicate terminal (the pre-wave13 track counted both
    // terminals against one generation).
    let text = [
        line(1, 1000, "gateway", "stream-open", "chat-stream", "start", Some("s1"), ""),
        line(2, 1100, "gateway", "stream-end", "chat-stream", "finish", Some("s1"), r#","duration_ms":100,"outcome":"ok""#),
        line(3, 1200, "gateway", "stream-open", "chat-stream", "start", Some("s1"), ""),
        line(4, 1300, "gateway", "stream-end", "chat-stream", "finish", Some("s1"), r#","duration_ms":100,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_400), 60_000);
    report.check("stream-correlation-reuse-healthy",
        audit.healthy && audit.summary.duplicate_stream_terminals.is_empty(),
        audit.verdict_en.clone());

    // Progress after the terminal close: the operation already ended,
    // so a later progress event is a pairing violation, not activity.
    let text = [
        line(1, 1000, "gateway", "gateway", "chat", "start", Some("g1"), ""),
        line(2, 1100, "gateway", "gateway", "chat", "finish", Some("g1"), r#","duration_ms":100,"outcome":"ok""#),
        line(3, 1200, "gateway", "gateway", "chat", "progress", Some("g1"), r#","outcome":"observed""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_300), 60_000);
    report.check("progress-after-terminal-detected", !audit.healthy,
        audit.verdict_en.clone());

    // Uncorrelated progress can never be paired or staleness-checked.
    let text = line(1, 1000, "gateway", "stream-chunk", "chat-stream",
                    "progress", None, r#","outcome":"observed""#);
    let audit = audit_events(&text, Some(1_100), 60_000);
    report.check("uncorrelated-progress-detected",
        audit.summary.uncorrelated_lifecycle_events == 1 && !audit.healthy,
        audit.verdict_en.clone());

    // An operation that is its own parent has a broken causality link.
    let text = [
        line(1, 1000, "gateway", "gateway", "chat", "start", Some("g1"),
             r#","parent_correlation_id":"g1""#),
        line(2, 1100, "gateway", "gateway", "chat", "finish", Some("g1"),
             r#","duration_ms":100,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_200), 60_000);
    report.check("self-parent-detected",
        !audit.summary.orphan_parents.is_empty() && !audit.healthy,
        audit.verdict_en.clone());

    // Parent cycle A<->B: every referenced parent exists, yet
    // causality is broken and must not audit healthy.
    let text = [
        line(1, 1000, "gateway", "gateway", "chat", "start", Some("a1"),
             r#","parent_correlation_id":"b1""#),
        line(2, 1100, "gateway", "gateway", "chat", "start", Some("b1"),
             r#","parent_correlation_id":"a1""#),
        line(3, 1200, "gateway", "gateway", "chat", "finish", Some("a1"),
             r#","duration_ms":200,"outcome":"ok""#),
        line(4, 1300, "gateway", "gateway", "chat", "finish", Some("b1"),
             r#","duration_ms":200,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_400), 60_000);
    report.check("parent-cycle-detected",
        audit.summary.parent_cycles.len() == 2 && !audit.healthy,
        audit.verdict_en.clone());

    // Seq 0 is never issued by the writer (0 means "write failed" in
    // the lossy API); a seq-0 line is non-conforming.
    let text = line(0, 1000, "core", "monitor", "probe", "finish", None, "");
    let audit = audit_events(&text, Some(1_100), 60_000);
    report.check("seq-zero-detected",
        audit.summary.malformed_lines == 1 && !audit.healthy,
        audit.verdict_en.clone());

    // Error phase with no code and no cause: root cause is unknown
    // and must not audit as healthy.
    let text = line(1, 1000, "gateway", "gateway", "chat", "error", None,
                    r#","outcome":"failed""#);
    let audit = audit_events(&text, Some(1_100), 60_000);
    report.check("codeless-error-detected",
        !audit.summary.low_confidence_causes.is_empty() && !audit.healthy,
        audit.verdict_en.clone());

    // Telegram is a first-class section in metrics too (wave 12 made
    // it one in taxonomy/faults; the bounded label list lagged).
    let text = line(1, 1000, "telegram", "tool", "moderate", "error", None,
                    r#","outcome":"failed","code":"LOGIN_REQUIRED","cause":{"code":"LOGIN_REQUIRED","category":"auth","confidence":"high"}"#);
    let analysis = analyze_monitor(&text, &IssueStore::default(), 2_000);
    report.check("telegram-metrics-section",
        analysis.metrics.errors_by_section_category.iter()
            .any(|row| row.section == "telegram"),
        format!("{:?}", analysis.metrics.errors_by_section_category));

    // Discovery emitters exist in gateway/media/orchestration (wave-12
    // M3 remainder): a healthy discovery event is not a violation.
    for section in ["gateway", "media", "orchestration"] {
        let text = line(1, 1000, section, "discovery", "list", "finish",
                        None, r#","outcome":"observed""#);
        let audit = audit_events(&text, Some(1_100), 60_000);
        report.check(&format!("discovery-taxonomy-{section}"),
            audit.summary.taxonomy_violations.is_empty(),
            format!("{:?}", audit.summary.taxonomy_violations));
    }

    // Wider secret shapes must not eat ordinary model/site labels.
    for label in ["meta-llama-3.1-70b-instruct-turbo",
                  "claude-sonnet-4-5-20250929", "t3-chat",
                  "deepseek-v3.2-exp"] {
        report.check(&format!("identifier-usable-{label}"),
            sanitize_identifier(label) == label,
            format!("got {}", sanitize_identifier(label)));
    }
    // A telegram bot token smuggled into an identifier field is refused.
    let token = "123456789:AAEcanaryTelegramTokenValue-1234567890ab";
    // Hand-edited sidecar version field must not surface raw.
    {
        let text = line(1, 1000, "gateway", "gateway", "chat", "error", None,
            r#","outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#);
        let first = analyze_monitor(&text, &IssueStore::default(), 2_000);
        let mut store = IssueStore::default();
        if let Some(issue) = first.report.issues.first() {
            store.issues.insert(issue.fingerprint.clone(),
                crate::monitor_issues::IssueRecord {
                    resolved_in_version: Some(
                        "token=canarysidecarversion1".into()),
                    ..Default::default()
                });
        }
        let second = analyze_monitor(&text, &store, 2_000);
        let rendered = serde_json::to_string(&second).unwrap_or_default();
        report.check("sidecar-version-sanitized",
            !rendered.contains("canarysidecarversion1"),
            "hand-edited resolved_in_version leaked".into());
    }
    report.check("identifier-telegram-token-refused",
        sanitize_identifier(token) == "redacted",
        format!("got {}", sanitize_identifier(token)));
    report
}

/// Wave-14 adversarial audit suite: verdict honesty. An empty file
/// proves nothing and must not audit healthy; events timestamped far
/// in the future (clock skew / crafted file) must not hide staleness
/// behind saturating subtraction; ordinary model/host labels must
/// survive the wider dotted-token redaction.
pub fn run_wave14_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    let audit = audit_events("", Some(2_000), 60_000);
    report.check("empty-file-not-healthy", !audit.healthy,
        audit.verdict_en.clone());
    let audit = audit_events("  \n\n", Some(2_000), 60_000);
    report.check("blank-file-not-healthy", !audit.healthy,
        audit.verdict_en.clone());
    // Heartbeat + open operation a day in the future: ground truth is
    // clock skew, not "fresh heartbeat, young operation".
    let text = [
        r#"{"seq":1,"ts_ms":87400000,"section":"core","kind":"heartbeat","operation":"heartbeat","phase":"finish","outcome":"observed","code":"heartbeat"}"#,
        r#"{"seq":2,"ts_ms":87400000,"section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"f1","code":"chat"}"#,
    ].join("\n");
    let audit = audit_events(&text, Some(2_000), 60_000);
    report.check("future-events-detected",
        !audit.healthy && audit.future_events == 2,
        format!("healthy={} future={} {}", audit.healthy, audit.future_events,
                audit.verdict_en));
    // Small clock skew (within the stale threshold) stays healthy.
    let text = r#"{"seq":1,"ts_ms":30000,"section":"core","kind":"monitor","operation":"probe","phase":"finish","outcome":"observed","code":"probe"}"#;
    let audit = audit_events(text, Some(2_000), 60_000);
    report.check("small-skew-healthy",
        audit.healthy && audit.future_events == 0,
        audit.verdict_en.clone());
    // Wider redaction must not eat ordinary labels.
    for label in ["meta-llama-3.1-70b-instruct-turbo", "deepseek-v3.2-exp",
                  "api.telegram.org", "version-1.2.3-beta"] {
        report.check(&format!("identifier-usable-{label}"),
            sanitize_identifier(label) == label,
            format!("got {}", sanitize_identifier(label)));
        report.check(&format!("text-usable-{label}"),
            redact_text(&format!("model {label} ready")).contains(label),
            redact_text(&format!("model {label} ready")));
    }
    report
}

/// Wave-15 adversarial security/monitor audit suite: faults that
/// previously audited healthy or leaked, compared against ground
/// truth. Covers missing section/kind, progress without start,
/// parent conflicts, phase/outcome contradictions, summary/issues
/// error-count agreement, site-mismatched closes, trace malformed
/// lines, signature secret assignments, and Debug-print leaks.
pub fn run_wave15_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    let line = |seq: u64, ts: u64, extra: &str| {
        format!(r#"{{"seq":{seq},"ts_ms":{ts}{extra}}}"#)
    };
    // Phased events with no section/kind must not audit healthy.
    let text = [
        line(1, 1000, r#","operation":"chat","phase":"start","correlation_id":"g1""#),
        line(2, 1100, r#","operation":"chat","phase":"finish","correlation_id":"g1","duration_ms":100,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_200), 60_000);
    report.check("missing-section-kind-detected", !audit.healthy,
        audit.verdict_en.clone());
    // Progress with a correlation but no start: lost start.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"chat","phase":"progress","correlation_id":"g1","outcome":"observed""#);
    let audit = audit_events(&text, Some(1_100), 60_000);
    report.check("progress-without-start-detected",
        audit.summary.progress_without_start == ["g1"] && !audit.healthy,
        audit.verdict_en.clone());
    // Two different parents for one operation.
    let text = [
        line(1, 1000, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"g1","parent_correlation_id":"p1""#),
        line(2, 1100, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","correlation_id":"g1","parent_correlation_id":"p2","duration_ms":100,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_200), 60_000);
    report.check("parent-conflict-detected",
        audit.summary.parent_conflicts == ["g1"] && !audit.healthy,
        audit.verdict_en.clone());
    // Phase/outcome contradictions.
    for (label, extra) in [
        ("error-ok", r#","section":"gateway","kind":"gateway","operation":"chat","phase":"error","outcome":"ok","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#),
        ("finish-failed-no-cause", r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"failed""#),
    ] {
        let audit = audit_events(&line(1, 1000, extra), Some(1_100), 60_000);
        report.check(&format!("outcome-inconsistency-{label}"),
            audit.summary.outcome_inconsistencies == 1 && !audit.healthy,
            audit.verdict_en.clone());
    }
    // finish+failed+cause: summary and issue grouper agree it is an error.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#);
    let summary = summarize_events(&text, &SummaryFilter::default());
    let analysis = analyze_monitor(&text, &IssueStore::default(), 2_000);
    report.check("finish-failed-cause-counted-error",
        summary.errors == 1 && analysis.report.error_events == 1,
        format!("summary={} issues={}", summary.errors,
            analysis.report.error_events));
    // Close naming a different site than its start.
    let text = [
        line(1, 1000, r#","section":"website","site":"arena","kind":"dispatch","operation":"chat","phase":"start","correlation_id":"g1""#),
        line(2, 1100, r#","section":"website","site":"gemma","kind":"dispatch","operation":"chat","phase":"finish","correlation_id":"g1","duration_ms":100,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_200), 60_000);
    report.check("site-mismatched-close-detected",
        audit.summary.mismatched_closes == ["g1"] && !audit.healthy,
        audit.verdict_en.clone());
    // Trace: non-object JSON is malformed; error phase counts even
    // when the outcome field claims ok.
    let forest = crate::trace::build_from_jsonl(
        "[1,2,3]\n{\"seq\":1,\"ts_ms\":1000,\"section\":\"gateway\",\"kind\":\"gateway\",\"operation\":\"chat\",\"phase\":\"error\",\"correlation_id\":\"g1\",\"outcome\":\"ok\",\"code\":\"UPSTREAM_TIMEOUT\"}");
    report.check("trace-malformed-and-error-count",
        forest.summary.malformed_lines == 1
            && forest.summary.error_count == 1,
        format!("{:?}", forest.summary));
    // Secret assignment smuggled into operation must not reach the
    // issue signature.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"token=canarysignature1","phase":"error","outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#);
    let analysis = analyze_monitor(&text, &IssueStore::default(), 2_000);
    let rendered = serde_json::to_string(&analysis).unwrap_or_default();
    report.check("signature-secret-assignment-redacted",
        !rendered.contains("canarysignature1"), rendered);
    // Debug prints are exactly as safe as the stored forms.
    let event = crate::bug_monitor::BugEvent::new(
        Section::Gateway, EventKind::Gateway, "chat", crate::bug_monitor::Phase::Error)
        .cause(Cause::new("UPSTREAM_TIMEOUT")
            .with_detail("password is canarydebugvalue1"));
    report.check("debug-event-redacted",
        !format!("{event:?}").contains("canarydebugvalue1"),
        format!("{event:?}"));
    let mut registry = crate::prompt_versions::PromptRegistry::new();
    let version = registry.register("system", "canaryprompttext1", 1).unwrap();
    report.check("debug-prompt-redacted",
        !format!("{version:?} {registry:?}").contains("canaryprompttext1"),
        format!("{version:?}"));
    // Non-canonical IP spellings are refused by URL validation.
    for url in ["http://0177.0.0.1/admin", "http://127.1/admin",
                "http://2130706433/admin", "http://0x7f000001/admin"] {
        report.check(&format!("noncanonical-ip-{url}"),
            crate::validate::validate_http_url(url).is_err(),
            "accepted".into());
    }
    report
}

/// Wave-16 adversarial suite: cross-view truthfulness. The same file
/// must tell the same story in summary, audit chains, issues, metrics
/// and trace; hand-edited cause codes / log sections must not leak;
/// phased events missing their particle fields (seq/ts) or carrying
/// wrong-typed fields must not audit healthy.
pub fn run_wave16_suite() -> SuiteReport {
    let mut report = SuiteReport::default();
    let line = |seq: u64, ts: u64, extra: &str| {
        format!(r#"{{"seq":{seq},"ts_ms":{ts}{extra}}}"#)
    };
    // Concatenated sensitive-key spellings name secrets too.
    for key in ["tokenvalue", "passwordvalue", "secretdata", "cookieheader",
                "authheader", "apikeyvalue", "masterkey", "signingkey",
                "privatekeyvalue", "credentialvalue", "bearervalue",
                "sessionvalue", "cnonce"] {
        report.check(&format!("sensitive-key-{key}"), is_sensitive_key(key),
            "not sensitive".into());
    }
    for key in ["tokenizer", "keyboard", "author", "token_count",
                "prompt_len", "monkey", "keyvalue", "state"] {
        report.check(&format!("usable-key-{key}"), !is_sensitive_key(key),
            "wrongly sensitive".into());
    }
    // Grouped phone numbers without +/leading 0 are still PII; dates
    // and versions are not.
    for (label, text, canary) in [
        ("phone-3-3-4", "call 202 555 0147 now", "202 555 0147"),
        ("phone-2-3-4", "call 70 123 4567 now", "70 123 4567"),
        ("digest-cnonce",
         "Authorization: Digest username=canaryuser1, cnonce=canarynonce1, response=canaryresp1",
         "canarynonce1"),
    ] {
        let out = redact_text(text);
        report.check(&format!("redact-{label}"), !out.contains(canary), out);
    }
    let out = redact_text("on 2026-12-22 version 1 2 3 ready");
    report.check("redact-date-version-usable",
        out.contains("2026-12-22") && out.contains("1 2 3"), out);
    // Hand-edited cause code carrying a secret assignment must not
    // reach the issue row or the Prometheus cause label.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"chat","phase":"error","outcome":"failed","code":"token=canarycausecode1","cause":{"code":"token=canarycausecode1","category":"auth","confidence":"high"}"#);
    let analysis = analyze_monitor(&text, &IssueStore::default(), 2_000);
    let rendered = serde_json::to_string(&analysis).unwrap_or_default();
    let metrics = render_metrics_text(&text, &IssueStore::default(),
        &MetricsSnapshot::default(), 2_000);
    report.check("cause-code-assignment-redacted",
        !rendered.to_ascii_lowercase().contains("canarycausecode1")
            && !metrics.to_ascii_lowercase().contains("canarycausecode1"),
        format!("{rendered} {metrics}"));
    // Non-http URL in an operation must not reach the issue signature.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"ftp://host.example/canarysigpath1","phase":"error","outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#);
    let rendered = serde_json::to_string(
        &analyze_monitor(&text, &IssueStore::default(), 2_000))
        .unwrap_or_default();
    report.check("signature-nonhttp-url-redacted",
        !rendered.contains("canarysigpath1"), rendered);
    // Log section is an identifier surface, not free text.
    let log = crate::validate::format_log_line_at(
        5, crate::validate::LogLevel::Info, "token=canarylogsection1", "tick");
    report.check("log-section-assignment-redacted",
        !log.contains("canarylogsection1"), log);
    let log = crate::validate::format_log_line_at(
        5, crate::validate::LogLevel::Info, "gateway] [ERROR] fake", "tick");
    report.check("log-section-bracket-injection",
        !log.contains("[ERROR]"), log);
    // only_errors filter agrees with the summary error definition.
    let text = line(1, 1000,
        r#","section":"website","site":"arena","kind":"dispatch","operation":"chat","phase":"finish","outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","confidence":"high"}"#);
    let filtered = summarize_events(&text,
        &SummaryFilter { only_errors: true, ..Default::default() });
    report.check("only-errors-includes-finish-refused-cause",
        filtered.total_events == 1 && filtered.errors == 1,
        format!("total={} errors={}", filtered.total_events, filtered.errors));
    // Audit chain attributes a finish+refused+cause terminal.
    let text = [
        line(1, 1000, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"p1""#),
        line(2, 1100, r#","section":"website","kind":"dispatch","operation":"chat","phase":"start","correlation_id":"c1","parent_correlation_id":"p1""#),
        line(3, 1200, r#","section":"website","kind":"dispatch","operation":"chat","phase":"finish","correlation_id":"c1","parent_correlation_id":"p1","duration_ms":100,"outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","confidence":"high"}"#),
        line(4, 1300, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","correlation_id":"p1","duration_ms":300,"outcome":"ok""#),
    ].join("\n");
    let audit = audit_events(&text, Some(1_400), 60_000);
    let chain = audit.chains.iter().find(|c| c.correlation_id == "c1");
    report.check("chain-finish-refused-cause",
        chain.map(|c| c.cause_code.as_deref() == Some("SITE_REFUSED_HTTP_418")
            && c.root_cause_code.as_deref() == Some("SITE_REFUSED_HTTP_418"))
            .unwrap_or(false),
        format!("{:?}", audit.chains));
    // Trace views agree: error+ok and finish+refused+cause are errors
    // in summary count, flat rows, query and scoped trace summary.
    for (label, extra) in [
        ("error-ok", r#","phase":"error","outcome":"ok","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#),
        ("finish-refused", r#","phase":"finish","outcome":"refused","code":"SITE_REFUSED_HTTP_418","cause":{"code":"SITE_REFUSED_HTTP_418","category":"site-refused","confidence":"high"}"#),
    ] {
        let text = [
            line(1, 1000, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"start","correlation_id":"g1""#),
            line(2, 1100, &format!(r#","section":"gateway","kind":"gateway","operation":"chat","correlation_id":"g1","duration_ms":100{extra}"#)),
        ].join("\n");
        let forest = crate::trace::build_from_jsonl(&text);
        let query = forest.waterfall_query_json(&crate::trace::WaterfallQuery {
            only_errors: true, ..Default::default() });
        let one = forest.trace_json("g1").unwrap_or_default();
        report.check(&format!("trace-error-agreement-{label}"),
            forest.summary.error_count == 1
                && query["query"]["matched_roots"] == 1
                && one["trace_summary"]["error_count"] == 1
                && one["flat"][0]["has_error"] == true,
            format!("summary={} query={} one={}", forest.summary.error_count,
                query["query"], one["trace_summary"]));
    }
    // Phased events missing seq/ts, or with wrong-typed particle
    // fields, are malformed — never healthy by omission.
    for (label, text) in [
        ("missing-seq-ts",
         r#"{"section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"ok","duration_ms":5}"#.to_string()),
        ("wrong-type-duration", line(1, 1000,
            r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"ok","duration_ms":"5""#)),
        ("wrong-type-outcome", line(1, 1000,
            r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":7,"duration_ms":5"#)),
        ("wrong-type-caused-by", line(1, 1000,
            r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"ok","duration_ms":5,"caused_by_seq":"0""#)),
        ("wrong-type-correlation", line(1, 1000,
            r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"ok","duration_ms":5,"correlation_id":7"#)),
    ] {
        let audit = audit_events(&text, Some(1_100), 60_000);
        report.check(&format!("particle-fields-{label}"),
            !audit.healthy && audit.summary.malformed_lines >= 1,
            format!("healthy={} malformed={} {}", audit.healthy,
                audit.summary.malformed_lines, audit.verdict_en));
    }
    // Outcome vocabulary and cause placement contradictions.
    for (label, extra) in [
        ("unknown-outcome",
         r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"banana","duration_ms":5"#),
        ("finish-ok-with-cause",
         r#","section":"gateway","kind":"gateway","operation":"chat","phase":"finish","outcome":"ok","duration_ms":5,"code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#),
        ("progress-failed-no-cause",
         r#","section":"gateway","kind":"gateway","operation":"chat","phase":"progress","correlation_id":"g1","outcome":"failed""#),
    ] {
        let audit = audit_events(&line(1, 1000, extra), Some(1_100), 60_000);
        report.check(&format!("outcome-consistency-{label}"),
            audit.summary.outcome_inconsistencies >= 1 && !audit.healthy,
            audit.verdict_en.clone());
    }
    // Verdict names the actual problem class, not a row of zeroes.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"chat","phase":"progress","correlation_id":"g1","outcome":"observed""#);
    let audit = audit_events(&text, Some(1_100), 60_000);
    report.check("verdict-names-progress-without-start",
        audit.verdict_en.contains("progress-without-start"),
        audit.verdict_en.clone());
    // last_error never copies an out-of-range account slot.
    let text = line(1, 1000,
        r#","section":"gateway","kind":"gateway","operation":"chat","phase":"error","outcome":"failed","account_slot":99,"code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#);
    let summary = summarize_events(&text, &SummaryFilter::default());
    report.check("last-error-account-slot-bounded",
        summary.last_error.as_ref()
            .map(|v| v.get("account_slot").is_none()).unwrap_or(false),
        format!("{:?}", summary.last_error));
    // Representative seq is the most recent event in file order, and
    // legacy retryable is derived when the field is absent.
    let text = [
        line(9, 1000, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"error","outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#),
        line(5, 1100, r#","section":"gateway","kind":"gateway","operation":"chat","phase":"error","outcome":"failed","code":"UPSTREAM_TIMEOUT","cause":{"code":"UPSTREAM_TIMEOUT","category":"timeout","confidence":"high"}"#),
    ].join("\n");
    let analysis = analyze_monitor(&text, &IssueStore::default(), 2_000);
    let issue = analysis.report.issues.first();
    report.check("issue-representative-and-retryable",
        issue.map(|i| i.representative_seq == Some(5)
            && i.retryable_count == 2).unwrap_or(false),
        format!("{:?}", analysis.report.issues));
    // Stream-fault dedupe is per generation: a reused correlation id
    // faulting again after a fresh open is a second fault.
    let text = [
        line(1, 1000, r#","section":"gateway","kind":"stream-open","operation":"chat-stream","phase":"start","correlation_id":"s1""#),
        line(2, 1100, r#","section":"gateway","kind":"stream-end","operation":"chat-stream","phase":"error","correlation_id":"s1","duration_ms":100,"outcome":"timeout","code":"STREAM_STALL","cause":{"code":"STREAM_STALL","category":"timeout","confidence":"high"}"#),
        line(3, 1200, r#","section":"gateway","kind":"stream-open","operation":"chat-stream","phase":"start","correlation_id":"s1""#),
        line(4, 1300, r#","section":"gateway","kind":"stream-end","operation":"chat-stream","phase":"error","correlation_id":"s1","duration_ms":100,"outcome":"timeout","code":"STREAM_STALL","cause":{"code":"STREAM_STALL","category":"timeout","confidence":"high"}"#),
    ].join("\n");
    let analysis = analyze_monitor(&text, &IssueStore::default(), 2_000);
    report.check("stream-fault-generation-dedupe",
        analysis.metrics.stream_faults.values().sum::<u64>() == 2,
        format!("{:?}", analysis.metrics.stream_faults));
    // Alert score floor: NaN is not a passing score.
    let mut rule = crate::alerts::AlertRule {
        id: "r1".into(), enabled: true, sections: vec![], causes: vec![],
        keywords_any: vec![], keywords_all: vec![], exclude_keywords: vec![],
        tags_any: vec![], min_severity: crate::alerts::Severity::Info,
        min_source_count: None, min_score: Some(1.0),
        channels: vec!["c1".into()], cooldown_secs: None,
        quiet_hours: None, lang: None,
    };
    let event = crate::alerts::AlertEvent {
        section: "news".into(), cause: "BREAKING".into(),
        title: "t".into(), score: Some(f64::NAN), ..Default::default()
    };
    report.check("alert-nan-score-fails-floor",
        !crate::alerts::rule_matches(&rule, &event), "NaN passed".into());
    rule.min_score = Some(f64::NAN);
    let event = crate::alerts::AlertEvent { score: Some(5.0), ..event };
    report.check("alert-nan-floor-matches-nothing",
        !crate::alerts::rule_matches(&rule, &event), "NaN floor passed".into());
    report
}



/// Wave-20 monitor cycle: injected agent-timeline faults compared
/// against ground truth. Wave 19 shipped the timeline schema and
/// its first alerts, but no fault suite exercised it; injecting
/// the gate violations found the monitor calling approval bypass,
/// act-after-handoff, retry-after-refusal, vacuous validation,
/// self-validation and a seq starting at 5 all healthy. Those
/// misses are upgraded in `analyze_agent_timeline`; this suite
/// pins every verdict, with healthy controls for the lawful
/// equivalents (dropped-by-design: the harmful part is refused
/// and replaced, never retried).
pub fn run_wave20_suite() -> SuiteReport {
    use crate::monitor_issues::{
        analyze_agent_timeline, AgentOutcome as O, AgentRole as R,
        AgentStepEvent, AgentStepInput, AgentStepKind as K,
    };
    let mut report = SuiteReport::default();
    let step = |seq: u64, kind: K, role: R, outcome: O,
                cause: Option<&'static str>| {
        AgentStepEvent::new(AgentStepInput {
            run_id: "run-wave20",
            seq,
            ts_ms: seq * 100,
            duration_ms: Some(10),
            kind,
            role,
            section: "orchestration",
            tool_id: if kind == K::Act { Some("unified_tool_call") } else { None },
            skill_id: None,
            outcome,
            cause_code: cause,
            next_step_code: cause.map(|_| "HAND_OFF_WITH_EVIDENCE"),
            state_fingerprint: None,
            artifact_kind: if kind == K::Artifact { Some("report-json") } else { None },
        }).expect("wave20 fixture step")
    };
    let kinds = |events: Vec<AgentStepEvent>| {
        analyze_agent_timeline(&events).alerts.iter()
            .map(|a| a.kind.clone()).collect::<Vec<_>>()
    };
    let healthy_prefix = || vec![
        step(1, K::Goal, R::Planner, O::Observed, None),
        step(2, K::Plan, R::Planner, O::Ok, None),
    ];
    // Healthy controls first: lawful equivalents must stay healthy.
    let mut ev = healthy_prefix();
    ev.extend([
        step(3, K::Observe, R::Browser, O::Observed, None),
        step(4, K::Act, R::Actor, O::Ok, None),
        step(5, K::Validate, R::Validator, O::Ok, None),
        step(6, K::Artifact, R::Tool, O::Ok, None),
    ]);
    report.check("healthy-video-code-research-shape",
        kinds(ev).is_empty(), "lawful run alerted".into());
    // Research shape: observe -> validate -> artifact is real work.
    let mut ev = healthy_prefix();
    ev.extend([
        step(3, K::Observe, R::Tool, O::Observed, None),
        step(4, K::Validate, R::Validator, O::Ok, None),
        step(5, K::Artifact, R::Tool, O::Ok, None),
    ]);
    report.check("healthy-research-observe-validate",
        kinds(ev).is_empty(), "research run alerted".into());
    // Ask-first -> handoff -> new plan -> act: approval honoured.
    let mut ev = healthy_prefix();
    ev.extend([
        step(3, K::Act, R::Actor, O::AskFirst, Some("APPROVAL_REQUIRED")),
        step(4, K::Handoff, R::Human, O::AskFirst, Some("APPROVAL_REQUIRED")),
        step(5, K::Plan, R::Planner, O::Ok, None),
        step(6, K::Act, R::Actor, O::Ok, None),
        step(7, K::Validate, R::Validator, O::Ok, None),
        step(8, K::Artifact, R::Tool, O::Ok, None),
    ]);
    report.check("healthy-approval-then-resume",
        kinds(ev).is_empty(), "approved run alerted".into());
    // Failure -> one retry -> validate: bounded recovery is lawful.
    let mut ev = healthy_prefix();
    ev.extend([
        step(3, K::Act, R::Actor, O::Failed, Some("UPSTREAM_TIMEOUT")),
        step(4, K::Retry, R::Actor, O::Ok, None),
        step(5, K::Validate, R::Validator, O::Ok, None),
        step(6, K::Artifact, R::Tool, O::Ok, None),
    ]);
    report.check("healthy-retry-after-failure",
        kinds(ev).is_empty(), "recovery run alerted".into());

    // Injected faults: each must be named by its exact alert.
    let cases: Vec<(&str, Vec<AgentStepEvent>, &str)> = vec![
        ("seq-starts-above-one", vec![
            step(5, K::Goal, R::Planner, O::Observed, None),
            step(6, K::Plan, R::Planner, O::Ok, None),
            step(7, K::Act, R::Actor, O::Ok, None),
            step(8, K::Validate, R::Validator, O::Ok, None),
        ], "seq_gap"),
        ("approval-bypass", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::AskFirst, Some("APPROVAL_REQUIRED")),
                step(4, K::Act, R::Actor, O::Ok, None),
                step(5, K::Validate, R::Validator, O::Ok, None),
            ]); ev
        }, "approval_bypass"),
        ("approval-bypass-via-retry", {
            // Retry is acting: ask_first -> retry must alert exactly
            // like ask_first -> act (previously healthy).
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Failed, Some("UPSTREAM_TIMEOUT")),
                step(4, K::Act, R::Actor, O::AskFirst, Some("APPROVAL_REQUIRED")),
                step(5, K::Retry, R::Actor, O::Ok, None),
                step(6, K::Validate, R::Validator, O::Ok, None),
                step(7, K::Artifact, R::Tool, O::Ok, None),
            ]); ev
        }, "approval_bypass"),
        ("retry-ok-without-validate", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Failed, Some("UPSTREAM_TIMEOUT")),
                step(4, K::Retry, R::Actor, O::Ok, None),
                step(5, K::Artifact, R::Tool, O::Ok, None),
            ]); ev
        }, "missing_validate"),
        ("act-after-handoff", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Handoff, R::Human, O::AskFirst, Some("APPROVAL_REQUIRED")),
                step(4, K::Act, R::Actor, O::Ok, None),
                step(5, K::Validate, R::Validator, O::Ok, None),
            ]); ev
        }, "act_after_handoff"),
        ("retry-after-refusal", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Refused, Some("SAFETY_REFUSAL")),
                step(4, K::Retry, R::Actor, O::Failed, Some("SAFETY_REFUSAL")),
                step(5, K::Handoff, R::Human, O::AskFirst, Some("SAFETY_REFUSAL")),
            ]); ev
        }, "retry_after_refusal"),
        ("retry-without-failure", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Ok, None),
                step(4, K::Retry, R::Actor, O::Ok, None),
                step(5, K::Validate, R::Validator, O::Ok, None),
            ]); ev
        }, "retry_without_failure"),
        ("vacuous-validate", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Validate, R::Validator, O::Ok, None),
                step(4, K::Artifact, R::Tool, O::Ok, None),
            ]); ev
        }, "vacuous_validate"),
        ("self-validation-role-mismatch", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Ok, None),
                step(4, K::Validate, R::Actor, O::Ok, None),
                step(5, K::Artifact, R::Tool, O::Ok, None),
            ]); ev
        }, "role_mismatch"),
        ("goal-not-first", vec![
            step(1, K::Plan, R::Planner, O::Ok, None),
            step(2, K::Act, R::Actor, O::Ok, None),
            step(3, K::Goal, R::Planner, O::Observed, None),
            step(4, K::Validate, R::Validator, O::Ok, None),
        ], "goal_not_first"),
        ("failed-step-without-cause", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Failed, None),
                step(4, K::Handoff, R::Human, O::AskFirst, Some("HANDOFF_REQUIRED")),
            ]); ev
        }, "missing_cause_code"),
        ("observe-failure-unhandled", {
            let mut ev = healthy_prefix();
            ev.push(step(3, K::Observe, R::Browser, O::Failed,
                         Some("BROWSER_TAB_CRASHED")));
            ev
        }, "unhandled_failure"),
        ("artifact-failure-unhandled", {
            let mut ev = healthy_prefix();
            ev.extend([
                step(3, K::Act, R::Actor, O::Ok, None),
                step(4, K::Validate, R::Validator, O::Ok, None),
                step(5, K::Artifact, R::Tool, O::Failed,
                     Some("ARTIFACT_QC_FAILED")),
            ]); ev
        }, "unhandled_failure"),
    ];
    for (name, events, expected) in cases {
        let found = kinds(events);
        report.check(name, found.iter().any(|k| k == expected),
            format!("expected alert {expected}, found {found:?}"));
    }
    // Agent/workflow cause codes classify exactly, never low.
    for (code, category, retryable) in [
        ("AGENT_NO_PROGRESS", "internal", false),
        ("RETRY_LOOP_DETECTED", "internal", false),
        ("MISSING_VALIDATE", "internal", false),
        ("VALIDATION_FAILED", "internal", false),
        ("ARTIFACT_QC_FAILED", "internal", false),
        ("HANDOFF_REQUIRED", "internal", false),
        ("APPROVAL_REQUIRED", "auth", false),
        ("SAFETY_REFUSAL", "site-refused", false),
        ("CHECKPOINT_CORRUPT", "io", false),
        ("WORKSPACE_LOCKED", "busy", true),
        ("DOWNLOAD_INCOMPLETE", "network", true),
    ] {
        let found = classify_cause_code(code);
        report.check(&format!("classify-{code}"),
            found.category.as_str() == category
                && found.retryable == retryable
                && found.confidence.as_str() != "low",
            format!("expected {category}/retryable={retryable}, found {}/{}/retryable={}",
                found.category.as_str(), found.confidence.as_str(),
                found.retryable));
    }
    // Webhook credential URLs never survive redaction.
    for (label, text, needle) in [
        ("discord-webhook",
         "see https://discord.com/api/webhooks/123456789/canarywebhooktokenvalue end",
         "canarywebhooktokenvalue"),
        ("slack-webhook",
         "see https://hooks.slack.com/services/T00000000/B00000000/canaryslackwebhookvalue end",
         "canaryslackwebhookvalue"),
        ("generic-webhook",
         "see https://x.example/webhook/canarygenericwebhookvalue end",
         "canarygenericwebhookvalue"),
    ] {
        let out = redact_text(text);
        report.check(label, !out.contains(needle), out);
    }
    // Ordinary webhook-adjacent diagnostics survive: a docs path
    // mentioning webhooks with no trailing credential segment.
    let out = redact_text("see https://x.example/docs/webhooks end");
    report.check("webhook-docs-path-usable",
        out.contains("/docs/webhooks"), out);
    report
}

/// Whole wave-11 monitor-cycle report (simulated).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MonitorCycleReport {
    pub capabilities_before: usize,
    pub capabilities_after: usize,
    pub fault_injection: SuiteReport,
    pub missing_events: SuiteReport,
    pub classification: SuiteReport,
    pub leaks: SuiteReport,
    pub grouping: SuiteReport,
    pub wave13: SuiteReport,
    pub wave14: SuiteReport,
    pub wave15: SuiteReport,
    pub wave16: SuiteReport,
    pub wave20: SuiteReport,
}

impl MonitorCycleReport {
    pub fn all_passed(&self) -> bool {
        // Every suite counts: wave13 was once omitted here, so the
        // cycle could report all-passed while it failed (wave 14).
        self.fault_injection.all_passed() && self.missing_events.all_passed()
            && self.classification.all_passed() && self.leaks.all_passed()
            && self.grouping.all_passed() && self.wave13.all_passed()
            && self.wave14.all_passed() && self.wave15.all_passed()
            && self.wave16.all_passed() && self.wave20.all_passed()
    }
}

/// Run every suite. `scratch_path` is the fault-injection monitor file
/// (created by the monitor; caller owns cleanup).
pub fn run_monitor_cycle(scratch_path: &Path) -> MonitorCycleReport {
    MonitorCycleReport {
        capabilities_before: CAPABILITIES_BEFORE_WAVE11,
        capabilities_after: MONITOR_CAPABILITIES.len(),
        fault_injection: run_fault_injection(scratch_path),
        missing_events: run_missing_event_suite(),
        classification: run_classification_suite(),
        leaks: run_leak_suite(),
        grouping: run_grouping_suite(),
        wave13: run_wave13_suite(),
        wave14: run_wave14_suite(),
        wave15: run_wave15_suite(),
        wave16: run_wave16_suite(),
        wave20: run_wave20_suite(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "unified-monitor-faults-{}-{}-{}", std::process::id(), tag, crate::now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("bugs.jsonl")
    }

    #[test]
    fn capability_registry_counts() {
        assert_eq!(CAPABILITIES_BEFORE_WAVE11, 28);
        assert_eq!(MONITOR_CAPABILITIES.len(), 69);
        let mut unique = MONITOR_CAPABILITIES.to_vec();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), MONITOR_CAPABILITIES.len());
    }

    #[test]
    fn fault_catalog_covers_every_section() {
        let catalog = fault_catalog();
        for section in Section::ALL {
            assert!(catalog.iter().any(|f| f.section == section),
                "no injected fault for {}", section.as_str());
        }
    }

    #[test]
    fn monitor_cycle_all_suites_pass() {
        let path = scratch("cycle");
        let report = run_monitor_cycle(&path);
        assert!(report.all_passed(), "{report:#?}");
        assert_eq!(report.capabilities_before, 28);
        assert_eq!(report.capabilities_after, 69);
        // The injected file itself carries no canary/secret text and
        // every error carries an English next step.
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("canary"));
        for line in text.lines() {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            if event["phase"] == "error" {
                assert!(!event["next_step"]["en"].as_str().unwrap().is_empty());
            }
        }
    }

    #[test]
    fn missing_event_suite_detects_every_mutation() {
        let report = run_missing_event_suite();
        assert!(report.all_passed(), "{report:#?}");
        assert!(report.scenarios >= 25, "{}", report.scenarios);
    }

    #[test]
    fn leak_and_grouping_suites_pass() {
        let leaks = run_leak_suite();
        assert!(leaks.all_passed(), "{leaks:#?}");
        let grouping = run_grouping_suite();
        assert!(grouping.all_passed(), "{grouping:#?}");
        let classification = run_classification_suite();
        assert!(classification.all_passed(), "{classification:#?}");
    }
}
