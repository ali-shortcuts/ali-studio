//! Ingestion pipeline: fetch -> parse -> classify/dedup/cluster -> store,
//! for one feed, one OPML pack, or raw XML (fixtures/tests). Per-feed
//! failures are recorded and never abort the whole run (Go worker
//! behaviour); conditional-GET validators are carried by the caller.

use crate::fetch::{
    error_retry_after, error_status, fetch_url_monitored, fetch_with_retry_monitored,
    CircuitBreaker, DomainRateLimiter, FetchOptions, RetryPolicy,
};
use unified_core::bug_monitor::{BugMonitor, Outcome};
use std::collections::HashMap;
use std::time::Duration;
use crate::opml::FeedPack;
use crate::store::{FeedMeta, IngestReport, NewsDb};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FeedRunResult {
    pub feed_url: String,
    pub source_name: String,
    pub ok: bool,
    pub not_modified: bool,
    pub status: u16,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub report: IngestReport,
    pub error: Option<String>,
    /// Fetch attempts made (1 = no retry needed / not retryable).
    #[serde(default = "one_attempt")]
    pub attempts: usize,
    /// When this feed is next due, when tracked state is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_poll_ms: Option<u128>,
    /// Non-fatal ingestion warning: `empty_feed` (200, zero items)
    /// or `malformed_feed` (200, body is not a feed document).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

fn one_attempt() -> usize { 1 }

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PipelineReport {
    pub feeds_total: usize,
    pub feeds_ok: usize,
    pub feeds_failed: usize,
    pub feeds_not_modified: usize,
    /// Feeds skipped because tracked state says not due yet.
    #[serde(default)]
    pub feeds_skipped_not_due: usize,
    pub totals: IngestReport,
    pub results: Vec<FeedRunResult>,
}

/// Ingest already-fetched XML (fixture feeds, tests, offline packs).
pub fn ingest_xml(db: &mut NewsDb, xml: &str, meta: &FeedMeta) -> IngestReport {
    ingest_xml_detailed(db, xml, meta).report
}

/// Detailed ingest outcome: the report plus this feed's own item
/// count and newest publish time (feed health must judge a feed by
/// its own items, never by another feed's fresh article in the db).
#[derive(Debug, Clone, Default)]
pub struct DetailedIngest {
    pub report: IngestReport,
    pub item_count: usize,
    pub newest_published_ms: Option<i64>,
    pub format: String,
    pub skipped_blocks: usize,
    /// Malformed-document error ([`crate::FeedParseReport::error`]):
    /// the body was not a usable feed, as opposed to a valid empty
    /// one. Ingest entry points report this as a feed failure.
    pub error: Option<String>,
}

impl DetailedIngest {
    /// Why this ingest must be reported as failed, if it must:
    /// a malformed document, or articles that could not be
    /// persisted. `None` = genuinely ok (including empty feed).
    pub fn failure(&self) -> Option<String> {
        if let Some(error) = &self.error {
            return Some(error.clone());
        }
        self.report
            .persist_error
            .as_ref()
            .map(|e| format!("persist_failed: {e}"))
    }
}

pub fn ingest_xml_detailed(db: &mut NewsDb, xml: &str, meta: &FeedMeta) -> DetailedIngest {
    let source = if meta.source_name.is_empty() {
        meta.feed_url.as_str()
    } else {
        meta.source_name.as_str()
    };
    // Relative item links resolve against the feed URL, while the
    // display source name stays the publisher's.
    let parsed = crate::parse_feed_report_with_base(xml, source, &meta.feed_url);
    let item_count = parsed.items.len();
    let newest = parsed.items.iter().filter_map(|i| i.published_ms).max();
    let format = parsed.format.clone();
    let skipped = parsed.skipped_blocks;
    let error = parsed.error.clone();
    let report = db.ingest_items(parsed.items, meta);
    DetailedIngest {
        report,
        item_count,
        newest_published_ms: newest,
        format,
        skipped_blocks: skipped,
        error,
    }
}

/// Ingest XML into the file-backed store at `path` (the reader's
/// `news.jsonl`): opens/creates the store, ingests, and fails
/// loudly on a malformed document or a persistence failure. This
/// is the one-call path a CLI/HTTP ingest command wires to, so
/// "fetch/parse" can never again succeed without populating the
/// store every reader surface reads (wave 21 probe B1).
pub fn ingest_xml_to_store_path(
    path: &std::path::Path,
    xml: &str,
    meta: &FeedMeta,
) -> Result<DetailedIngest, String> {
    let mut db = NewsDb::open(path)?;
    let detailed = ingest_xml_detailed(&mut db, xml, meta);
    match detailed.failure() {
        Some(failure) => Err(failure),
        None => Ok(detailed),
    }
}

/// Fetch one feed URL and ingest it into the file-backed store at
/// `path`. `Err` carries the exact cause (SSRF block, HTTP error,
/// malformed feed, persistence failure) for a non-zero CLI exit.
pub fn ingest_url_to_store_path(
    path: &std::path::Path,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
) -> Result<FeedRunResult, String> {
    let mut db = NewsDb::open(path)?;
    let result = ingest_url(&mut db, url, meta, opts);
    if result.ok {
        Ok(result)
    } else {
        Err(result
            .error
            .clone()
            .unwrap_or_else(|| "ingest failed".to_string()))
    }
}

/// Warning for a 200 response that yielded no items: an empty feed
/// and a malformed/non-feed body are different operator problems.
pub fn feed_body_warning(body: &str, item_count: usize) -> Option<String> {
    if item_count > 0 {
        return None;
    }
    if crate::detect_feed_format(body) == "unknown" {
        Some("malformed_feed".to_string())
    } else {
        Some("empty_feed".to_string())
    }
}

// ---------------------------------------------------------------------------
// Full-text enrichment (opt-in; research §2.4 top-1 + §2.3 SimHash)
// ---------------------------------------------------------------------------

/// Result of a bounded batch enrichment run.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EnrichReport {
    pub attempted: usize,
    pub enriched: usize,
    /// Enriched articles that moved into an existing story cluster
    /// once their body fingerprint existed.
    pub reclustered: usize,
    pub failed: usize,
    /// `(article_id, error)` per failure; failures never abort.
    pub errors: Vec<(String, String)>,
}

/// Extract full text from already-fetched HTML and attach it to a
/// stored article (offline/fixture path; recomputes SimHash and may
/// recluster a singleton into its story). `Err` names the cause:
/// unknown id, or extraction below `min_words`.
pub fn enrich_from_html(
    db: &mut NewsDb,
    article_id: &str,
    html: &str,
    extract_opts: &crate::extract::ExtractOptions,
) -> Result<crate::store::AttachOutcome, String> {
    if db.get(article_id).is_none() {
        return Err(format!("unknown article {article_id}"));
    }
    let extracted = crate::extract::extract_from_html(html, extract_opts).ok_or_else(|| {
        format!(
            "no article text extracted for {article_id} (below {} words)",
            extract_opts.min_words
        )
    })?;
    db.attach_full_text(article_id, &extracted, unified_core::now_ms())
        .ok_or_else(|| format!("unknown article {article_id}"))
}

/// Fetch one stored article's page (SSRF-guarded) and attach its
/// extracted full text. Opt-in per article: ingest never fetches
/// article pages automatically (publisher load / robots policy is
/// the caller's decision).
pub fn enrich_article_full_text(
    db: &mut NewsDb,
    article_id: &str,
    fetch_opts: &FetchOptions,
    extract_opts: &crate::extract::ExtractOptions,
) -> Result<crate::store::AttachOutcome, String> {
    let url = db
        .get(article_id)
        .map(|a| a.original_url.clone())
        .ok_or_else(|| format!("unknown article {article_id}"))?;
    let extracted = crate::extract::fetch_and_extract(&url, fetch_opts, extract_opts)?;
    db.attach_full_text(article_id, &extracted, unified_core::now_ms())
        .ok_or_else(|| format!("unknown article {article_id}"))
}

/// Bounded sequential batch: enrich up to `limit` newest articles
/// that have no full text yet (limit clamped to 50 per run so a
/// caller cannot accidentally hammer publishers). Per-article
/// failures are recorded, never abort the batch.
pub fn enrich_missing_full_text(
    db: &mut NewsDb,
    limit: usize,
    fetch_opts: &FetchOptions,
    extract_opts: &crate::extract::ExtractOptions,
) -> EnrichReport {
    let limit = limit.clamp(1, 50);
    let mut ids: Vec<String> = db
        .articles
        .iter()
        .filter(|a| a.full_text.is_none() && !a.hidden)
        .map(|a| a.id.clone())
        .collect();
    ids.reverse(); // newest ingested first
    ids.truncate(limit);
    let mut report = EnrichReport::default();
    for id in ids {
        report.attempted += 1;
        match enrich_article_full_text(db, &id, fetch_opts, extract_opts) {
            Ok(outcome) => {
                report.enriched += 1;
                if outcome.reclustered_to.is_some() {
                    report.reclustered += 1;
                }
            }
            Err(e) => {
                report.failed += 1;
                report.errors.push((id, e));
            }
        }
    }
    report
}

/// Fetch and ingest one feed URL. Records an `ingest_feed` operation
/// (start/finish/error) in the unified bug monitor, with the fetch
/// failure particle (`ssrf_guard`/`feed_fetch`) linked under it.
pub fn ingest_url(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
) -> FeedRunResult {
    ingest_url_monitored(db, url, meta, opts, crate::monitor::default_monitor().as_ref(), None)
}

/// [`ingest_url`] recording into an explicit monitor.
pub fn ingest_url_with_monitor(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
    monitor: &BugMonitor,
) -> FeedRunResult {
    ingest_url_monitored(db, url, meta, opts, Some(monitor), None)
}

/// Autodiscovery fallback (wave 16): the configured URL served
/// HTML instead of a feed (homepage pasted as feed URL, publisher
/// moved the feed). Fetch the page once, take its advertised
/// `<link rel="alternate">` feeds (SSRF-checked like any feed URL,
/// at most 3 candidates), and ingest the first that answers with
/// items. `None` = no candidate worked; the original HTML error
/// stands. The result's `warning` names the discovered feed so the
/// operator can fix the configured URL.
fn try_autodiscovery(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> Option<FeedRunResult> {
    let mut html_opts = opts.clone();
    html_opts.allow_html = true;
    html_opts.etag = None;
    html_opts.last_modified = None;
    let page = fetch_url_monitored(url, &html_opts, monitor, parent_correlation_id, None)
        .ok()?;
    let candidates = crate::discover_feed_links(&page.body, &page.final_url);
    for (index, candidate) in candidates.iter().take(3).enumerate() {
        if crate::fetch::check_url(&candidate.url, opts.allow_private).is_err() {
            continue;
        }
        let mut feed_opts = opts.clone();
        feed_opts.etag = None;
        feed_opts.last_modified = None;
        let Ok(resp) = fetch_url_monitored(
            &candidate.url, &feed_opts, monitor, parent_correlation_id, None,
        ) else {
            continue;
        };
        if resp.not_modified {
            continue;
        }
        let mut feed_meta = meta.clone();
        feed_meta.feed_url = candidate.url.clone();
        if feed_meta.source_name.is_empty() {
            if let Some(title) = &candidate.title {
                feed_meta.source_name = title.clone();
            }
        }
        let detailed = ingest_xml_detailed(db, &resp.body, &feed_meta);
        if detailed.item_count == 0 {
            continue;
        }
        return Some(FeedRunResult {
            feed_url: url.to_string(),
            source_name: feed_meta.source_name.clone(),
            ok: true,
            not_modified: false,
            status: resp.status,
            etag: resp.etag,
            last_modified: resp.last_modified,
            report: detailed.report,
            error: None,
            // Original fetch + page fetch + candidate fetches.
            attempts: 2 + index + 1,
            next_poll_ms: None,
            warning: Some(format!("feed_autodiscovered:{}", candidate.url)),
        });
    }
    None
}

fn ingest_url_monitored(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> FeedRunResult {
    let mut meta = meta.clone();
    if meta.feed_url.is_empty() {
        meta.feed_url = url.to_string();
    }
    let host = crate::monitor::feed_host(url);
    let op = crate::monitor::begin_operation(
        monitor,
        parent_correlation_id,
        "ingest_feed",
        host.as_deref(),
    );
    let parent = op.as_ref().map(|g| g.correlation_id().to_string());
    match fetch_url_monitored(url, opts, monitor, parent.as_deref(), None) {
        Ok(resp) => {
            let (report, warning, failure) = if resp.not_modified {
                (IngestReport::default(), None, None)
            } else {
                let detailed = ingest_xml_detailed(db, &resp.body, &meta);
                let warning = feed_body_warning(&resp.body, detailed.item_count);
                let failure = detailed.failure();
                (detailed.report, warning, failure)
            };
            if let Some(op) = op {
                op.finish_with(Outcome::Ok, |ev| {
                    ev.detail_int("http_status", resp.status as i64)
                        .detail_bool("not_modified", resp.not_modified)
                        .detail_int("seen", report.seen as i64)
                        .detail_int("inserted", report.inserted as i64)
                        .detail_int("rejected", report.rejected as i64)
                        .detail_fingerprint("feed_url", url)
                });
            }
            // A malformed document or an unpersisted ingest is a
            // failed feed run (non-zero CLI exit / feeds_failed),
            // never an ok run with a warning nobody acts on.
            FeedRunResult {
                feed_url: url.to_string(),
                source_name: meta.source_name.clone(),
                ok: failure.is_none(),
                not_modified: resp.not_modified,
                status: resp.status,
                // Do not hand back validators for a malformed body:
                // storing them would 304 the next poll and hide it.
                etag: if failure.is_none() { resp.etag } else { None },
                last_modified: if failure.is_none() { resp.last_modified } else { None },
                report,
                error: failure,
                attempts: 1,
                next_poll_ms: None,
                warning,
            }
        }
        Err(e) => {
            // HTML instead of a feed: one autodiscovery attempt
            // before declaring the source dead (wave 16).
            if e.contains("unexpected content type") && !opts.allow_html {
                if let Some(result) =
                    try_autodiscovery(db, url, &meta, opts, monitor, parent.as_deref())
                {
                    if let Some(op) = op {
                        op.finish_with(Outcome::Ok, |ev| {
                            ev.detail_int("http_status", result.status as i64)
                                .detail_bool("autodiscovered", true)
                                .detail_int("inserted", result.report.inserted as i64)
                                .detail_fingerprint("feed_url", url)
                        });
                    }
                    return result;
                }
            }
            if let Some(op) = op {
                let f = crate::monitor::classify_fetch_error(&e);
                op.error_with(crate::monitor::cause_of(&f), |ev| {
                    ev.next_step(f.next_step.clone())
                        .detail_int("attempts", 1)
                        .detail_fingerprint("feed_url", url)
                });
            }
            FeedRunResult {
                feed_url: url.to_string(),
                source_name: meta.source_name.clone(),
                ok: false,
                not_modified: false,
                status: 0,
                etag: None,
                last_modified: None,
                report: IngestReport::default(),
                error: Some(e),
                attempts: 1,
                next_poll_ms: None,
                warning: None,
            }
        }
    }
}

/// Ingest every feed in an OPML pack (sequential; `limit` 0 = all).
/// Feed folder `categoryKey`, language, scope and title flow into the
/// classifier/store exactly as the Go worker's feed rows do.
pub fn ingest_pack(
    db: &mut NewsDb,
    pack: &FeedPack,
    opts: &FetchOptions,
    limit: usize,
) -> PipelineReport {
    ingest_pack_monitored(db, pack, opts, limit, crate::monitor::default_monitor().as_ref())
}

/// [`ingest_pack`] recording into an explicit monitor: one
/// `ingest_pack` operation with each `ingest_feed` linked under it.
pub fn ingest_pack_with_monitor(
    db: &mut NewsDb,
    pack: &FeedPack,
    opts: &FetchOptions,
    limit: usize,
    monitor: &BugMonitor,
) -> PipelineReport {
    ingest_pack_monitored(db, pack, opts, limit, Some(monitor))
}

fn add_totals(totals: &mut IngestReport, report: &IngestReport) {
    totals.seen += report.seen;
    totals.inserted += report.inserted;
    totals.duplicates_url += report.duplicates_url;
    totals.duplicates_title += report.duplicates_title;
    totals.rejected += report.rejected;
    totals.clustered += report.clustered;
    totals.clustered_body += report.clustered_body;
    totals.clustered_cross_language += report.clustered_cross_language;
    totals.duplicates_guid += report.duplicates_guid;
    totals.breaking_flagged += report.breaking_flagged;
    if totals.persist_error.is_none() {
        totals.persist_error = report.persist_error.clone();
    }
}

fn ingest_pack_monitored(
    db: &mut NewsDb,
    pack: &FeedPack,
    opts: &FetchOptions,
    limit: usize,
    monitor: Option<&BugMonitor>,
) -> PipelineReport {
    let op = crate::monitor::begin_operation(monitor, None, "ingest_pack", None);
    let parent = op.as_ref().map(|g| g.correlation_id().to_string());
    let mut report = PipelineReport::default();
    for feed in pack.feeds.iter().take(if limit == 0 { usize::MAX } else { limit }) {
        let meta = FeedMeta {
            source_name: feed.title.clone(),
            category_key: feed.category_key.clone(),
            language: feed.language.clone(),
            scope: feed.scope.clone(),
            feed_url: feed.xml_url.clone(),
            ..Default::default()
        };
        let result = ingest_url_monitored(db, &feed.xml_url, &meta, opts, monitor, parent.as_deref());
        report.feeds_total += 1;
        if result.ok {
            report.feeds_ok += 1;
            if result.not_modified {
                report.feeds_not_modified += 1;
            }
        } else {
            report.feeds_failed += 1;
        }
        add_totals(&mut report.totals, &result.report);
        report.results.push(result);
    }
    if let Some(op) = op {
        let outcome = if report.feeds_failed > 0 { Outcome::Observed } else { Outcome::Ok };
        op.finish_with(outcome, |ev| {
            ev.detail_int("feeds_total", report.feeds_total as i64)
                .detail_int("feeds_ok", report.feeds_ok as i64)
                .detail_int("feeds_failed", report.feeds_failed as i64)
                .detail_int("inserted", report.totals.inserted as i64)
        });
    }
    report
}


// ---------------------------------------------------------------------------
// Breaking decision (Go ingest §38, §164): deterministic, auditable.
// A story never becomes breaking merely because it is new or says so.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct BreakingSignals {
    pub official_realtime: bool,
    pub priority: u8,
    pub scope: String,
    /// security | disasters when the classifier's strongest RULE hit is
    /// one of them; empty otherwise (folder labels are not evidence).
    pub safety_category: String,
    pub recent_publish: bool,
    pub distinct_sources: usize,
    pub urgency_marker: bool,
}

pub fn breaking_score(s: &BreakingSignals) -> (f64, Vec<String>) {
    let mut score = 0.0;
    let mut reasons = Vec::new();
    if s.official_realtime {
        score += 0.45;
        reasons.push("official-realtime source".to_string());
    }
    if s.priority >= 5 {
        score += 0.15;
        reasons.push("priority 5 source".to_string());
    } else if s.priority == 4 {
        score += 0.08;
    }
    if !s.safety_category.is_empty() {
        score += 0.2;
        reasons.push(format!("safety-critical category {}", s.safety_category));
    }
    if s.recent_publish {
        score += 0.1;
    }
    if s.distinct_sources >= 3 {
        score += 0.25;
        reasons.push(format!("{} independent sources in window", s.distinct_sources));
    }
    (score, reasons)
}

/// flag = score >= 0.6 AND a qualifying signal AND run cap not
/// exhausted AND not an uncorroborated bulk stream (Go decideBreaking).
pub fn decide_breaking(
    s: &BreakingSignals,
    run_items: usize,
    already_flagged: usize,
    max_per_run: usize,
) -> (bool, f64, Vec<String>) {
    let (score, mut reasons) = breaking_score(s);
    let qualifying = if s.scope.starts_with("afghanistan") {
        "local relevance"
    } else if !s.safety_category.is_empty() {
        "safety-critical category"
    } else if s.distinct_sources >= 3 {
        "corroborated by independent sources"
    } else if s.urgency_marker {
        "explicit urgency marker"
    } else if s.distinct_sources == 2 {
        "two independent sources"
    } else {
        ""
    };
    if !qualifying.is_empty() {
        reasons.push(qualifying.to_string());
    }
    let max_per_run = if max_per_run == 0 { 2 } else { max_per_run };
    if score < 0.6 {
        return (false, score, reasons);
    }
    if qualifying.is_empty() {
        reasons.push("no qualifying signal (source ranking alone is not enough)".into());
        return (false, score, reasons);
    }
    if already_flagged >= max_per_run {
        reasons.push(format!("per-run breaking cap reached ({max_per_run})"));
        return (false, score, reasons);
    }
    if run_items >= 10 && s.distinct_sources < 3 && !s.urgency_marker && s.safety_category.is_empty() {
        reasons.push(format!(
            "bulk stream ({run_items} items this run) without corroboration or severity"
        ));
        return (false, score, reasons);
    }
    (true, score, reasons)
}

/// Explicit urgency/severity language (Go urgencyRe): en/fa/ps words,
/// magnitude M5+, and casualty counts. A magnitude-1.0 tremor or a
/// routine "breaking" prefix in a headline farm must not qualify on
/// numbers alone below the severity floor.
pub fn has_urgency_marker(text: &str) -> bool {
    let lower = crate::normalize::fold_script(text).to_lowercase();
    let words: &[&str] = &[
        "urgent", "breaking", "flash", "emergency", "evacuat", "death toll",
        "killed", "explosion", "blast", "airstrike", "air strike", "earthquake",
        "landslide", "flash flood",
        unified_core::encoded_text::dw("7c247c2d7d147e29"), unified_core::encoded_text::dw("7d027d137d127d147d027d147e29"), unified_core::encoded_text::dw("7c227d117d0a7d027d14"), unified_core::encoded_text::dw("7d027c237c247d097d027d14"), unified_core::encoded_text::dw("7d087c207c217c22"), unified_core::encoded_text::dw("7d177c217d177c217c22"), unified_core::encoded_text::dw("7d167e297c21"), unified_core::encoded_text::dw("7d147d027c237d11857d177c207e297c23"),
        unified_core::encoded_text::dw("7f0c7d117d0f7c22"), unified_core::encoded_text::dw("7d177d0b7c207e29"), unified_core::encoded_text::dw("7d0f7c217c247d027d0f"), unified_core::encoded_text::dw("7d1c7d027d097c21"), unified_core::encoded_text::dw("7d0d7e297f367c237e29"), unified_core::encoded_text::dw("7f237d027c2d7d0a7c237c22"), unified_core::encoded_text::dw("7d0d7d147e297d0a"), unified_core::encoded_text::dw("7d167e357c217d027d0d"),
    ];
    if words.iter().any(|w| lower.contains(&crate::normalize::fold_script(w))) {
        return true;
    }
    // Magnitude: M5, M 5.9, magnitude 6.1 (floor 5.0).
    let toks: Vec<&str> = lower.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')).filter(|t| !t.is_empty()).collect();
    for (i, tok) in toks.iter().enumerate() {
        if let Some(rest) = tok.strip_prefix('m') {
            if let Ok(mag) = rest.parse::<f64>() {
                if (5.0..=10.0).contains(&mag) {
                    return true;
                }
            }
        }
        if *tok == "magnitude" {
            if let Some(mag) = toks.get(i + 1).and_then(|t| t.parse::<f64>().ok()) {
                if mag >= 5.0 {
                    return true;
                }
            }
        }
        // Casualty count: "<n> killed|deaths|injured|casualties|displaced".
        if tok.chars().all(|c| c.is_ascii_digit()) && !tok.is_empty() {
            if let Some(next) = toks.get(i + 1) {
                if ["killed", "deaths", "dead", "injured", "casualties", "displaced"].contains(next) {
                    return true;
                }
            }
        }
    }
    false
}

// ---------------------------------------------------------------------------
// Poll scheduling + per-feed health state (Go store/feeds.go §148-§151,
// §169, §271; ingest handleFetchError). State is caller-persisted
// (serde) so validators, failures and next-poll survive restarts —
// conditional GET no longer depends on the caller remembering ETags.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PollTier {
    Breaking,
    High,
    Normal,
    Slow,
    Opportunity,
}

impl PollTier {
    pub fn parse(raw: &str) -> PollTier {
        match raw.trim().to_uppercase().as_str() {
            "BREAKING" => PollTier::Breaking,
            "HIGH" => PollTier::High,
            "SLOW" => PollTier::Slow,
            "OPPORTUNITY" => PollTier::Opportunity,
            _ => PollTier::Normal,
        }
    }
    pub fn interval(self) -> Duration {
        match self {
            PollTier::Breaking => Duration::from_secs(3 * 60),
            PollTier::High => Duration::from_secs(5 * 60),
            PollTier::Normal => Duration::from_secs(12 * 60),
            PollTier::Slow => Duration::from_secs(30 * 60),
            PollTier::Opportunity => Duration::from_secs(60 * 60),
        }
    }
    /// Staleness window before a feed reads STALE (Go staleWindow).
    pub fn stale_window(self) -> Duration {
        match self {
            PollTier::Breaking | PollTier::High => Duration::from_secs(24 * 3600),
            PollTier::Normal => Duration::from_secs(72 * 3600),
            _ => Duration::from_secs(14 * 24 * 3600),
        }
    }
}

pub const MIN_POLL_DELAY: Duration = Duration::from_secs(2 * 60);
pub const MAX_POLL_DELAY: Duration = Duration::from_secs(6 * 3600);

/// Adaptive interval + exponential failure backoff with jitter,
/// clamped after jitter so the 6h cap is a real cap (Go NextPollDelay).
/// `jitter01` in [0,1) is injected for determinism in tests.
pub fn next_poll_delay(
    tier: PollTier,
    failures: usize,
    recent_items: usize,
    adaptive: bool,
    jitter01: f64,
) -> Duration {
    let mut base = tier.interval();
    if adaptive {
        if recent_items == 0 && failures == 0 {
            base *= 2;
        }
        if recent_items >= 10 {
            base = (base / 2).max(MIN_POLL_DELAY);
        }
    }
    if failures > 0 {
        base = base.saturating_mul(1 << failures.min(6));
    }
    // Adversarial jitter (NaN/inf from a caller) must not panic
    // Duration::mul_f64; fall back to the midpoint.
    let jitter01 = if jitter01.is_finite() { jitter01.clamp(0.0, 0.999) } else { 0.5 };
    let jittered = base.mul_f64(0.8 + 0.4 * jitter01);
    jittered.clamp(MIN_POLL_DELAY, MAX_POLL_DELAY)
}

/// Operational health score 0..=100 (Go HealthScore §169).
pub fn health_score(consecutive_failures: usize, parse_ok: bool, stale: bool) -> u8 {
    let mut score: i32 = 100;
    if !parse_ok {
        score -= 35;
    }
    score -= (consecutive_failures.min(100) as i32) * 12;
    if stale {
        score -= 20;
    }
    score.clamp(0, 100) as u8
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct FeedState {
    pub feed_url: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub etag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_modified: Option<String>,
    pub consecutive_failures: usize,
    /// HEALTHY | EMPTY | STALE | DEGRADED | RATE_LIMITED | HTTP_ERROR |
    /// DISABLED | QUARANTINED | UNSTABLE | PARSER_ERROR | UNKNOWN
    pub health: String,
    pub health_score: u8,
    pub next_poll_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_success_ms: Option<u128>,
    pub total_runs: usize,
    pub total_inserted: usize,
    pub total_not_modified: usize,
    /// Consecutive 200-but-empty runs (parser/empty-feed signal).
    #[serde(default)]
    pub consecutive_empty: usize,
    #[serde(default)]
    pub total_empty_runs: usize,
    /// Runs deferred by a local gate (breaker/rate limit); these
    /// are not feed failures and never increment failure streaks.
    #[serde(default)]
    pub total_deferred: usize,
    #[serde(default)]
    pub total_failures: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_item_count: Option<usize>,
    /// Newest publish time this feed itself carried, last non-empty
    /// run. Staleness is judged on this, so 304s cannot keep a
    /// dead-quiet feed reading HEALTHY forever.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_newest_published_ms: Option<i64>,
}

/// Persisted feed errors are publisher-influenced text: bound them
/// and strip control characters so they cannot forge log/report
/// lines (wave 13).
fn sanitize_feed_error(err: &str) -> String {
    err.chars()
        .take(300)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl FeedState {
    pub fn new(feed_url: &str) -> Self {
        Self { feed_url: feed_url.to_string(), health: "UNKNOWN".into(), health_score: 100, ..Default::default() }
    }
    pub fn due(&self, now_ms: u128) -> bool {
        now_ms >= self.next_poll_ms
    }

    pub fn record_success(
        &mut self,
        status: u16,
        etag: Option<String>,
        last_modified: Option<String>,
        item_count: usize,
        newest_published_ms: Option<i64>,
        tier: PollTier,
        now_ms: u128,
        jitter01: f64,
    ) -> Duration {
        self.total_runs += 1;
        if status == 304 {
            self.total_not_modified += 1;
        }
        // Validators: keep the old ones on 304 (server may omit
        // them). Bounded and control-free (wave 13): they are
        // persisted and replayed as request headers, so a flood or
        // CRLF-bearing validator must never be stored.
        let clean_validator = |v: Option<String>| {
            v.map(|s| s.trim().chars().take(512).collect::<String>())
                .filter(|s| !s.is_empty() && !s.chars().any(|c| c.is_control()))
        };
        if let Some(v) = clean_validator(etag) {
            self.etag = Some(v);
        }
        if let Some(v) = clean_validator(last_modified) {
            self.last_modified = Some(v);
        }
        let effective_newest = newest_published_ms.or(self.last_newest_published_ms);
        let stale = effective_newest
            .map(|p| now_ms as i64 - p > tier.stale_window().as_millis() as i64)
            .unwrap_or(false);
        self.health = if item_count == 0 && status != 304 {
            "EMPTY".into()
        } else if stale {
            "STALE".into()
        } else if status == 304 && (self.health == "EMPTY" || self.health == "STALE") {
            // 304 = unchanged: an empty/stale feed stays empty/stale,
            // a conditional hit must not resurrect it to HEALTHY.
            self.health.clone()
        } else {
            "HEALTHY".into()
        };
        self.consecutive_failures = 0;
        if status != 304 {
            self.last_item_count = Some(item_count);
            if item_count == 0 {
                self.consecutive_empty += 1;
                self.total_empty_runs += 1;
            } else {
                self.consecutive_empty = 0;
            }
            if newest_published_ms.is_some() {
                self.last_newest_published_ms = newest_published_ms;
            }
        }
        self.health_score = health_score(0, true, stale || self.health == "STALE");
        if self.health == "EMPTY" {
            // Reachable but publishing nothing is not perfect health,
            // and a growing empty streak decays further.
            let cap = 60usize.saturating_sub(10 * self.consecutive_empty.saturating_sub(1));
            self.health_score = self.health_score.min(cap.max(20) as u8);
        }
        self.last_status = Some(status);
        self.last_error = None;
        self.last_success_ms = Some(now_ms);
        let delay = next_poll_delay(tier, 0, item_count, true, jitter01);
        self.next_poll_ms = now_ms + delay.as_millis();
        delay
    }

    /// Failure backoff table (Go handleFetchError §271): SSRF 24h
    /// quarantine, 429 Retry-After/1h, 404/410 24h, 401/403 12h
    /// disabled, everything else exponential poll backoff.
    pub fn record_failure(&mut self, err: &str, tier: PollTier, now_ms: u128, jitter01: f64) -> Duration {
        self.total_runs += 1;
        self.total_failures += 1;
        self.consecutive_failures += 1;
        let failures = self.consecutive_failures;
        let status = error_status(err);
        let lower = err.to_ascii_lowercase();
        let (health, delay) = if lower.contains("ssrf") || lower.contains("target blocked") {
            ("QUARANTINED", Duration::from_secs(24 * 3600))
        } else if status == Some(429) {
            // Respect Retry-After within sane bounds: a publisher
            // asking for a year (or zero) must not park/hammer us.
            let after = error_retry_after(err).unwrap_or(Duration::from_secs(3600));
            ("RATE_LIMITED", after.clamp(Duration::from_secs(60), Duration::from_secs(7 * 24 * 3600)))
        } else if matches!(status, Some(404) | Some(410)) {
            ("HTTP_ERROR", Duration::from_secs(24 * 3600))
        } else if matches!(status, Some(401) | Some(403)) {
            ("DISABLED", Duration::from_secs(12 * 3600))
        } else if lower.contains("too large") {
            ("UNSTABLE", next_poll_delay(tier, failures, 0, true, jitter01))
        } else if lower.contains("unexpected content type")
            || lower.contains("malformed_feed")
            || lower.contains("persist_failed")
        {
            ("PARSER_ERROR", next_poll_delay(tier, failures, 0, true, jitter01))
        } else if lower.contains("redirect loop") || lower.contains("redirect downgrade") {
            ("UNSTABLE", Duration::from_secs(24 * 3600))
        } else if lower.contains("circuit open") {
            ("DEGRADED", Duration::from_secs(5 * 60))
        } else if failures >= 8 {
            ("UNSTABLE", next_poll_delay(tier, failures, 0, true, jitter01))
        } else {
            ("DEGRADED", next_poll_delay(tier, failures, 0, true, jitter01))
        };
        self.health = health.into();
        self.health_score = health_score(failures, health != "PARSER_ERROR", false);
        self.last_status = status;
        self.last_error = Some(sanitize_feed_error(err));
        self.next_poll_ms = now_ms + delay.as_millis();
        delay
    }

    /// Local gate deferral (circuit breaker open / domain rate
    /// limit): the feed was never contacted, so this is not a feed
    /// failure — failure streaks and health verdicts stay untouched,
    /// only the next-poll time moves to the gate's wait.
    pub fn record_deferred(&mut self, err: &str, health: &str, wait_ms: u128, now_ms: u128) {
        self.total_deferred += 1;
        if self.health == "UNKNOWN" || self.health == "HEALTHY" {
            // Only known health labels persist (wave 13).
            self.health = match health {
                "HEALTHY" | "EMPTY" | "STALE" | "DEGRADED" | "RATE_LIMITED"
                | "HTTP_ERROR" | "DISABLED" | "QUARANTINED" | "UNSTABLE"
                | "PARSER_ERROR" | "UNKNOWN" => health.to_string(),
                _ => "DEGRADED".to_string(),
            };
        }
        self.last_error = Some(sanitize_feed_error(err));
        self.next_poll_ms = now_ms + wait_ms.max(1000);
    }

    /// Successful runs / completed runs (deferrals excluded).
    pub fn success_rate(&self) -> Option<f64> {
        if self.total_runs == 0 {
            None
        } else {
            Some(
                (self.total_runs.saturating_sub(self.total_failures)) as f64
                    / self.total_runs as f64,
            )
        }
    }
}

impl FeedState {
    /// Health as of `now_ms`, not as of the last run: a feed that was
    /// HEALTHY at its last success but has not succeeded within the
    /// tier's stale window reads STALE with a decayed score, and an
    /// expired rate-limit window reads DEGRADED (due for a retry, not
    /// still limited). Terminal states (QUARANTINED/DISABLED/
    /// HTTP_ERROR) keep their stored verdict.
    pub fn effective_health(&self, tier: PollTier, now_ms: u128) -> (String, u8) {
        match self.health.as_str() {
            "QUARANTINED" | "DISABLED" | "HTTP_ERROR" | "PARSER_ERROR" | "UNSTABLE" => {
                (self.health.clone(), self.health_score)
            }
            "RATE_LIMITED" if now_ms >= self.next_poll_ms => {
                ("DEGRADED".to_string(), self.health_score.min(70))
            }
            _ => {
                let stale_by_age = self.last_success_ms
                    .map(|last| now_ms.saturating_sub(last) > tier.stale_window().as_millis())
                    .unwrap_or(false)
                    || self
                        .last_newest_published_ms
                        .map(|p| {
                            now_ms as i64 - p > tier.stale_window().as_millis() as i64
                        })
                        .unwrap_or(false);
                if stale_by_age && self.health != "STALE" {
                    ("STALE".to_string(), self.health_score.min(50))
                } else if self.health == "EMPTY" {
                    (self.health.clone(), self.health_score.min(60))
                } else {
                    (self.health.clone(), self.health_score)
                }
            }
        }
    }
}

/// Fetch+ingest one feed with tracked state: conditional GET from the
/// stored validators, in-run retry for transient errors, breaker and
/// rate-limit gates per domain, health/next-poll updated either way.
/// A not-due feed is the caller's choice to skip (see pack variant);
/// this entry point always runs (manual "test feed" equivalent).
/// Monitor: one `ingest_feed` operation; breaker/rate-limit gate
/// rejections, each fetch attempt, each scheduled retry, a breaker
/// trip, and the final failure are particles linked under it.
#[allow(clippy::too_many_arguments)]
pub fn ingest_url_tracked(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
    state: &mut FeedState,
    tier: PollTier,
    retry: &RetryPolicy,
    breaker: &mut CircuitBreaker,
    limiter: &mut DomainRateLimiter,
    now_ms: u128,
) -> FeedRunResult {
    ingest_url_tracked_monitored(
        db, url, meta, opts, state, tier, retry, breaker, limiter, now_ms,
        crate::monitor::default_monitor().as_ref(), None,
    )
}

/// [`ingest_url_tracked`] recording into an explicit monitor.
#[allow(clippy::too_many_arguments)]
pub fn ingest_url_tracked_with_monitor(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
    state: &mut FeedState,
    tier: PollTier,
    retry: &RetryPolicy,
    breaker: &mut CircuitBreaker,
    limiter: &mut DomainRateLimiter,
    now_ms: u128,
    monitor: &BugMonitor,
) -> FeedRunResult {
    ingest_url_tracked_monitored(
        db, url, meta, opts, state, tier, retry, breaker, limiter, now_ms,
        Some(monitor), None,
    )
}

#[allow(clippy::too_many_arguments)]
fn ingest_url_tracked_monitored(
    db: &mut NewsDb,
    url: &str,
    meta: &FeedMeta,
    opts: &FetchOptions,
    state: &mut FeedState,
    tier: PollTier,
    retry: &RetryPolicy,
    breaker: &mut CircuitBreaker,
    limiter: &mut DomainRateLimiter,
    now_ms: u128,
    monitor: Option<&BugMonitor>,
    parent_correlation_id: Option<&str>,
) -> FeedRunResult {
    let mut meta = meta.clone();
    if meta.feed_url.is_empty() {
        meta.feed_url = url.to_string();
    }
    let host = crate::fetch::parse_url(url).map(|p| p.host).unwrap_or_default();
    let jitter01 = ((now_ms / 1000) % 1000) as f64 / 1000.0;
    let op = crate::monitor::begin_operation(
        monitor,
        parent_correlation_id,
        "ingest_feed",
        if host.is_empty() { None } else { Some(host.as_str()) },
    );
    let parent = op.as_ref().map(|g| g.correlation_id().to_string());
    // Failure exit: update tracked health/backoff, close the operation
    // with the exact cause + health particle details, build the result.
    let fail = |state: &mut FeedState,
                err: String,
                attempts: usize,
                op: Option<unified_core::bug_monitor::OperationGuard>| {
        state.record_failure(&err, tier, now_ms, jitter01);
        if let Some(op) = op {
            let f = crate::monitor::classify_fetch_error(&err);
            let health = state.health.clone();
            let failures = state.consecutive_failures;
            let next_poll_in_ms = state.next_poll_ms.saturating_sub(now_ms);
            op.error_with(crate::monitor::cause_of(&f), |ev| {
                ev.next_step(f.next_step.clone())
                    .detail_int("attempts", attempts as i64)
                    .detail_text("health", &health)
                    .detail_int("consecutive_failures", failures as i64)
                    .detail_int("next_poll_in_ms", next_poll_in_ms as i64)
                    .detail_fingerprint("feed_url", url)
            });
        }
        FeedRunResult {
            feed_url: url.to_string(),
            source_name: meta.source_name.clone(),
            ok: false,
            not_modified: false,
            status: state.last_status.unwrap_or(0),
            etag: state.etag.clone(),
            last_modified: state.last_modified.clone(),
            report: IngestReport::default(),
            error: Some(err),
            attempts,
            next_poll_ms: Some(state.next_poll_ms),
            warning: None,
        }
    };
    // Gate deferral exit: no feed contact, no failure streak.
    let defer = |state: &mut FeedState,
                 err: String,
                 health: &str,
                 wait_ms: u128,
                 op: Option<unified_core::bug_monitor::OperationGuard>| {
        state.record_deferred(&err, health, wait_ms, now_ms);
        if let Some(op) = op {
            let f = crate::monitor::classify_fetch_error(&err);
            op.error_with(crate::monitor::cause_of(&f), |ev| {
                ev.next_step(f.next_step.clone())
                    .detail_int("attempts", 0)
                    .detail_bool("deferred", true)
                    .detail_int("next_poll_in_ms", wait_ms as i64)
                    .detail_fingerprint("feed_url", url)
            });
        }
        FeedRunResult {
            feed_url: url.to_string(),
            source_name: meta.source_name.clone(),
            ok: false,
            not_modified: false,
            status: state.last_status.unwrap_or(0),
            etag: state.etag.clone(),
            last_modified: state.last_modified.clone(),
            report: IngestReport::default(),
            error: Some(err),
            attempts: 0,
            next_poll_ms: Some(state.next_poll_ms),
            warning: None,
        }
    };
    if let Err(e) = breaker.allow(&host, now_ms) {
        let f = crate::monitor::classify_fetch_error(&e);
        let cooldown = breaker.cooldown_remaining_ms(&host, now_ms).unwrap_or(0);
        let failures = breaker.failure_count(&host);
        crate::monitor::record_failure(
            monitor, parent.as_deref(), "circuit_breaker", Some(&host), &f,
            |ev| {
                ev.detail_int("cooldown_remaining_ms", cooldown as i64)
                    .detail_int("consecutive_failures", failures as i64)
                    .detail_int("breaker_threshold", breaker.threshold as i64)
                    .detail_fingerprint("feed_url", url)
            },
        );
        return defer(state, e, "DEGRADED", cooldown.max(1000), op);
    }
    if let Err(wait_ms) = limiter.try_acquire(&host, now_ms) {
        // A half-open breaker trial must not leak when the limiter
        // defers us before any fetch happens.
        breaker.release_trial(&host);
        let e = format!("fetcher: domain rate limit, retry in {wait_ms}ms");
        let f = crate::monitor::classify_fetch_error(&e);
        crate::monitor::record_failure(
            monitor, parent.as_deref(), "domain_rate_limit", Some(&host), &f,
            |ev| {
                ev.detail_int("wait_ms", wait_ms as i64)
                    .detail_int("per_minute", limiter.per_minute as i64)
                    .detail_fingerprint("feed_url", url)
            },
        );
        return defer(state, e, "RATE_LIMITED", wait_ms, op);
    }
    let mut fetch_opts = opts.clone();
    fetch_opts.etag = state.etag.clone().or_else(|| opts.etag.clone());
    fetch_opts.last_modified = state.last_modified.clone().or_else(|| opts.last_modified.clone());
    let outcome = fetch_with_retry_monitored(url, &fetch_opts, retry, monitor, parent.as_deref());
    match outcome.result {
        Ok(resp) => {
            breaker.record_success(&host);
            let (report, item_count, newest, warning, failure) = if resp.not_modified {
                (IngestReport::default(), 0, None, None, None)
            } else {
                let detailed = ingest_xml_detailed(db, &resp.body, &meta);
                let warning = feed_body_warning(&resp.body, detailed.item_count);
                let failure = detailed.failure();
                (
                    detailed.report,
                    detailed.item_count,
                    detailed.newest_published_ms,
                    warning,
                    failure,
                )
            };
            state.total_inserted += report.inserted;
            if let Some(failure) = failure {
                // Malformed body / unpersisted ingest: PARSER_ERROR
                // health + backoff, validators NOT stored (a stored
                // ETag would 304 and hide the broken feed).
                state.record_failure(&failure, tier, now_ms, jitter01);
                if let Some(op) = op {
                    let health = state.health.clone();
                    op.finish_with(Outcome::Observed, |ev| {
                        ev.detail_int("http_status", resp.status as i64)
                            .detail_int("attempts", outcome.attempts as i64)
                            .detail_int("seen", report.seen as i64)
                            .detail_int("inserted", report.inserted as i64)
                            .detail_text("health", &health)
                            .detail_fingerprint("feed_url", url)
                    });
                }
                return FeedRunResult {
                    feed_url: url.to_string(),
                    source_name: meta.source_name.clone(),
                    ok: false,
                    not_modified: false,
                    status: resp.status,
                    etag: state.etag.clone(),
                    last_modified: state.last_modified.clone(),
                    report,
                    error: Some(failure),
                    attempts: outcome.attempts,
                    next_poll_ms: Some(state.next_poll_ms),
                    warning,
                };
            }
            state.record_success(
                resp.status,
                resp.etag.clone(),
                resp.last_modified.clone(),
                item_count,
                newest,
                tier,
                now_ms,
                jitter01,
            );
            if let Some(op) = op {
                let health = state.health.clone();
                op.finish_with(Outcome::Ok, |ev| {
                    ev.detail_int("http_status", resp.status as i64)
                        .detail_bool("not_modified", resp.not_modified)
                        .detail_int("attempts", outcome.attempts as i64)
                        .detail_int("seen", report.seen as i64)
                        .detail_int("inserted", report.inserted as i64)
                        .detail_int("rejected", report.rejected as i64)
                        .detail_text("health", &health)
                        .detail_fingerprint("feed_url", url)
                });
            }
            FeedRunResult {
                feed_url: url.to_string(),
                source_name: meta.source_name.clone(),
                ok: true,
                not_modified: resp.not_modified,
                status: resp.status,
                etag: state.etag.clone(),
                last_modified: state.last_modified.clone(),
                report,
                error: None,
                attempts: outcome.attempts,
                next_poll_ms: Some(state.next_poll_ms),
                warning,
            }
        }
        Err(e) => {
            // HTML instead of a feed: tracked ingest gets the same
            // one-shot autodiscovery fallback as ingest_url (wave 17;
            // wave 16 left tracked ingest without it). Success is
            // recorded on the tracked state like any healthy run,
            // with the feed_autodiscovered warning preserved so the
            // operator can fix the configured URL.
            if e.contains("unexpected content type") && !opts.allow_html {
                if let Some(mut result) =
                    try_autodiscovery(db, url, &meta, opts, monitor, parent.as_deref())
                {
                    breaker.record_success(&host);
                    state.total_inserted += result.report.inserted;
                    state.record_success(
                        result.status,
                        result.etag.clone(),
                        result.last_modified.clone(),
                        result.report.seen,
                        None,
                        tier,
                        now_ms,
                        jitter01,
                    );
                    result.attempts = outcome.attempts + result.attempts.saturating_sub(1);
                    result.next_poll_ms = Some(state.next_poll_ms);
                    if let Some(op) = op {
                        let health = state.health.clone();
                        op.finish_with(Outcome::Ok, |ev| {
                            ev.detail_int("http_status", result.status as i64)
                                .detail_bool("autodiscovered", true)
                                .detail_int("inserted", result.report.inserted as i64)
                                .detail_text("health", &health)
                                .detail_fingerprint("feed_url", url)
                        });
                    }
                    return result;
                }
            }
            let was_open = breaker.is_open(&host, now_ms);
            // Only transient failures (and SSRF/rebinding signals)
            // count toward the domain breaker: one dead feed's 404
            // must not gate every healthy feed on the domain.
            let counts_toward_breaker = crate::fetch::is_retryable_error(&e)
                || e.contains("ssrf")
                || e.contains("target blocked");
            if counts_toward_breaker {
                breaker.record_failure(&host, now_ms);
            } else {
                breaker.release_trial(&host);
            }
            if !was_open && breaker.is_open(&host, now_ms) {
                // The trip itself is a particle: from here the domain
                // is gated, which the next feeds must be able to see.
                let f = crate::monitor::classify_fetch_error(
                    "fetcher: circuit open (tripped)",
                );
                let failures = breaker.failure_count(&host);
                crate::monitor::record_failure(
                    monitor, parent.as_deref(), "circuit_breaker_tripped", Some(&host), &f,
                    |ev| {
                        ev.detail_int("consecutive_failures", failures as i64)
                            .detail_int("breaker_threshold", breaker.threshold as i64)
                            .detail_int("cooldown_ms", breaker.cooldown_ms as i64)
                            .detail_fingerprint("feed_url", url)
                    },
                );
            }
            fail(state, e, outcome.attempts, op)
        }
    }
}

/// Tracked pack ingestion: skips feeds not yet due, carries validators
/// and health in `states` (keyed by feed URL, caller-persisted), and
/// shares one breaker/limiter across the pack so a dead domain is
/// gated once, not once per feed.
pub fn ingest_pack_tracked(
    db: &mut NewsDb,
    pack: &FeedPack,
    opts: &FetchOptions,
    states: &mut HashMap<String, FeedState>,
    tier: PollTier,
    retry: &RetryPolicy,
    now_ms: u128,
    limit: usize,
) -> PipelineReport {
    ingest_pack_tracked_monitored(
        db, pack, opts, states, tier, retry, now_ms, limit,
        crate::monitor::default_monitor().as_ref(),
    )
}

/// [`ingest_pack_tracked`] recording into an explicit monitor: one
/// `ingest_pack` operation with each tracked `ingest_feed` under it.
#[allow(clippy::too_many_arguments)]
pub fn ingest_pack_tracked_with_monitor(
    db: &mut NewsDb,
    pack: &FeedPack,
    opts: &FetchOptions,
    states: &mut HashMap<String, FeedState>,
    tier: PollTier,
    retry: &RetryPolicy,
    now_ms: u128,
    limit: usize,
    monitor: &BugMonitor,
) -> PipelineReport {
    ingest_pack_tracked_monitored(db, pack, opts, states, tier, retry, now_ms, limit, Some(monitor))
}

#[allow(clippy::too_many_arguments)]
fn ingest_pack_tracked_monitored(
    db: &mut NewsDb,
    pack: &FeedPack,
    opts: &FetchOptions,
    states: &mut HashMap<String, FeedState>,
    tier: PollTier,
    retry: &RetryPolicy,
    now_ms: u128,
    limit: usize,
    monitor: Option<&BugMonitor>,
) -> PipelineReport {
    let op = crate::monitor::begin_operation(monitor, None, "ingest_pack", None);
    let parent = op.as_ref().map(|g| g.correlation_id().to_string());
    let mut report = PipelineReport::default();
    let mut breaker = CircuitBreaker::default();
    let mut limiter = DomainRateLimiter::default();
    for feed in pack.feeds.iter().take(if limit == 0 { usize::MAX } else { limit }) {
        let state = states
            .entry(feed.xml_url.clone())
            .or_insert_with(|| FeedState::new(&feed.xml_url));
        if !state.due(now_ms) {
            report.feeds_skipped_not_due += 1;
            continue;
        }
        let meta = FeedMeta {
            source_name: feed.title.clone(),
            category_key: feed.category_key.clone(),
            language: feed.language.clone(),
            scope: feed.scope.clone(),
            feed_url: feed.xml_url.clone(),
            ..Default::default()
        };
        let result = ingest_url_tracked_monitored(
            db, &feed.xml_url, &meta, opts, state, tier, retry, &mut breaker, &mut limiter,
            now_ms, monitor, parent.as_deref(),
        );
        report.feeds_total += 1;
        if result.ok {
            report.feeds_ok += 1;
            if result.not_modified {
                report.feeds_not_modified += 1;
            }
        } else {
            report.feeds_failed += 1;
        }
        add_totals(&mut report.totals, &result.report);
        report.results.push(result);
    }
    if let Some(op) = op {
        let outcome = if report.feeds_failed > 0 { Outcome::Observed } else { Outcome::Ok };
        op.finish_with(outcome, |ev| {
            ev.detail_int("feeds_total", report.feeds_total as i64)
                .detail_int("feeds_ok", report.feeds_ok as i64)
                .detail_int("feeds_failed", report.feeds_failed as i64)
                .detail_int("feeds_skipped_not_due", report.feeds_skipped_not_due as i64)
                .detail_int("inserted", report.totals.inserted as i64)
        });
    }
    report
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::opml::parse_opml;

    const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel>
      <title>Fixture</title>
      <item><title>Floods hit Herat city center</title>
        <link>https://a.af/story/1</link>
        <description>Rescue operation under way</description>
        <pubDate>Mon, 21 Dec 2026 06:30:00 GMT</pubDate>
        <guid>a-1</guid></item>
      <item><title>Cricket match in Kabul stadium</title>
        <link>https://a.af/story/2</link><description>Big match</description></item>
    </channel></rss>"#;

    const ATOM: &str = r#"<?xml version="1.0"?><feed xmlns="http://www.w3.org/2005/Atom">
      <title>Atom fixture</title>
      <entry><title>Economy and trade grow in Kabul</title>
        <link rel="alternate" href="https://b.af/news/1"/>
        <link rel="self" href="https://b.af/feed.atom"/>
        <summary>Markets up</summary>
        <published>2026-12-21T06:30:00Z</published>
        <id>urn:b:1</id><author><name>B Reporter</name></author></entry>
    </feed>"#;

    #[test]
    fn ingest_xml_fixtures_rss_and_atom() {
        let mut db = NewsDb::new();
        let meta = FeedMeta {
            source_name: "Fixture A".into(),
            category_key: Some("afghanistan-direct-news".into()),
            language: Some("en".into()),
            scope: Some("afghanistan".into()),
            feed_url: "https://a.af/feed.xml".into(),
            ..Default::default()
        };
        let r = ingest_xml(&mut db, RSS, &meta);
        assert_eq!(r.inserted, 2, "{r:?}");
        // Re-ingest is fully deduplicated.
        let r = ingest_xml(&mut db, RSS, &meta);
        assert_eq!(r.inserted, 0);
        assert_eq!(r.duplicates_url, 2);

        let meta_b = FeedMeta { source_name: "Fixture B".into(), ..meta.clone() };
        let r = ingest_xml(&mut db, ATOM, &meta_b);
        assert_eq!(r.inserted, 1);
        let atom = db.articles.iter().find(|a| a.source_name == "Fixture B").unwrap();
        assert_eq!(atom.original_url, "https://b.af/news/1");
        assert_eq!(atom.author.as_deref(), Some("B Reporter"));
        assert!(atom.published_ms.is_some());
        assert_eq!(db.len(), 3);
    }

    #[test]
    fn ingest_pack_records_failures_without_aborting() {
        // Both feeds fail here (https public feed blocked by this
        // sandbox's fake-IP egress/SSRF guard; private feed SSRF):
        // both recorded as failures, run completes, nothing inserted.
        // HTTPS itself is supported via rustls now.
        let pack = parse_opml(r#"<opml><body>
          <outline text="F" categoryKey="world-breaking">
            <outline text="HTTPS feed" xmlUrl="https://example.com/feed.xml" language="en" scope="global"/>
            <outline text="Private feed" xmlUrl="http://127.0.0.1/feed.xml"/>
          </outline></body></opml>"#);
        let mut db = NewsDb::new();
        let report = ingest_pack(&mut db, &pack, &FetchOptions::default(), 0);
        assert_eq!(report.feeds_total, 2);
        assert_eq!(report.feeds_ok, 0);
        assert_eq!(report.feeds_failed, 2);
        let e0 = report.results[0].error.as_deref().unwrap();
        assert!(!e0.contains("HTTPS_UNSUPPORTED"), "{e0}");
        assert!(report.results[1].error.as_deref().unwrap().contains("ssrf"));
        assert!(db.is_empty());
    }

    /// Live proof (ignored in the normal suite — no network dependence):
    /// `NEWS_LIVE_URL=http://… cargo test -p unified-news -- --ignored
    /// --nocapture live_ingest` ingests a real public feed end to end.
    #[test]
    #[ignore]
    fn live_ingest_real_feed() {
        let url = std::env::var("NEWS_LIVE_URL")
            .unwrap_or_else(|_| "http://rss.cnn.com/rss/edition.rss".to_string());
        let mut db = NewsDb::new();
        let meta = FeedMeta { source_name: "live".into(), feed_url: url.clone(), ..Default::default() };
        let result = ingest_url(&mut db, &url, &meta, &FetchOptions::default());
        println!("live feed: {url}");
        println!("ok={} status={} etag={:?} error={:?}",
            result.ok, result.status, result.etag, result.error);
        println!("report: {:?}", result.report);
        for a in db.articles.iter().take(5) {
            println!("- [{}] {} <{}>", a.primary_category(), a.title, a.canonical_url);
        }
        let page = crate::api::list_articles(
            &db, &crate::store::ArticleQuery { limit: 3, ..Default::default() },
        ).unwrap();
        println!("api page items={} nextCursor={:?}",
            page["items"].as_array().unwrap().len(), page["nextCursor"]);
        if result.ok {
            assert!(result.report.inserted > 0, "no articles inserted from live feed");
            // Second run over the same items deduplicates fully.
            let again = ingest_url(&mut db, &url, &meta, &FetchOptions::default());
            println!("second run: {:?}", again.report);
            assert_eq!(again.report.inserted, 0);
            return;
        }
        // Live fetch failed for another reason (offline, publisher
        // down, ...). Note: fake-IP proxy DNS (198.18.0.0/15 answers
        // for a name) is allowed narrowly since wave 14, so that
        // alone no longer lands here. Fall back to a local fixture
        // server for the end-to-end proof.
        println!("real feed not ingestible here (see error above); local fixture proof:");
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Fixture</title>
          <item><title>Breaking: Floods hit Herat city center</title>
            <link>https://a.af/story/1?utm_source=fixture</link>
            <description>Rescue operation under way in Herat</description>
            <pubDate>Mon, 21 Dec 2026 06:30:00 GMT</pubDate></item>
          <item><title>سیلاب در هرات خسارت زد</title>
            <link>https://b.af/news/2</link><description>کمک‌های بشری رسید</description></item>
          <item><title>Cricket match in Kabul stadium today</title>
            <link>https://a.af/story/3</link><description>Big match</description></item>
        </channel></rss>"#;
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nETag: \"fx1\"\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let fixture_url = format!("http://{addr}/feed.xml");
        let opts = FetchOptions { allow_private: true, ..Default::default() };
        let meta = FeedMeta {
            source_name: "fixture".into(),
            category_key: Some("afghanistan-direct-news".into()),
            feed_url: fixture_url.clone(),
            ..Default::default()
        };
        let mut db = NewsDb::new();
        let result = ingest_url(&mut db, &fixture_url, &meta, &opts);
        println!("fixture feed: {fixture_url}");
        println!("ok={} status={} etag={:?} error={:?}",
            result.ok, result.status, result.etag, result.error);
        println!("report: {:?}", result.report);
        for a in &db.articles {
            println!("- [{}|{}|prov={:?}] {} <{}>",
                a.primary_category(), a.language, a.province_id, a.title, a.canonical_url);
        }
        let page = crate::api::list_articles(
            &db, &crate::store::ArticleQuery { limit: 2, ..Default::default() },
        ).unwrap();
        println!("api page items={} nextCursor={:?}",
            page["items"].as_array().unwrap().len(), page["nextCursor"]);
        println!("home breaking={} provinces={}",
            crate::api::home(&db, Some("herat"), None)["breaking"].as_array().unwrap().len(),
            crate::api::provinces(&db)["items"].as_array().unwrap().len());
        assert!(result.ok);
        assert_eq!(result.report.inserted, 3);
        let again = ingest_url(&mut db, &fixture_url, &meta, &opts);
        println!("second run: {:?}", again.report);
        assert_eq!(again.report.inserted, 0);
        assert_eq!(again.report.duplicates_url, 3);
    }
    #[test]
    fn breaking_score_qualifying_cap_and_bulk_guard() {
        // Official realtime + priority 5 alone = 0.60 but no qualifying
        // signal: not breaking (Go §164 rationale).
        let sig = BreakingSignals { official_realtime: true, priority: 5, ..Default::default() };
        let (flag, score, reasons) = decide_breaking(&sig, 3, 0, 2);
        assert!(!flag && (score - 0.6).abs() < 1e-9, "{reasons:?}");
        // Same + local scope: flagged.
        let sig = BreakingSignals { scope: "afghanistan".into(), ..sig.clone() };
        assert!(decide_breaking(&sig, 3, 0, 2).0);
        // Run cap.
        assert!(!decide_breaking(&sig, 3, 2, 2).0);
        // Corroboration path without official source.
        let sig = BreakingSignals {
            safety_category: "disasters".into(), recent_publish: true, priority: 4,
            distinct_sources: 3, urgency_marker: true, ..Default::default()
        };
        let (flag, score, _) = decide_breaking(&sig, 3, 0, 2);
        assert!(flag && (score - 0.63).abs() < 1e-9, "score {score}");
        // Bulk stream, ranking only: blocked even at threshold.
        let sig = BreakingSignals { official_realtime: true, priority: 5, scope: "global".into(), ..Default::default() };
        assert!(!decide_breaking(&sig, 25, 0, 2).0);
    }

    #[test]
    fn urgency_marker_severity_floor() {
        assert!(has_urgency_marker("M5.9 earthquake near Herat"));
        assert!(has_urgency_marker("magnitude 6.1 quake"));
        assert!(!has_urgency_marker("M1.0 tremor recorded"));
        assert!(has_urgency_marker("12 killed in blast"));
        assert!(has_urgency_marker("انفجار در کابل کشته برجا گذاشت"));
        assert!(!has_urgency_marker("Cricket team wins match in Kabul"));
    }

    #[test]
    fn poll_delay_backoff_health_and_failure_table() {
        // Adaptive: busy feed halves, empty doubles, failures exponentiate.
        assert_eq!(next_poll_delay(PollTier::Normal, 0, 20, true, 0.5), Duration::from_secs(6 * 60));
        assert_eq!(next_poll_delay(PollTier::Normal, 0, 0, true, 0.5), Duration::from_secs(24 * 60));
        let d = next_poll_delay(PollTier::Normal, 3, 0, true, 0.5);
        assert_eq!(d, Duration::from_secs(12 * 60 * 8));
        // Cap is a real cap even with max jitter.
        assert_eq!(next_poll_delay(PollTier::Slow, 6, 0, true, 0.999), MAX_POLL_DELAY);
        assert_eq!(health_score(0, true, false), 100);
        assert_eq!(health_score(2, false, true), 100 - 24 - 35 - 20);

        let now = 1_000_000_000u128;
        let mut st = FeedState::new("https://e.af/feed");
        st.record_failure("fetcher: http status 429 retry-after=7200", PollTier::Normal, now, 0.5);
        assert_eq!(st.health, "RATE_LIMITED");
        assert_eq!(st.next_poll_ms, now + 7_200_000);
        st.record_failure("fetcher: http status 410", PollTier::Normal, now, 0.5);
        assert_eq!(st.next_poll_ms, now + 24 * 3600 * 1000);
        st.record_failure("fetcher: target blocked: ssrf: x", PollTier::Normal, now, 0.5);
        assert_eq!(st.health, "QUARANTINED");
        assert_eq!(st.consecutive_failures, 3);
        st.record_failure("fetcher: http status 403", PollTier::Normal, now, 0.5);
        assert_eq!(st.health, "DISABLED");
        // Success resets failures and keeps validators across a 304.
        st.record_success(200, Some("\"v9\"".into()), None, 5, None, PollTier::Normal, now, 0.5);
        assert_eq!(st.consecutive_failures, 0);
        assert_eq!(st.health, "HEALTHY");
        st.record_success(304, None, None, 0, None, PollTier::Normal, now, 0.5);
        assert_eq!(st.etag.as_deref(), Some("\"v9\""));
        assert_eq!(st.total_not_modified, 1);
        // State survives serde round-trip (caller persistence).
        let restored: FeedState = serde_json::from_str(&serde_json::to_string(&st).unwrap()).unwrap();
        assert_eq!(restored, st);
    }

    #[test]
    fn tracked_ingest_retries_then_conditional_304() {
        // Fixture server: 503 once, then 200+ETag, then 304 on
        // If-None-Match. Proves retry + stored-validator conditional
        // GET + state scheduling end to end (local fixture only;
        // public-feed egress is SSRF-blocked in this sandbox).
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for i in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let resp = if i == 0 {
                    "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\n\r\n".to_string()
                } else if req.contains("if-none-match: \"fx1\"") {
                    "HTTP/1.1 304 Not Modified\r\nETag: \"fx1\"\r\nContent-Length: 0\r\n\r\n".to_string()
                } else {
                    let body = RSS;
                    format!("HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nETag: \"fx1\"\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                };
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let url = format!("http://{addr}/feed.xml");
        let opts = FetchOptions { allow_private: true, ..Default::default() };
        let meta = FeedMeta { source_name: "Fixture".into(), feed_url: url.clone(), ..Default::default() };
        let retry = RetryPolicy { base_delay: Duration::from_millis(1), max_delay: Duration::from_millis(5), ..Default::default() };
        let mut db = NewsDb::new();
        let mut state = FeedState::new(&url);
        let mut breaker = CircuitBreaker::default();
        let mut limiter = DomainRateLimiter::default();
        // Fixed clock 30 min after the fixture pubDate: the feed
        // health judgement is freshness-based, so a wall-clock now
        // makes this fixture read STALE once real time passes the
        // stale window (it did, 72h after 2026-12-21).
        let now = 1_797_836_400_000u128; // 2026-12-21T07:00:00Z
        let r = ingest_url_tracked(&mut db, &url, &meta, &opts, &mut state, PollTier::Normal, &retry, &mut breaker, &mut limiter, now);
        assert!(r.ok, "{r:?}");
        assert_eq!(r.attempts, 2, "503 retried once");
        assert_eq!(r.report.inserted, 2);
        assert_eq!(state.etag.as_deref(), Some("\"fx1\""));
        assert_eq!(state.health, "HEALTHY");
        assert!(state.next_poll_ms > now);
        // Second run sends stored ETag, gets 304, inserts nothing.
        let r = ingest_url_tracked(&mut db, &url, &meta, &opts, &mut state, PollTier::Normal, &retry, &mut breaker, &mut limiter, now + 1000);
        assert!(r.ok && r.not_modified, "{r:?}");
        assert_eq!(r.report.inserted, 0);
        assert_eq!(state.total_not_modified, 1);
        assert_eq!(db.len(), 2);
    }

    #[test]
    fn monitor_records_breaker_gate_trip_and_rate_limit() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("breaker");
        let mut db = NewsDb::new();
        let meta = FeedMeta::default();
        let opts = FetchOptions::default();
        let retry = RetryPolicy::default();
        let now = 1_000_000u128;

        // Trip: threshold 1, SSRF-blocked feed fails once -> breaker
        // trips, with ssrf_guard + circuit_breaker_tripped particles
        // linked under the ingest_feed operation.
        let mut state = FeedState::new("http://127.0.0.1/feed");
        let mut breaker = CircuitBreaker::new(1, 300_000);
        let mut limiter = DomainRateLimiter::default();
        let r = ingest_url_tracked_with_monitor(
            &mut db, "http://127.0.0.1/feed", &meta, &opts, &mut state,
            PollTier::Normal, &retry, &mut breaker, &mut limiter, now, &monitor,
        );
        assert!(!r.ok);
        assert!(breaker.is_open("127.0.0.1", now));

        // Gate: next poll of the same domain is refused by the open
        // breaker before any fetch attempt.
        let r = ingest_url_tracked_with_monitor(
            &mut db, "http://127.0.0.1/feed", &meta, &opts, &mut state,
            PollTier::Normal, &retry, &mut breaker, &mut limiter, now + 1000, &monitor,
        );
        assert!(!r.ok);
        assert_eq!(r.attempts, 0);
        assert!(r.error.as_deref().unwrap().contains("circuit open"));

        // Rate limit: 1/min limiter already spent for this domain.
        let mut state2 = FeedState::new("https://example.af/feed");
        let mut breaker2 = CircuitBreaker::default();
        let mut limiter2 = DomainRateLimiter::new(1);
        assert!(limiter2.try_acquire("example.af", now).is_ok());
        let r = ingest_url_tracked_with_monitor(
            &mut db, "https://example.af/feed", &meta, &opts, &mut state2,
            PollTier::Normal, &retry, &mut breaker2, &mut limiter2, now, &monitor,
        );
        assert!(!r.ok);
        assert_eq!(r.attempts, 0);

        let events = read_events(&path);
        let ssrf = find(&events, "ssrf_guard");
        assert_eq!(ssrf["cause"]["code"], "NEWS_SSRF_TARGET_BLOCKED");
        let tripped = find(&events, "circuit_breaker_tripped");
        assert_eq!(tripped["cause"]["code"], "NEWS_BREAKER_OPEN_BUSY");
        assert_eq!(tripped["details"]["breaker_threshold"], 1);
        assert_eq!(tripped["details"]["cooldown_ms"], 300_000);
        let gate = find(&events, "circuit_breaker");
        assert_eq!(gate["cause"]["code"], "NEWS_BREAKER_OPEN_BUSY");
        assert_eq!(gate["outcome"], "busy");
        assert!(gate["details"]["cooldown_remaining_ms"].as_i64().unwrap() > 0);
        assert!(gate["next_step"]["fa"].is_null() && gate["next_step"]["en"].as_str().is_some_and(|t| !t.is_empty()), "next step must be English-only");
        let limited = find(&events, "domain_rate_limit");
        assert_eq!(limited["cause"]["code"], "NEWS_DOMAIN_RATE_LIMITED");
        assert!(limited["details"]["wait_ms"].as_i64().unwrap() > 0);
        // Operation pairing + causality: ingest_feed start/error pairs,
        // particles carry the operation as parent.
        let starts: Vec<_> = events.iter()
            .filter(|e| e["operation"] == "ingest_feed" && e["phase"] == "start").collect();
        let errors: Vec<_> = events.iter()
            .filter(|e| e["operation"] == "ingest_feed" && e["phase"] == "error").collect();
        assert_eq!(starts.len(), 3, "{events:?}");
        assert_eq!(errors.len(), 3, "{events:?}");
        assert_eq!(errors[0]["cause"]["code"], "NEWS_SSRF_TARGET_BLOCKED");
        assert_eq!(errors[0]["details"]["health"], "QUARANTINED");
        let parent = starts[0]["correlation_id"].as_str().unwrap();
        assert_eq!(ssrf["parent_correlation_id"], parent);
        assert_eq!(tripped["parent_correlation_id"], parent);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn enrich_from_html_attaches_and_reclusters() {
        let body_a = "سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است. باشندگان محل از کمبود آب آشامیدنی و مواد غذایی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. اداره هواشناسی هشدار داده است که بارندگی در دو روز آینده ادامه خواهد یافت.";
        let xml = format!(
            "<rss xmlns:content=\"http://purl.org/rss/1.0/modules/content/\"><channel>             <item><title>سیلاب در هرات دوازده کشته برجا گذاشت</title><link>https://a.af/1</link>             <description>خلاصه</description><content:encoded><![CDATA[<p>{body_a}</p>]]></content:encoded></item>             <item><title>تلفات رویداد طبیعی غرب کشور افزایش یافت</title><link>https://b.af/2</link>             <description>خلاصه دوم</description></item></channel></rss>"
        );
        let mut db = NewsDb::new();
        let r = ingest_xml(&mut db, &xml, &FeedMeta::default());
        assert_eq!(r.inserted, 2, "{r:?}");
        assert!(db.articles[0].full_text.is_some(), "feed body kept at ingest");
        assert!(db.articles[1].full_text.is_none());
        let html = format!(
            "<html lang=\"fa\"><body><article><p>{}</p><p>{}</p></article></body></html>",
            "باشندگان محل از کمبود آب آشامیدنی و مواد غذایی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند.",
            "سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است."
        );
        let id = db.articles[1].id.clone();
        let outcome = enrich_from_html(
            &mut db,
            &id,
            &html,
            &crate::extract::ExtractOptions::default(),
        )
        .unwrap();
        assert_eq!(outcome.method, "dom-scoring");
        assert!(outcome.reclustered_to.is_some(), "{outcome:?}");
        assert_eq!(db.articles[0].cluster_id, db.articles[1].cluster_id);
        assert!(enrich_from_html(&mut db, "art_nope", &html, &Default::default()).is_err());
        assert!(enrich_from_html(&mut db, &id, "<html><body></body></html>", &Default::default()).is_err());
    }

    #[test]
    fn feed_health_adversarial_cases() {
        let now = 1_000_000_000u128;
        // NaN/inf jitter cannot panic; huge failure counts saturate.
        let _ = next_poll_delay(PollTier::Normal, 0, 5, true, f64::NAN);
        let _ = next_poll_delay(PollTier::Normal, 0, 5, true, f64::INFINITY);
        assert_eq!(health_score(usize::MAX, false, true), 0);
        // EMPTY feed: reachable but publishing nothing is not 100.
        let mut st = FeedState::new("https://e.af/empty");
        st.record_success(200, None, None, 0, None, PollTier::Normal, now, 0.5);
        assert_eq!(st.health, "EMPTY");
        assert!(st.health_score <= 60, "{}", st.health_score);
        // 304 does not resurrect EMPTY to HEALTHY.
        st.record_success(304, None, None, 0, None, PollTier::Normal, now + 1000, 0.5);
        assert_eq!(st.health, "EMPTY");
        // Retry-After bounds: zero floored, a year capped at 7 days.
        let mut st = FeedState::new("https://e.af/rl");
        st.record_failure("fetcher: http status 429 retry-after=0", PollTier::Normal, now, 0.5);
        assert_eq!(st.next_poll_ms, now + 60_000);
        st.record_failure("fetcher: http status 429 retry-after=31536000", PollTier::Normal, now, 0.5);
        assert_eq!(st.next_poll_ms, now + 7 * 24 * 3600 * 1000);
        // Uppercase SSRF wording still quarantines.
        let mut st = FeedState::new("https://e.af/ssrf");
        st.record_failure("Fetcher: SSRF target blocked", PollTier::Normal, now, 0.5);
        assert_eq!(st.health, "QUARANTINED");
        // Effective health decays with age; expired rate limit degrades.
        let mut st = FeedState::new("https://e.af/ok");
        st.record_success(200, None, None, 5, Some(now as i64), PollTier::Normal, now, 0.5);
        assert_eq!(st.effective_health(PollTier::Normal, now).0, "HEALTHY");
        let later = now + 73 * 3600 * 1000; // past Normal stale window (72h)
        let (health, score) = st.effective_health(PollTier::Normal, later);
        assert_eq!(health, "STALE");
        assert!(score <= 50);
        let mut st = FeedState::new("https://e.af/rl2");
        st.record_failure("fetcher: http status 429 retry-after=120", PollTier::Normal, now, 0.5);
        assert_eq!(st.effective_health(PollTier::Normal, now).0, "RATE_LIMITED");
        assert_eq!(st.effective_health(PollTier::Normal, now + 121_000).0, "DEGRADED");
        // Terminal states keep their verdict regardless of age.
        let mut st = FeedState::new("https://e.af/gone");
        st.record_failure("fetcher: http status 410", PollTier::Normal, now, 0.5);
        assert_eq!(st.effective_health(PollTier::Normal, later).0, "HTTP_ERROR");
    }

    #[test]
    fn feed_state_empty_streak_deferred_and_stale_by_newest() {
        let now = 1_800_000_000_000u128;
        let mut state = FeedState::new("https://e.af/feed");
        // Empty runs decay health; they are not failures.
        for i in 0..3 {
            state.record_success(200, None, None, 0, None, PollTier::Normal, now + i, 0.5);
        }
        assert_eq!(state.health, "EMPTY");
        assert_eq!(state.consecutive_empty, 3);
        assert!(state.health_score <= 40, "{}", state.health_score);
        assert_eq!(state.consecutive_failures, 0);
        // A gate deferral does not touch the failure streak.
        state.record_deferred("fetcher: circuit open", "DEGRADED", 60_000, now);
        assert_eq!(state.consecutive_failures, 0);
        assert_eq!(state.total_deferred, 1);
        assert_eq!(state.next_poll_ms, now + 60_000);
        // Fresh items reset the empty streak.
        state.record_success(
            200, None, None, 5, Some(now as i64), PollTier::Normal, now, 0.5,
        );
        assert_eq!(state.consecutive_empty, 0);
        assert_eq!(state.health, "HEALTHY");
        // 304s forever: newest published ages past the stale window,
        // so effective health goes STALE despite successful polls.
        let later = now + 4 * 24 * 3600 * 1000;
        state.record_success(304, None, None, 0, None, PollTier::Normal, later, 0.5);
        let (health, _) = state.effective_health(PollTier::Normal, later);
        assert_eq!(health, "STALE");
        assert!(state.success_rate().unwrap() > 0.9);
    }

    #[test]
    fn wave21_malformed_ingest_fails_and_store_path_persists() {
        let dir = std::env::temp_dir().join(format!(
            "unified-news-pipeline-{}-{}",
            std::process::id(),
            unified_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("news.jsonl");
        let meta = FeedMeta {
            source_name: "Wire".into(),
            feed_url: "https://e.af/feed.xml".into(),
            ..Default::default()
        };
        // Malformed XML: error, and nothing lands in the store.
        let err = ingest_xml_to_store_path(&path, "<rss><channel><item><title>broken", &meta)
            .unwrap_err();
        assert!(err.contains("malformed_feed"), "{err}");
        assert_eq!(NewsDb::open(&path).unwrap().len(), 0);
        // Valid feed: persisted and readable back (probe B1 path).
        let xml = "<rss><channel><item><title>Floods hit Herat city center</title>                   <link>https://e.af/1</link><description>Rescue under way</description>                   </item></channel></rss>";
        let detailed = ingest_xml_to_store_path(&path, xml, &meta).unwrap();
        assert_eq!(detailed.report.inserted, 1);
        assert_eq!(NewsDb::open(&path).unwrap().len(), 1);
        // Valid empty feed is ok, not an error.
        assert!(ingest_xml_to_store_path(&path, "<rss><channel></channel></rss>", &meta).is_ok());
        // Tracked health: malformed = PARSER_ERROR, not success.
        let mut state = FeedState::new("https://e.af/feed.xml");
        state.record_failure("malformed_feed: body is not a feed", PollTier::Normal, 1000, 0.5);
        assert_eq!(state.health, "PARSER_ERROR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn feed_body_warning_distinguishes_empty_from_malformed() {
        assert_eq!(
            feed_body_warning("<rss><channel></channel></rss>", 0).as_deref(),
            Some("empty_feed")
        );
        assert_eq!(
            feed_body_warning("<html><body>bot wall</body></html>", 0).as_deref(),
            Some("malformed_feed")
        );
        assert_eq!(feed_body_warning("<rss/>", 3), None);
    }

    #[test]
    fn wave13_feed_state_bounds_validators_errors_and_health() {
        let mut state = FeedState::new("https://e.af/feed");
        // CRLF-bearing and flood validators are never persisted.
        state.record_success(
            200,
            Some("\"abc\"\r\nInjected: x".into()),
            Some("x".repeat(5000)),
            3,
            None,
            PollTier::Normal,
            1_000_000,
            0.5,
        );
        assert_eq!(state.etag, None);
        assert_eq!(state.last_modified.as_ref().unwrap().chars().count(), 512);
        // A clean validator still stores and survives a 304.
        state.record_success(200, Some("\"v2\"".into()), None, 3, None,
            PollTier::Normal, 2_000_000, 0.5);
        state.record_success(304, None, None, 0, None,
            PollTier::Normal, 3_000_000, 0.5);
        assert_eq!(state.etag.as_deref(), Some("\"v2\""));
        // Publisher-influenced error text cannot forge report lines.
        state.record_failure("HTTP 500\nFAKE LOG LINE\r\nmore", PollTier::Normal, 4_000_000, 0.5);
        let err = state.last_error.clone().unwrap();
        assert!(!err.chars().any(|c| c.is_control()), "{err:?}");
        // Unknown deferred health labels do not persist.
        let mut state = FeedState::new("https://e.af/feed");
        state.record_deferred("circuit open", "WHATEVER\nX", 60_000, 1_000);
        assert_eq!(state.health, "DEGRADED");
        assert_eq!(state.consecutive_failures, 0);
    }

    #[test]
    fn wave16_autodiscovery_and_sitemap_ingest() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (ctype, body) = if path == "/feed.xml" {
                    ("application/rss+xml",
                     "<rss><channel><title>Fixture Wire</title>\
                      <item><title>Floods hit Herat city center</title>\
                      <link>https://e.af/story/1</link>\
                      <description>Rescue under way</description></item>\
                      </channel></rss>".to_string())
                } else {
                    ("text/html",
                     "<html><head><link rel=\"alternate\" \
                      type=\"application/rss+xml\" title=\"Fixture Wire\" \
                      href=\"/feed.xml\"></head><body>home</body></html>"
                        .to_string())
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        // Operator pasted the homepage as the feed URL.
        let home_url = format!("http://{addr}/");
        let opts = FetchOptions {
            allow_private: true,
            env_proxy: false,
            ..Default::default()
        };
        let meta = FeedMeta { feed_url: home_url.clone(), ..Default::default() };
        let mut db = NewsDb::new();
        let result = ingest_url(&mut db, &home_url, &meta, &opts);
        assert!(result.ok, "{result:?}");
        assert_eq!(result.report.inserted, 1);
        assert!(
            result.warning.as_deref()
                .map(|w| w.starts_with("feed_autodiscovered:"))
                .unwrap_or(false),
            "{result:?}"
        );
        assert_eq!(db.articles[0].source_name, "Fixture Wire");

        // Sitemap body ingests through the same pipeline path.
        let sitemap = "<urlset xmlns:news=\"http://www.google.com/schemas/sitemap-news/0.9\">\
            <url><loc>https://e.af/news/kabul-cricket-final-win</loc>\
            <news:news><news:publication_date>2026-12-21T06:30:00Z</news:publication_date>\
            <news:title>Cricket final won in Kabul stadium</news:title></news:news></url></urlset>";
        let meta = FeedMeta {
            source_name: "Sitemap Wire".into(),
            feed_url: "https://e.af/sitemap.xml".into(),
            ..Default::default()
        };
        let detailed = ingest_xml_detailed(&mut db, sitemap, &meta);
        assert_eq!(detailed.format, "sitemap");
        assert_eq!(detailed.report.inserted, 1);
        assert!(detailed.newest_published_ms.is_some());
    }

    #[test]
    fn wave17_tracked_autodiscovery_records_health() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept() else { break };
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let path = req.split_whitespace().nth(1).unwrap_or("/").to_string();
                let (ctype, body) = if path == "/feed.xml" {
                    ("application/rss+xml",
                     "<rss><channel><title>Fixture Wire</title>\
                      <item><title>Floods hit Herat city center</title>\
                      <link>https://e.af/story/1</link>\
                      <description>Rescue under way</description></item>\
                      </channel></rss>".to_string())
                } else {
                    ("text/html",
                     "<html><head><link rel=\"alternate\" \
                      type=\"application/rss+xml\" title=\"Fixture Wire\" \
                      href=\"/feed.xml\"></head><body>home</body></html>"
                        .to_string())
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\n\
                     Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let home_url = format!("http://{addr}/");
        let opts = FetchOptions { allow_private: true, env_proxy: false, ..Default::default() };
        let meta = FeedMeta { feed_url: home_url.clone(), ..Default::default() };
        let mut db = NewsDb::new();
        let mut state = FeedState::new(&home_url);
        let mut breaker = CircuitBreaker::new(3, 60_000);
        let mut limiter = DomainRateLimiter::new(30);
        let retry = RetryPolicy { max_attempts: 1, ..Default::default() };
        let result = ingest_url_tracked(
            &mut db, &home_url, &meta, &opts, &mut state, PollTier::Normal,
            &retry, &mut breaker, &mut limiter, 1_700_000_000_000,
        );
        assert!(result.ok, "{result:?}");
        assert_eq!(result.report.inserted, 1);
        assert!(result.warning.as_deref().is_some_and(|w| w.starts_with("feed_autodiscovered:")));
        assert_eq!(state.consecutive_failures, 0);
        assert_eq!(state.total_inserted, 1);
        assert!(result.next_poll_ms.is_some());
    }
}
