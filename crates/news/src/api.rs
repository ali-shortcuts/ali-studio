//! Public API handlers as pure functions over [`NewsDb`], matching the
//! afghanistan-news contract shapes (`contracts/openapi.yaml`):
//! `ArticlePage {items, nextCursor}`, error envelope
//! `{error:{code,message,requestId,details}}`, home payload, trending,
//! RSS snapshot, and the push-registration surface. A transport layer
//! (HTTP server in another crate) only has to map routes to these.

use crate::classify::{category_ref, province_ref, province_refs};
use crate::normalize::{format_rfc3339_ms, format_rfc822_ms, sha256_hex, stable_id};
use crate::normalize::title_similarity;
use crate::opml::FeedPack;
use crate::pipeline::{FeedState, PollTier};
use crate::store::{
    sort_newest, Article, ArticleInput, ArticlePatch, ArticleQuery, NewsDb, QuerySort,
    ReviewState,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub struct ApiError {
    pub status: u16,
    pub code: &'static str,
    pub message: String,
}

impl ApiError {
    pub fn invalid(message: impl Into<String>) -> Self {
        Self { status: 400, code: "INVALID_ARGUMENT", message: message.into() }
    }
    pub fn not_found(message: impl Into<String>) -> Self {
        Self { status: 404, code: "NOT_FOUND", message: message.into() }
    }
    pub fn conflict(message: impl Into<String>) -> Self {
        Self { status: 409, code: "CONFLICT", message: message.into() }
    }
    pub fn envelope(&self, request_id: &str) -> Value {
        json!({
            "error": {
                "code": self.code,
                "message": self.message,
                "requestId": request_id,
                "details": {}
            }
        })
    }
}


/// Record an API handler failure as one `api_<handler>` particle in
/// the unified bug monitor, then pass the result through unchanged.
/// Successes record nothing (these handlers are pure reads; the bug
/// file is for failures). The search query / push token are never in
/// the recorded detail — see `crate::monitor::classify_api_error`.
fn monitored<T>(
    monitor: Option<&unified_core::bug_monitor::BugMonitor>,
    operation: &'static str,
    result: Result<T, ApiError>,
) -> Result<T, ApiError> {
    if let Err(e) = &result {
        crate::monitor::record_api_failure(monitor, operation, e);
    }
    result
}

/// Product surface is English only. The fa/ps names in the classify
/// tables stay internal search aliases (a Persian query must still find
/// the story); they are never emitted as UI/display strings.
fn display_names(names: (&str, &str, &str)) -> Value {
    json!({ "en": names.0 })
}

/// Contract `Article` shape (openapi.yaml components).
pub fn article_json(db: &NewsDb, a: &Article) -> Value {
    let category = category_ref(a.primary_category()).map(|names| {
        json!({
            "id": a.primary_category(),
            "name": names.0,
            "displayNames": display_names(names),
        })
    });
    let province = a.province_id.as_deref().and_then(|id| {
        province_ref(id).map(|names| {
            json!({ "id": id, "name": names.0, "displayNames": display_names(names) })
        })
    });
    json!({
        "id": a.id,
        "title": a.title,
        "summary": if a.summary.is_empty() { Value::Null } else { json!(a.summary) },
        "feedContent": a.full_text,
        "extractionMethod": a.extraction_method,
        "fullTextWordCount": a.full_text_word_count,
        "imageUrl": a.image_url,
        "originalUrl": a.original_url,
        "publishedAt": a.published_ms.map(format_rfc3339_ms),
        "updatedAt": if a.updated_ms > 0 { json!(format_rfc3339_ms(a.updated_ms as i64)) } else { Value::Null },
        "discoveredAt": format_rfc3339_ms(a.discovered_ms as i64),
        "language": a.language,
        "isBreaking": a.is_breaking,
        "reviewState": a.review_state.as_str(),
        "version": a.version,
        "source": {
            "id": a.source_id,
            "name": a.source_name,
            "websiteUrl": Value::Null,
            "type": "UNKNOWN",
            "trustWeight": 3,
            "transparencyLabel": a.source_name,
            "enabled": true
        },
        "category": category,
        "province": province,
        "cluster": {
            "id": a.cluster_id,
            "coverageCount": db.cluster_coverage_public(&a.cluster_id),
            "sourceCount": db.cluster_source_count_public(&a.cluster_id)
        },
        "opportunity": a.opportunity.as_ref().map(|o| json!({
            "type": o.opportunity_type,
            "organization": o.organization,
            "location": o.location,
            "employmentType": o.employment_type,
            "referenceNumber": o.reference_number,
            "deadlineAt": o.deadline_ms.map(format_rfc3339_ms),
            // Judged at read time: the stored flag goes stale the
            // moment the deadline passes.
            "expired": o.deadline_ms.map(|d| d < unified_core::now_ms() as i64).unwrap_or(o.expired)
        }))
    })
}

fn validate_query(query: &ArticleQuery) -> Result<(), ApiError> {
    if let Some(c) = &query.category_id {
        if category_ref(c).is_none() {
            return Err(ApiError::invalid(format!("unknown category {c:?}")));
        }
    }
    if let Some(p) = &query.province_id {
        if province_ref(p).is_none() {
            return Err(ApiError::invalid(format!("unknown province {p:?}")));
        }
    }
    if let Some(l) = &query.language {
        if !["fa", "ps", "en"].contains(&l.as_str()) {
            return Err(ApiError::invalid(format!("unsupported language {l:?} (fa|ps|en)")));
        }
    }
    if let (Some(since), Some(until)) = (query.since_ms, query.until_ms) {
        if since > until {
            return Err(ApiError::invalid("since must be <= until"));
        }
    }
    Ok(())
}

fn page_json(db: &NewsDb, query: &ArticleQuery) -> Result<Value, ApiError> {
    // Public aliases/casing normalize to stored ids: `tenders` is
    // the push/home name for the `tender` category, `EN`/`en-US`
    // are the `en` language. Without this they 400 or match nothing.
    let mut normalized = query.clone();
    if let Some(c) = &normalized.category_id {
        normalized.category_id = Some(normalize_category_id(c));
    }
    if let Some(l) = &normalized.language {
        normalized.language = Some(
            crate::normalize::normalize_language_tag(l)
                .map(str::to_string)
                .unwrap_or_else(|| l.clone()),
        );
    }
    validate_query(&normalized)?;
    let page = db.query(&normalized).map_err(ApiError::invalid)?;
    Ok(json!({
        "items": page.items.iter().map(|a| article_json(db, a)).collect::<Vec<_>>(),
        "nextCursor": page.next_cursor
    }))
}

/// GET /v1/articles
pub fn list_articles(db: &NewsDb, query: &ArticleQuery) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_list_articles", list_articles_inner(db, query))
}

/// [`list_articles`] recording failures into an explicit bug monitor.
pub fn list_articles_with_monitor(
    db: &NewsDb, query: &ArticleQuery,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_list_articles", list_articles_inner(db, query))
}

fn list_articles_inner(db: &NewsDb, query: &ArticleQuery) -> Result<Value, ApiError> {
    page_json(db, query)
}

/// GET /v1/search?q=… (q required, min length 2 per contract)
pub fn search_articles(db: &NewsDb,
    q: &str,
    category: Option<&str>,
    language: Option<&str>,
    cursor: Option<String>,
    limit: usize) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_search_articles", search_articles_inner(db, q, category, language, cursor, limit))
}

/// [`search_articles`] recording failures into an explicit bug monitor.
pub fn search_articles_with_monitor(
    db: &NewsDb,
    q: &str,
    category: Option<&str>,
    language: Option<&str>,
    cursor: Option<String>,
    limit: usize,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_search_articles", search_articles_inner(db, q, category, language, cursor, limit))
}

fn search_articles_inner(
    db: &NewsDb,
    q: &str,
    category: Option<&str>,
    language: Option<&str>,
    cursor: Option<String>,
    limit: usize,
) -> Result<Value, ApiError> {
    if q.trim().chars().count() < 2 {
        return Err(ApiError::invalid("q is required (min length 2)"));
    }
    page_json(db, &ArticleQuery {
        search: Some(q.trim().to_string()),
        category_id: category.map(str::to_string),
        language: language.map(str::to_string),
        cursor,
        limit,
        ..Default::default()
    })
}

/// GET /v1/search?q=…&sort=relevance — token-AND, title-weighted.
pub fn search_articles_ranked(db: &NewsDb,
    q: &str,
    category: Option<&str>,
    language: Option<&str>,
    limit: usize) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_search_articles_ranked", search_articles_ranked_inner(db, q, category, language, limit))
}

/// [`search_articles_ranked`] recording failures into an explicit bug monitor.
pub fn search_articles_ranked_with_monitor(
    db: &NewsDb,
    q: &str,
    category: Option<&str>,
    language: Option<&str>,
    limit: usize,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_search_articles_ranked", search_articles_ranked_inner(db, q, category, language, limit))
}

fn search_articles_ranked_inner(
    db: &NewsDb,
    q: &str,
    category: Option<&str>,
    language: Option<&str>,
    limit: usize,
) -> Result<Value, ApiError> {
    if q.trim().chars().count() < 2 {
        return Err(ApiError::invalid("q is required (min length 2)"));
    }
    page_json(db, &ArticleQuery {
        search: Some(q.trim().to_string()),
        category_id: category.map(str::to_string),
        language: language.map(str::to_string),
        sort: QuerySort::Relevance,
        limit,
        ..Default::default()
    })
}

/// GET /v1/articles/{id}
pub fn get_article(db: &NewsDb, id: &str) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_get_article", get_article_inner(db, id))
}

/// [`get_article`] recording failures into an explicit bug monitor.
pub fn get_article_with_monitor(
    db: &NewsDb, id: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_get_article", get_article_inner(db, id))
}

fn get_article_inner(db: &NewsDb, id: &str) -> Result<Value, ApiError> {
    db.get(id)
        .filter(|a| a.is_public())
        .map(|a| article_json(db, a))
        .ok_or_else(|| ApiError::not_found(format!("article {id} not found")))
}

/// GET /v1/articles/{id}/related — cluster members first, then newest
/// same-category stories; never the article itself (contract).
pub fn related_articles(db: &NewsDb, id: &str, limit: usize) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_related_articles", related_articles_inner(db, id, limit))
}

/// [`related_articles`] recording failures into an explicit bug monitor.
pub fn related_articles_with_monitor(
    db: &NewsDb, id: &str, limit: usize,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_related_articles", related_articles_inner(db, id, limit))
}

fn related_articles_inner(db: &NewsDb, id: &str, limit: usize) -> Result<Value, ApiError> {
    let article = db
        .get(id)
        .filter(|a| a.is_public())
        .ok_or_else(|| ApiError::not_found(format!("article {id} not found")))?;
    let limit = if limit == 0 { 8 } else { limit.min(20) };
    // Scored, not just same-category-newest: cluster coverage first,
    // then shared categories/province/title tokens, recency tiebreak.
    let mut scored: Vec<(f64, &Article)> = db
        .articles
        .iter()
        .filter(|a| a.id != id && a.is_public())
        .filter_map(|a| {
            let mut score = 0.0;
            if a.cluster_id == article.cluster_id {
                score += 100.0;
            }
            let shared_cats = a.category_ids.iter().filter(|c| article.category_ids.contains(c)).count();
            score += shared_cats as f64 * 10.0;
            if a.province_id.is_some() && a.province_id == article.province_id {
                score += 15.0;
            }
            let (shared, containment, _) = crate::normalize::title_similarity(
                &article.normalized_title,
                &a.normalized_title,
            );
            if shared >= 2 {
                score += containment * 20.0;
            }
            if a.language == article.language {
                score += 2.0;
            }
            if score > 0.0 { Some((score, a)) } else { None }
        })
        .collect();
    scored.sort_by(|x, y| {
        y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| y.1.discovered_ms.cmp(&x.1.discovered_ms))
    });
    scored.truncate(limit);
    Ok(json!({
        "items": scored.iter().map(|(_, a)| article_json(db, a)).collect::<Vec<_>>()
    }))
}

/// GET /v1/clusters/{id}
pub fn cluster_articles(db: &NewsDb, cluster_id: &str) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_cluster_articles", cluster_articles_inner(db, cluster_id))
}

/// [`cluster_articles`] recording failures into an explicit bug monitor.
pub fn cluster_articles_with_monitor(
    db: &NewsDb, cluster_id: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_cluster_articles", cluster_articles_inner(db, cluster_id))
}

fn cluster_articles_inner(db: &NewsDb, cluster_id: &str) -> Result<Value, ApiError> {
    let items: Vec<&Article> = db
        .cluster_articles(cluster_id)
        .into_iter()
        .filter(|a| a.is_public())
        .collect();
    if items.is_empty() {
        return Err(ApiError::not_found(format!("cluster {cluster_id} not found")));
    }
    Ok(json!({
        "items": items.iter().map(|a| article_json(db, a)).collect::<Vec<_>>(),
        "nextCursor": Value::Null
    }))
}

/// GET /v1/categories
pub fn categories() -> Value {
    json!({
        "items": crate::classify::category_refs().iter().map(|(id, en, _fa, _ps)| json!({
            "id": id, "name": en,
            "displayNames": { "en": en }
        })).collect::<Vec<_>>()
    })
}

/// GET /v1/provinces — 34 provinces with recent story counts.
pub fn provinces(db: &NewsDb) -> Value {
    json!({
        "items": province_refs().iter().map(|(id, en, _fa, _ps)| {
            let mine: Vec<&Article> = db.articles.iter()
                .filter(|a| a.is_public() && a.province_id.as_deref() == Some(id)).collect();
            let newest = mine.iter().map(|a| a.discovered_ms).max();
            json!({
                "id": id, "name": en,
                "displayNames": { "en": en },
                "recentStoryCount": mine.len(),
                "newestAt": newest.map(|ms| format_rfc3339_ms(ms as i64))
            })
        }).collect::<Vec<_>>()
    })
}

/// GET /v1/provinces/{id}/articles
pub fn province_articles(db: &NewsDb,
    province_id: &str,
    cursor: Option<String>,
    limit: usize) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_province_articles", province_articles_inner(db, province_id, cursor, limit))
}

/// [`province_articles`] recording failures into an explicit bug monitor.
pub fn province_articles_with_monitor(
    db: &NewsDb,
    province_id: &str,
    cursor: Option<String>,
    limit: usize,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_province_articles", province_articles_inner(db, province_id, cursor, limit))
}

fn province_articles_inner(
    db: &NewsDb,
    province_id: &str,
    cursor: Option<String>,
    limit: usize,
) -> Result<Value, ApiError> {
    if province_ref(province_id).is_none() {
        return Err(ApiError::not_found(format!("province {province_id} not found")));
    }
    page_json(db, &ArticleQuery {
        province_id: Some(province_id.to_string()),
        cursor,
        limit,
        ..Default::default()
    })
}

/// GET /v1/sources
pub fn sources(db: &NewsDb) -> Value {
    json!({
        "items": public_sources(db).iter().map(|(id, name, _count)| json!({
            "id": id, "name": name, "websiteUrl": Value::Null,
            "type": "UNKNOWN", "trustWeight": 3,
            "transparencyLabel": name, "enabled": true
        })).collect::<Vec<_>>(),
        "nextCursor": Value::Null
    })
}

/// Sources with at least one public article (hidden/pending-only
/// sources never appear publicly), with public article counts.
fn public_sources(db: &NewsDb) -> Vec<(String, String, usize)> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for a in db.articles.iter().filter(|a| a.is_public()) {
        if seen.insert(a.source_id.clone()) {
            let count = db
                .articles
                .iter()
                .filter(|x| x.is_public() && x.source_id == a.source_id)
                .count();
            out.push((a.source_id.clone(), a.source_name.clone(), count));
        }
    }
    out
}

fn take_json(db: &NewsDb, mut items: Vec<&Article>, max: usize) -> Value {
    sort_newest(&mut items);
    items.truncate(max);
    json!(items.iter().map(|a| article_json(db, a)).collect::<Vec<_>>())
}

/// Non-editorial categories (Go `nonEditorialCategories`): instrument
/// readings / reference tables never drive a curated digest alone.
const NON_EDITORIAL: &[&str] = &[
    "science",
    "science-space-climate",
    "science-climate-disasters-expanded",
    "reference",
];

fn digest_eligible(a: &Article) -> bool {
    // Dropped only when its whole category set is non-editorial; a
    // real disaster story also tagged science stays (Go digest rule).
    a.category_ids.is_empty()
        || a.category_ids.iter().any(|c| !NON_EDITORIAL.contains(&c.as_str()))
}

/// Source diversity (Go `ApplySourceDiversity`, max 1 consecutive):
/// reorder so no two adjacent cards share a source when an
/// alternative exists; relative order otherwise preserved.
pub fn apply_source_diversity<'a>(items: Vec<&'a Article>) -> Vec<&'a Article> {
    if items.len() < 3 {
        return items;
    }
    let mut pending = items;
    let mut out: Vec<&Article> = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let last_source = out.last().map(|a| a.source_id.as_str());
        let picked = pending
            .iter()
            .position(|a| Some(a.source_id.as_str()) != last_source)
            .unwrap_or(0);
        out.push(pending.remove(picked));
    }
    out
}

/// Public category alias -> stored category id (`tenders` is the
/// home/push name; the stored category is `tender`).
pub fn normalize_category_id(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "tenders" => "tender".into(),
        "job" => "jobs".into(),
        other => other.to_string(),
    }
}

/// Opportunity still open at `now_ms` (no deadline = open; a passed
/// deadline = expired regardless of the stored flag).
pub fn opportunity_open(a: &Article, now_ms: u128) -> bool {
    a.opportunity
        .as_ref()
        .is_none_or(|o| o.deadline_ms.is_none_or(|d| d >= now_ms as i64))
}

fn is_job_article(a: &Article) -> bool {
    let opp_type = a.opportunity.as_ref().map(|o| o.opportunity_type.as_str());
    // A tender filed under a jobs feed is a tender, not a job.
    opp_type != Some("TENDER")
        && (a.category_ids.iter().any(|c| c == "jobs")
            || matches!(opp_type, Some("JOB" | "INTERNSHIP" | "SCHOLARSHIP")))
}

fn is_tender_article(a: &Article) -> bool {
    let opp_type = a.opportunity.as_ref().map(|o| o.opportunity_type.as_str());
    // Mirror of is_job_article: a job filed under a tender feed is
    // a job, not both. The explicit opportunity type wins over
    // the category in both directions, so nothing double-lists.
    opp_type == Some("TENDER")
        || (a.category_ids.iter().any(|c| c == "tender")
            && !matches!(opp_type, Some("JOB" | "INTERNSHIP" | "SCHOLARSHIP")))
}

/// GET /v1/opportunities?kind=jobs|tenders|all — open (unexpired)
/// jobs/tenders only, newest first. Expired postings are never
/// presented as applyable; the count is the real stored count, so
/// an empty section honestly means no open postings were ingested.
pub fn opportunities(
    db: &NewsDb,
    kind: Option<&str>,
    language: Option<&str>,
    limit: usize,
) -> Result<Value, ApiError> {
    let kind = kind.unwrap_or("all").trim().to_ascii_lowercase();
    if !matches!(kind.as_str(), "jobs" | "job" | "tenders" | "tender" | "all") {
        return Err(ApiError::invalid(format!("unknown opportunities kind {kind:?} (jobs|tenders|all)")));
    }
    let language = match language {
        Some(l) => Some(
            crate::normalize::normalize_language_tag(l)
                .ok_or_else(|| ApiError::invalid(format!("unsupported language {l:?} (fa|ps|en)")))?,
        ),
        None => None,
    };
    let now_ms = unified_core::now_ms();
    let limit = if limit == 0 { 30 } else { limit.min(100) };
    let mut items: Vec<&Article> = db
        .articles
        .iter()
        .filter(|a| a.is_public_at(now_ms) && opportunity_open(a, now_ms))
        .filter(|a| language.is_none_or(|l| a.language == l))
        .filter(|a| match kind.as_str() {
            "jobs" | "job" => is_job_article(a),
            "tenders" | "tender" => is_tender_article(a),
            _ => is_job_article(a) || is_tender_article(a),
        })
        .collect();
    sort_newest(&mut items);
    let total = items.len();
    items.truncate(limit);
    Ok(json!({
        "kind": if kind == "job" { "jobs" } else if kind == "tender" { "tenders" } else { kind.as_str() },
        "total": total,
        "items": items.iter().map(|a| article_json(db, a)).collect::<Vec<_>>(),
    }))
}

/// GET /v1/home — preassembled payload (contract section sizes).
pub fn home(db: &NewsDb, province_id: Option<&str>, language: Option<&str>) -> Value {
    home_with_topics(db, province_id, language, &[])
}

/// [`home`] with personal topic sections (Go `HomePayload` topics):
/// one digest section per requested category with content, source
/// diversity applied, expired opportunities dropped from jobs.
pub fn home_with_topics(
    db: &NewsDb,
    province_id: Option<&str>,
    language: Option<&str>,
    topics: &[String],
) -> Value {
    let now_ms = unified_core::now_ms();
    let language = language.and_then(crate::normalize::normalize_language_tag);
    let in_lang = |a: &Article| language.map(|l| a.language == l).unwrap_or(true);
    let pick = |pred: &dyn Fn(&Article) -> bool| -> Vec<&Article> {
        db.articles.iter().filter(|a| a.is_public() && in_lang(a) && pred(a)).collect()
    };
    let has_cat = |a: &Article, cat: &str| a.category_ids.iter().any(|c| c == cat);
    // Curated digest section: digest-eligible, newest first, source
    // diversity, then trim to display size (Go section()).
    let section = |mut items: Vec<&Article>, max: usize| -> Value {
        items.retain(|a| digest_eligible(a));
        sort_newest(&mut items);
        items.truncate(max.saturating_mul(6).min(60));
        let mut diverse = apply_source_diversity(items);
        diverse.truncate(max);
        json!(diverse.iter().map(|a| article_json(db, a)).collect::<Vec<_>>())
    };
    let province_norm = province_id.map(|p| p.trim().to_ascii_lowercase());
    let followed: Vec<&Article> = match province_norm.as_deref() {
        Some(p) => pick(&|a| a.province_id.as_deref() == Some(p)),
        None => Vec::new(),
    };
    let personalized: Vec<Value> = topics
        .iter()
        .take(8)
        .filter(|t| !t.trim().is_empty())
        .filter_map(|topic| {
            // Public aliases/casing (tenders -> tender, EN-style
            // casing) normalize like every other category input;
            // the raw topic matched no stored category before.
            let topic = &normalize_category_id(topic);
            let items = pick(&|a| has_cat(a, topic));
            if items.iter().all(|a| !digest_eligible(a)) {
                return None;
            }
            let title = topic
                .split('-')
                .map(|w| {
                    let mut chars = w.chars();
                    match chars.next() {
                        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                        None => String::new(),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ");
            Some(json!({ "key": topic, "title": title, "articles": section(items, 5) }))
        })
        .collect();
    json!({
        "generatedAt": format_rfc3339_ms(now_ms as i64),
        "breaking": section(pick(&|a| a.is_breaking), 3),
        "topStories": ({
            let mut all: Vec<&Article> = pick(&|_| true)
                .into_iter().filter(|a| digest_eligible(a)).collect();
            all.sort_by(|a, b| b.featured.cmp(&a.featured)
                .then(b.is_breaking.cmp(&a.is_breaking))
                .then(b.discovered_ms.cmp(&a.discovered_ms)));
            all.truncate(30);
            let mut diverse = apply_source_diversity(all);
            diverse.truncate(5);
            json!(diverse.iter().map(|a| article_json(db, a)).collect::<Vec<_>>())
        }),
        "latestAfghanistan": take_json(db, pick(&|a| {
            a.province_id.is_some() || has_cat(a, "afghanistan") || has_cat(a, "provincial")
        }), 8),
        "followedProvincePreview": take_json(db, followed, 5),
        "followedProvinceName": province_norm.as_deref().and_then(province_ref).map(|n| n.0),
        "economy": section(pick(&|a| has_cat(a, "economy")), 5),
        // Jobs/tenders never show expired opportunities when a
        // deadline is known (Go HomePayload jobs filter); tenders
        // are their own section, not folded into jobs.
        "jobs": section(pick(&|a| is_job_article(a) && opportunity_open(a, now_ms)), 5),
        "tenders": section(pick(&|a| is_tender_article(a) && opportunity_open(a, now_ms)), 5),
        "world": section(pick(&|a| has_cat(a, "world")), 5),
        "personalizedSections": personalized
    })
}

/// GET /v1/trending?window=&limit= — clusters ranked by distinct
/// publishers inside the window (contract).
pub fn trending(db: &NewsDb, window_hours: u32, limit: usize, now_ms: u128) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_trending", trending_inner(db, window_hours, limit, now_ms))
}

/// [`trending`] recording failures into an explicit bug monitor.
pub fn trending_with_monitor(
    db: &NewsDb, window_hours: u32, limit: usize, now_ms: u128,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_trending", trending_inner(db, window_hours, limit, now_ms))
}

fn trending_inner(db: &NewsDb, window_hours: u32, limit: usize, now_ms: u128) -> Result<Value, ApiError> {
    if window_hours == 0 || window_hours > 168 {
        return Err(ApiError::invalid("window must be 1..=168 hours"));
    }
    let limit = if limit == 0 { 20 } else { limit.min(50) };
    let since = now_ms.saturating_sub(window_hours as u128 * 3600 * 1000);
    let mut clusters: HashMap<&str, Vec<&Article>> = HashMap::new();
    // Embargo judged at the caller's now, not the wall clock, so
    // a scheduled story cannot leak into trending early (wave 12).
    for a in db
        .articles
        .iter()
        .filter(|a| a.is_public_at(now_ms) && a.discovered_ms >= since)
    {
        clusters.entry(a.cluster_id.as_str()).or_default().push(a);
    }
    let mut rows: Vec<Value> = clusters
        .iter()
        .map(|(cluster_id, items)| {
            let sources: HashSet<&str> = items.iter().map(|a| a.source_id.as_str()).collect();
            let newest = items.iter().max_by_key(|a| a.discovered_ms).unwrap();
            // Recency-decayed score: distinct publishers dominate, a
            // story still being covered now outranks a stale pile-up.
            let age_hours = (now_ms.saturating_sub(newest.discovered_ms)) as f64 / 3_600_000.0;
            let score = (sources.len() as f64 * 10.0 + items.len() as f64)
                / (1.0 + age_hours / 6.0);
            (sources.len(), items.len(), json!({
                "clusterId": cluster_id,
                "title": newest.title,
                "articleCount": items.len(),
                "sourceCount": sources.len(),
                "score": (score * 100.0).round() / 100.0,
                "lastSeenAt": format_rfc3339_ms(newest.discovered_ms as i64)
            }))
        })
        .collect::<Vec<_>>()
        .into_iter()
        .map(|(_, _, v)| v)
        .collect();
    rows.sort_by(|a, b| {
        b["score"].as_f64().partial_cmp(&a["score"].as_f64()).unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b["sourceCount"].as_u64().cmp(&a["sourceCount"].as_u64()))
    });
    rows.truncate(limit);
    Ok(json!({ "windowHours": window_hours, "items": rows }))
}

fn xml_escape(s: &str) -> String {
    // Strip characters XML 1.0 forbids outright (a feed title with
    // a stray \x01 previously produced an unparseable document),
    // then escape the markup characters. Persian/Pashto text is
    // data and passes through untouched.
    let clean: String = s
        .chars()
        .filter(|c| {
            matches!(c, '\t' | '\n' | '\r')
                || ('\u{20}'..='\u{d7ff}').contains(c)
                || ('\u{e000}'..='\u{fffd}').contains(c)
                || *c >= '\u{10000}'
        })
        .collect();
    clean
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// GET /v1/rss.xml — bounded newest-first RSS 2.0 snapshot (max 50).
pub fn rss_xml(db: &NewsDb, query: &ArticleQuery) -> Result<String, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_rss_xml", rss_xml_inner(db, query))
}

/// [`rss_xml`] recording failures into an explicit bug monitor.
pub fn rss_xml_with_monitor(
    db: &NewsDb, query: &ArticleQuery,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<String, ApiError> {
    monitored(Some(monitor), "api_rss_xml", rss_xml_inner(db, query))
}

fn rss_xml_inner(db: &NewsDb, query: &ArticleQuery) -> Result<String, ApiError> {
    let mut q = query.clone();
    q.limit = 50;
    q.cursor = None;
    let page = db.query(&q).map_err(ApiError::invalid)?;
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<rss version=\"2.0\"><channel>\
         <title>Afghanistan News</title><link>https://api.afghanistan.news</link>\
         <description>Latest articles</description>",
    );
    for a in page.items {
        out.push_str(&format!(
            "<item><title>{}</title><link>{}</link>\
             <guid isPermaLink=\"false\">{}</guid>\
             <description>{}</description><pubDate>{}</pubDate></item>",
            xml_escape(&a.title),
            xml_escape(&a.original_url),
            xml_escape(&a.id),
            xml_escape(&a.summary),
            // RSS 2.0 pubDate is RFC 822, not RFC 3339 (wave 12).
            format_rfc822_ms(a.published_ms.unwrap_or(a.discovered_ms as i64)),
        ));
    }
    out.push_str("</channel></rss>");
    Ok(out)
}


/// GET /v1/sources/{id}
pub fn source_by_id(db: &NewsDb, source_id: &str) -> Result<Value, ApiError> {
    monitored(crate::monitor::default_monitor().as_ref(), "api_source_by_id", source_by_id_inner(db, source_id))
}

/// [`source_by_id`] recording failures into an explicit bug monitor.
pub fn source_by_id_with_monitor(
    db: &NewsDb, source_id: &str,
    monitor: &unified_core::bug_monitor::BugMonitor,
) -> Result<Value, ApiError> {
    monitored(Some(monitor), "api_source_by_id", source_by_id_inner(db, source_id))
}

fn source_by_id_inner(db: &NewsDb, source_id: &str) -> Result<Value, ApiError> {
    public_sources(db)
        .into_iter()
        .find(|(id, _, _)| id == source_id)
        .map(|(id, name, count)| json!({
            "id": id, "name": name, "websiteUrl": Value::Null,
            "type": "UNKNOWN", "trustWeight": 3,
            "transparencyLabel": name, "enabled": true,
            "articleCount": count
        }))
        .ok_or_else(|| ApiError::not_found(format!("source {source_id} not found")))
}

/// GET /v1/feed-pack/version
pub fn feed_pack_version(version: Option<&str>, feed_count: usize) -> Value {
    json!({ "version": version, "feedCount": feed_count })
}

/// GET /v1/notifications?since=&limit= — breaking inbox: flagged
/// stories discovered after `since_ms`, newest first, deduplicated
/// per cluster (one notification per story, best representative).
pub fn notifications(db: &NewsDb, since_ms: u128, limit: usize) -> Value {
    let limit = if limit == 0 { 20 } else { limit.min(50) };
    let mut seen_clusters: HashSet<&str> = HashSet::new();
    let mut items: Vec<&Article> = db
        .articles
        .iter()
        .filter(|a| a.is_breaking && a.is_public() && a.discovered_ms > since_ms)
        .collect();
    sort_newest(&mut items);
    items.retain(|a| seen_clusters.insert(a.cluster_id.as_str()));
    items.truncate(limit);
    json!({
        "items": items.iter().map(|a| json!({
            "articleId": a.id,
            "clusterId": a.cluster_id,
            "title": a.title,
            "provinceId": a.province_id,
            "language": a.language,
            "breakingScore": a.breaking_score,
            "discoveredAt": format_rfc3339_ms(a.discovered_ms as i64)
        })).collect::<Vec<_>>()
    })
}

/// Editorial dashboard counts (admin dashboard equivalent, pure).
pub fn editorial_stats(db: &NewsDb) -> Value {
    let stats = db.stats();
    json!({
        "total": stats.total,
        "clusters": stats.clusters,
        "sources": stats.sources,
        "breaking": stats.breaking,
        "hidden": stats.hidden,
        "featured": stats.featured,
        "opportunities": stats.opportunities,
        "withFullText": stats.with_full_text,
        "published": stats.published,
        "pendingReview": stats.pending_review,
        "rejected": stats.rejected,
        "archived": stats.archived,
        "byLanguage": stats.by_language,
        "byCategory": stats.by_category,
        "byProvince": stats.by_province
    })
}

/// Strong ETag for a JSON page body (Go httpapi caching): quoted
/// SHA-256 prefix; transport compares If-None-Match and answers 304.
pub fn etag_for(body: &Value) -> String {
    format!("\"{}\"", &sha256_hex(body.to_string().as_bytes())[..32])
}

pub fn if_none_match_matches(header: Option<&str>, etag: &str) -> bool {
    match header {
        None => false,
        Some(raw) => raw.split(',').any(|candidate| {
            let candidate = candidate.trim().trim_start_matches("W/");
            candidate == "*" || candidate == etag
        }),
    }
}

/// [`server_config`] with the real open jobs/tenders counts from
/// the store, so `features.jobs/tenders: true` (the capability)
/// is never read as "postings exist" when none were ingested.
pub fn server_config_for(db: &NewsDb, feed_pack_version: Option<&str>) -> Value {
    let now_ms = unified_core::now_ms();
    let count = |pred: &dyn Fn(&Article) -> bool| {
        db.articles
            .iter()
            .filter(|a| a.is_public_at(now_ms) && opportunity_open(a, now_ms) && pred(a))
            .count()
    };
    let mut config = server_config(feed_pack_version);
    config["counts"] = json!({
        "articles": db.articles.iter().filter(|a| a.is_public_at(now_ms)).count(),
        "jobs": count(&is_job_article),
        "tenders": count(&is_tender_article),
    });
    config
}

/// GET /v1/config shape.
pub fn server_config(feed_pack_version: Option<&str>) -> Value {
    json!({
        "apiVersion": 1,
        "feedPackVersion": feed_pack_version,
        "features": {
            "push": true, "jobs": true, "tenders": true,
            "storyClusters": true, "offlineDownload": true, "search": true
        },
        "android": { "minimumSupportedVersionCode": 1, "latestVersionCode": 1 }
    })
}

// ---------------------------------------------------------------------------
// Push registration (contract PushRegisterRequest) + FCM message shape.
// Sending itself needs FCM credentials/Android — out of scope here; the
// registry and the exact message payload are the portable parts.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushRegisterRequest {
    pub token: String,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default, rename = "appVersion")]
    pub app_version: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub topics: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PushRegistration {
    pub id: String,
    /// SHA-256 of the device token; the raw token is never stored here.
    pub token_hash: String,
    pub platform: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    pub topics: Vec<String>,
    pub active: bool,
    pub created_ms: u128,
    pub updated_ms: u128,
}

const PUSH_PLATFORMS: &[&str] = &["ANDROID", "IOS", "WEB_PREVIEW"];

/// Normalize one push topic to its stored form, or `None` when it
/// is not a topic anyone can ever publish to. The catalogue is:
/// `breaking`, every category id (`economy`, `jobs`, …; `tender`
/// normalizes to the catalogue name `tenders`), and
/// `province-{id}` for a real province. Anything else (the wave-21
/// probe's `bogus-topic-xyz`) is refused at subscribe time instead
/// of being stored as a subscription that silently never matches.
pub fn normalize_push_topic(raw: &str) -> Option<String> {
    let t = raw.trim().to_ascii_lowercase();
    if t.is_empty() || t.len() > 64 {
        return None;
    }
    if t == "tender" {
        return Some("tenders".into());
    }
    if t == "tenders" || category_ref(&t).is_some() {
        return Some(t);
    }
    if let Some(province) = t.strip_prefix("province-") {
        if province_ref(province).is_some() {
            return Some(t);
        }
    }
    None
}

/// Validate a subscribe-time topic list strictly: every topic must
/// be in the catalogue ([`normalize_push_topic`]), duplicates
/// collapse, at most 32 are kept, and an empty list defaults to
/// `breaking` (the documented default).
pub fn validate_push_topics(topics: &[String]) -> Result<Vec<String>, String> {
    if topics.len() > 256 {
        return Err("too many topics (max 256)".into());
    }
    let mut out: Vec<String> = Vec::new();
    for topic in topics {
        let Some(normalized) = normalize_push_topic(topic) else {
            let shown: String = topic.trim().chars().take(64).collect();
            return Err(format!(
                "unknown push topic {shown:?} (breaking, a category id, jobs, tenders, or province-{{id}})"
            ));
        };
        if !out.contains(&normalized) && out.len() < 32 {
            out.push(normalized);
        }
    }
    if out.is_empty() {
        out.push("breaking".into());
    }
    Ok(out)
}

/// Lenient form for persisted rows and internal message shaping:
/// invalid topics are dropped (a registry written before topic
/// validation must load, minus its bogus topics, not brick).
pub(crate) fn sanitize_topics(topics: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for topic in topics.iter().take(256) {
        if out.len() >= 32 {
            break;
        }
        if let Some(normalized) = normalize_push_topic(topic) {
            if !out.contains(&normalized) {
                out.push(normalized);
            }
        }
    }
    if out.is_empty() {
        out.push("breaking".into());
    }
    out
}

#[derive(Debug, Default)]
pub struct PushRegistry {
    registrations: Vec<PushRegistration>,
}

impl PushRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.registrations.iter().filter(|r| r.active).count()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// POST /v1/push/register. Idempotent per token: re-registering
    /// updates topics/platform and returns the same registrationId.
    pub fn register(&mut self, req: &PushRegisterRequest, now_ms: u128) -> Result<Value, ApiError> {
        monitored(
            crate::monitor::default_monitor().as_ref(),
            "api_push_register",
            self.register_inner(req, now_ms),
        )
    }

    /// [`PushRegistry::register`] recording failures into an explicit
    /// bug monitor. The device token is never recorded.
    pub fn register_with_monitor(
        &mut self,
        req: &PushRegisterRequest,
        now_ms: u128,
        monitor: &unified_core::bug_monitor::BugMonitor,
    ) -> Result<Value, ApiError> {
        monitored(Some(monitor), "api_push_register", self.register_inner(req, now_ms))
    }

    fn register_inner(&mut self, req: &PushRegisterRequest, now_ms: u128) -> Result<Value, ApiError> {
        let token = req.token.trim();
        if token.len() < 8 || token.len() > 4096 {
            return Err(ApiError::invalid("token is required"));
        }
        // Stored metadata is bounded too (wave 12).
        for (field, value) in [
            ("appVersion", &req.app_version),
            ("language", &req.language),
        ] {
            if value.as_deref().is_some_and(|v| v.chars().count() > 64) {
                return Err(ApiError::invalid(format!("{field} is too long")));
            }
        }
        let platform = req.platform.as_deref().unwrap_or("ANDROID").to_uppercase();
        if !PUSH_PLATFORMS.contains(&platform.as_str()) {
            return Err(ApiError::invalid(format!("unsupported platform {platform:?}")));
        }
        let topics = validate_push_topics(&req.topics).map_err(ApiError::invalid)?;
        let language = match &req.language {
            Some(l) if !l.trim().is_empty() => Some(
                crate::normalize::normalize_language_tag(l)
                    .map(str::to_string)
                    .ok_or_else(|| {
                        ApiError::invalid(format!("unsupported language {l:?} (fa|ps|en)"))
                    })?,
            ),
            _ => None,
        };
        let token_hash = sha256_hex(token.as_bytes());
        let id = stable_id("push", &token_hash);
        if let Some(existing) = self.registrations.iter_mut().find(|r| r.id == id) {
            existing.platform = platform;
            existing.app_version = req.app_version.clone();
            existing.language = language;
            existing.topics = topics.clone();
            existing.active = true;
            existing.updated_ms = now_ms;
        } else {
            if self.registrations.len() >= 100_000 {
                return Err(ApiError::invalid("push registry is full"));
            }
            self.registrations.push(PushRegistration {
                id: id.clone(),
                token_hash,
                platform,
                app_version: req.app_version.clone(),
                language,
                topics: topics.clone(),
                active: true,
                created_ms: now_ms,
                updated_ms: now_ms,
            });
        }
        Ok(json!({ "registrationId": id, "topics": topics }))
    }

    /// DELETE /v1/push/registrations/{registrationId} -> 204 semantics.
    pub fn unregister(&mut self, registration_id: &str) -> bool {
        match self.registrations.iter_mut().find(|r| r.id == registration_id) {
            Some(r) if r.active => {
                r.active = false;
                true
            }
            _ => false,
        }
    }

    /// Active audience size for a topic (breaking-gate input).
    pub fn audience(&self, topic: &str) -> usize {
        // Topics are stored lowercase; judge the query the same way
        // so audience("Breaking") is not silently zero (wave 12).
        let topic = normalize_push_topic(topic)
            .unwrap_or_else(|| topic.trim().to_ascii_lowercase());
        self.registrations
            .iter()
            .filter(|r| r.active && r.topics.iter().any(|t| *t == topic))
            .count()
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(&self.registrations).map_err(|e| e.to_string())
    }

    pub fn from_json(json: &str) -> Result<PushRegistry, String> {
        if json.len() > 64 * 1024 * 1024 {
            return Err("push registry JSON is too large".into());
        }
        let mut registrations: Vec<PushRegistration> =
            serde_json::from_str(json).map_err(|e| e.to_string())?;
        if registrations.len() > 100_000 {
            return Err("push registry has too many registrations".into());
        }
        // A hand-edited/corrupt registry fails closed: duplicate
        // ids, unknown platforms and unbounded topics are refused,
        // topics re-sanitized to the stored form.
        let mut seen = HashSet::new();
        for reg in &mut registrations {
            if reg.id.is_empty() || !seen.insert(reg.id.clone()) {
                return Err("push registry has a duplicate registration id".into());
            }
            if !PUSH_PLATFORMS.contains(&reg.platform.as_str()) {
                return Err("push registry has an unknown platform".into());
            }
            reg.topics = sanitize_topics(&reg.topics);
        }
        Ok(PushRegistry { registrations })
    }

    /// Load from `path` (missing file = empty registry).
    pub fn load_from_path(path: &std::path::Path) -> Result<PushRegistry, String> {
        match crate::persist::read_locked(path)? {
            Some(raw) => PushRegistry::from_json(&raw),
            None => Ok(PushRegistry::new()),
        }
    }

    /// Persist atomically under the file lock (unique temp +
    /// fsync + rename; see [`crate::persist`]).
    pub fn save_to_path(&self, path: &std::path::Path) -> Result<(), String> {
        crate::persist::atomic_write(path, self.to_json()?.as_bytes())
    }

    /// Register and persist as one locked transaction: the lock is
    /// held across load-modify-save, so concurrent registrations
    /// (threads or processes) cannot lose each other's updates.
    /// Returns the registration view; `self` is replaced with the
    /// persisted state.
    pub fn register_persisted(
        &mut self,
        path: &std::path::Path,
        req: &PushRegisterRequest,
        now_ms: u128,
    ) -> Result<Value, ApiError> {
        let _lock = crate::persist::FileLock::acquire(path)
            .map_err(|e| ApiError { status: 500, code: "PERSIST_FAILED", message: e })?;
        let mut registry = match crate::persist::read_unlocked(path)
            .map_err(|e| ApiError { status: 500, code: "PERSIST_FAILED", message: e })?
        {
            Some(raw) => PushRegistry::from_json(&raw)
                .map_err(|e| ApiError { status: 500, code: "PERSIST_FAILED", message: e })?,
            None => PushRegistry::new(),
        };
        let view = registry.register(req, now_ms)?;
        crate::persist::atomic_write_locked(path, registry.to_json().map_err(|e| ApiError {
            status: 500, code: "PERSIST_FAILED", message: e,
        })?.as_bytes())
        .map_err(|e| ApiError { status: 500, code: "PERSIST_FAILED", message: e })?;
        *self = registry;
        Ok(view)
    }

    /// Unregister and persist as one locked transaction.
    pub fn unregister_persisted(
        &mut self,
        path: &std::path::Path,
        registration_id: &str,
    ) -> Result<bool, String> {
        let _lock = crate::persist::FileLock::acquire(path)?;
        let mut registry = match crate::persist::read_unlocked(path)? {
            Some(raw) => PushRegistry::from_json(&raw)?,
            None => PushRegistry::new(),
        };
        let removed = registry.unregister(registration_id);
        if removed {
            crate::persist::atomic_write_locked(path, registry.to_json()?.as_bytes())?;
        }
        *self = registry;
        Ok(removed)
    }
}

/// FCM HTTP v1 message body, same shape the Go `push.FCMSender` builds
/// (`message.topic/data/android/notification`). Actually sending needs
/// a Google service account — deliberately not faked here.
pub fn fcm_message(topic: &str, title: &str, body: &str, article_id: &str) -> Value {
    // FCM rejects the whole message for an invalid topic or an
    // oversized payload; sanitize/cap here so one bad article
    // cannot silently kill its own breaking notification.
    let topic = sanitize_topics(&[topic.to_string()])
        .into_iter()
        .next()
        .unwrap_or_else(|| "breaking".to_string());
    let title: String = title.chars().take(200).collect();
    let body: String = body.chars().take(1000).collect();
    json!({
        "message": {
            "topic": topic,
            "data": { "articleId": article_id, "topic": topic },
            "android": { "priority": "high" },
            "notification": { "title": title, "body": body }
        }
    })
}

/// Topic for a breaking article (Go `pushTopicFor` intent): province
/// topic when known, else the general breaking topic.
pub fn push_topic_for(article: &Article) -> String {
    match &article.province_id {
        // Same sanitized form registrations store, so the audience
        // lookup and the FCM topic actually meet (wave 12).
        Some(p) => sanitize_topics(&[format!("province-{p}")])
            .into_iter()
            .next()
            .unwrap_or_else(|| "breaking".to_string()),
        None => "breaking".to_string(),
    }
}


// ---------------------------------------------------------------------------
// Editorial CRUD + review lifecycle (admin surface)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArticleCreateRequest {
    pub title: String,
    #[serde(default)]
    pub summary: Option<String>,
    pub original_url: String,
    #[serde(default)]
    pub source_name: Option<String>,
    #[serde(default)]
    pub category_id: Option<String>,
    #[serde(default)]
    pub province_id: Option<String>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub full_text: Option<String>,
    /// Start published instead of the default pending-review.
    #[serde(default)]
    pub publish: bool,
    #[serde(default)]
    pub featured: Option<bool>,
    #[serde(default)]
    pub is_breaking: Option<bool>,
    /// Scheduled publication time (epoch ms); embargo until then.
    #[serde(default)]
    pub publish_at_ms: Option<u128>,
    /// Scheduled expiry time (epoch ms); stops being public then.
    #[serde(default)]
    pub expire_at_ms: Option<u128>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArticlePatchRequest {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub category_id: Option<String>,
    /// Outer None = unchanged; Some(None) via `"provinceId": null`
    /// is indistinguishable in JSON patching here, use clearProvince.
    #[serde(default)]
    pub province_id: Option<String>,
    #[serde(default)]
    pub clear_province: bool,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub image_url: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub full_text: Option<String>,
    #[serde(default)]
    pub featured: Option<bool>,
    #[serde(default)]
    pub is_breaking: Option<bool>,
    #[serde(default)]
    pub hidden: Option<bool>,
    /// Optimistic-concurrency guard (409 on mismatch).
    #[serde(default)]
    pub expected_version: Option<u64>,
    /// Scheduled publication time (epoch ms); clearPublishAt clears.
    #[serde(default)]
    pub publish_at_ms: Option<u128>,
    #[serde(default)]
    pub clear_publish_at: bool,
    /// Scheduled expiry time (epoch ms); clearExpireAt clears.
    #[serde(default)]
    pub expire_at_ms: Option<u128>,
    #[serde(default)]
    pub clear_expire_at: bool,
}

fn store_error(e: String) -> ApiError {
    if e.contains("not found") {
        ApiError::not_found(e)
    } else if e.contains("conflict") || e.contains("duplicate") || e.contains("invalid review transition") {
        ApiError::conflict(e)
    } else {
        ApiError::invalid(e)
    }
}

/// POST /v1/admin/articles — manual article, pending unless publish.
pub fn create_article(
    db: &mut NewsDb,
    req: &ArticleCreateRequest,
    now_ms: u128,
) -> Result<Value, ApiError> {
    let article = db
        .create_article(
            &ArticleInput {
                title: req.title.clone(),
                summary: req.summary.clone(),
                original_url: req.original_url.clone(),
                source_name: req.source_name.clone(),
                category_id: req.category_id.clone(),
                province_id: req.province_id.clone(),
                language: req.language.clone(),
                image_url: req.image_url.clone(),
                author: req.author.clone(),
                full_text: req.full_text.clone(),
                published_ms: None,
                review_state: Some(if req.publish {
                    ReviewState::Published
                } else {
                    ReviewState::Pending
                }),
                featured: req.featured,
                is_breaking: req.is_breaking,
                publish_at_ms: req.publish_at_ms,
                expire_at_ms: req.expire_at_ms,
            },
            now_ms,
        )
        .map_err(store_error)?;
    Ok(editorial_article_json(db, &article))
}

/// POST /v1/admin/articles/duplicate-check {title, originalUrl?} —
/// warn before creating a second copy of a story (wave 16).
pub fn editorial_duplicate_check(
    db: &NewsDb,
    title: &str,
    original_url: Option<&str>,
) -> Result<Value, ApiError> {
    if title.trim().chars().count() < 6 {
        return Err(ApiError::invalid("title is required (min 6 chars)"));
    }
    let items: Vec<Value> = db
        .editorial_duplicates(title, original_url, None)
        .iter()
        .map(|d| json!({
            "articleId": d.article_id,
            "title": d.title,
            "sourceName": d.source_name,
            "clusterId": d.cluster_id,
            "reviewState": d.review_state,
            "reason": d.reason,
            "score": d.score,
        }))
        .collect();
    Ok(json!({ "items": items, "hasDuplicates": !items.is_empty() }))
}

/// Editorial view: public shape + review note/timestamps.
pub fn editorial_article_json(db: &NewsDb, a: &Article) -> Value {
    let mut v = article_json(db, a);
    v["reviewNote"] = json!(a.review_note);
    v["reviewedAt"] = json!(a.reviewed_ms.map(|ms| format_rfc3339_ms(ms as i64)));
    v["hidden"] = json!(a.hidden);
    v["featured"] = json!(a.featured);
    v["publishAt"] = json!(a.publish_at_ms.map(|ms| format_rfc3339_ms(ms as i64)));
    v["expireAt"] = json!(a.expire_at_ms.map(|ms| format_rfc3339_ms(ms as i64)));
    v["editHistory"] = json!(a
        .edit_history
        .iter()
        .map(|e| json!({
            "at": format_rfc3339_ms(e.at_ms as i64),
            "action": e.action,
            "detail": e.detail,
        }))
        .collect::<Vec<_>>());
    v
}

/// GET /v1/admin/articles/{id} — includes hidden/unpublished.
pub fn get_article_editorial(db: &NewsDb, id: &str) -> Result<Value, ApiError> {
    db.get(id)
        .map(|a| editorial_article_json(db, a))
        .ok_or_else(|| ApiError::not_found(format!("article {id} not found")))
}

/// PATCH /v1/admin/articles/{id}
pub fn update_article(
    db: &mut NewsDb,
    id: &str,
    req: &ArticlePatchRequest,
    now_ms: u128,
) -> Result<Value, ApiError> {
    let patch = ArticlePatch {
        title: req.title.clone(),
        summary: req.summary.clone(),
        category_id: req.category_id.clone(),
        province_id: if req.clear_province {
            Some(None)
        } else {
            req.province_id.clone().map(Some)
        },
        language: req.language.clone(),
        image_url: req.image_url.clone().map(Some),
        author: req.author.clone().map(Some),
        full_text: req.full_text.clone().map(Some),
        featured: req.featured,
        is_breaking: req.is_breaking,
        hidden: req.hidden,
        publish_at_ms: if req.clear_publish_at {
            Some(None)
        } else {
            req.publish_at_ms.map(Some)
        },
        expire_at_ms: if req.clear_expire_at {
            Some(None)
        } else {
            req.expire_at_ms.map(Some)
        },
    };
    let article = db
        .update_article(id, &patch, req.expected_version, now_ms)
        .map_err(store_error)?;
    Ok(editorial_article_json(db, &article))
}

/// DELETE /v1/admin/articles/{id}
pub fn delete_article(db: &mut NewsDb, id: &str) -> Result<Value, ApiError> {
    if db.delete_article(id) {
        Ok(json!({ "deleted": true, "id": id }))
    } else {
        Err(ApiError::not_found(format!("article {id} not found")))
    }
}

/// POST /v1/admin/articles/{id}/review {state, note}
pub fn review_article(
    db: &mut NewsDb,
    id: &str,
    state: &str,
    note: Option<String>,
    now_ms: u128,
) -> Result<Value, ApiError> {
    let next = ReviewState::parse(state)
        .ok_or_else(|| ApiError::invalid(format!("unknown review state {state:?}")))?;
    let article = db.set_review_state(id, next, note, now_ms).map_err(store_error)?;
    Ok(editorial_article_json(db, &article))
}

/// POST /v1/admin/articles/review-bulk {ids, state, note}
pub fn review_articles_bulk(
    db: &mut NewsDb,
    ids: &[String],
    state: &str,
    note: Option<String>,
    now_ms: u128,
) -> Result<Value, ApiError> {
    if ids.is_empty() || ids.len() > 200 {
        return Err(ApiError::invalid("ids must contain 1..=200 entries"));
    }
    let next = ReviewState::parse(state)
        .ok_or_else(|| ApiError::invalid(format!("unknown review state {state:?}")))?;
    let outcomes = db.bulk_review(ids, next, note, now_ms);
    let ok = outcomes.iter().filter(|(_, r)| r.is_ok()).count();
    Ok(json!({
        "state": next.as_str(),
        "updated": ok,
        "failed": outcomes.len() - ok,
        "results": outcomes.iter().map(|(id, r)| match r {
            Ok(s) => json!({ "id": id, "ok": true, "reviewState": s.as_str() }),
            Err(e) => json!({ "id": id, "ok": false, "error": e }),
        }).collect::<Vec<_>>()
    }))
}

/// GET /v1/admin/review-queue?state=pending — oldest first (FIFO).
pub fn review_queue(db: &NewsDb, state: &str, limit: usize) -> Result<Value, ApiError> {
    let state = ReviewState::parse(state)
        .ok_or_else(|| ApiError::invalid(format!("unknown review state {state:?}")))?;
    let page = db
        .query(&ArticleQuery {
            review_state: Some(state),
            include_hidden: true,
            sort: QuerySort::Oldest,
            limit: if limit == 0 { 30 } else { limit },
            ..Default::default()
        })
        .map_err(ApiError::invalid)?;
    let total = db.articles.iter().filter(|a| a.review_state == state).count();
    Ok(json!({
        "state": state.as_str(),
        "total": total,
        "items": page.items.iter().map(|a| editorial_article_json(db, a)).collect::<Vec<_>>(),
        "nextCursor": page.next_cursor
    }))
}

// ---------------------------------------------------------------------------
// Clusters / dedup wiring
// ---------------------------------------------------------------------------

fn cluster_summary(db: &NewsDb, cluster_id: &str, members: &[&Article]) -> Value {
    let rep = db.cluster_representative(cluster_id);
    let mut source_names: Vec<&str> = Vec::new();
    for a in members {
        if !source_names.contains(&a.source_name.as_str()) {
            source_names.push(a.source_name.as_str());
        }
    }
    json!({
        "clusterId": cluster_id,
        "title": rep.map(|a| a.title.clone()),
        "representativeId": rep.map(|a| a.id.clone()),
        "coverageCount": members.len(),
        "sourceCount": source_names.len(),
        "sources": source_names,
        "isBreaking": members.iter().any(|a| a.is_breaking),
        "provinceId": rep.and_then(|a| a.province_id.clone()),
        "categoryId": rep.map(|a| a.primary_category().to_string()),
        "firstSeenAt": members.iter().map(|a| a.discovered_ms).min()
            .map(|ms| format_rfc3339_ms(ms as i64)),
        "lastSeenAt": members.iter().map(|a| a.discovered_ms).max()
            .map(|ms| format_rfc3339_ms(ms as i64)),
    })
}

/// GET /v1/clusters?minSources=&limit= — story clusters, widest
/// coverage first. Public members only.
pub fn list_clusters(db: &NewsDb, min_sources: usize, limit: usize) -> Value {
    let limit = if limit == 0 { 20 } else { limit.min(100) };
    let mut by_cluster: HashMap<&str, Vec<&Article>> = HashMap::new();
    for a in db.articles.iter().filter(|a| a.is_public()) {
        by_cluster.entry(a.cluster_id.as_str()).or_default().push(a);
    }
    let mut rows: Vec<Value> = by_cluster
        .iter()
        .filter(|(_, members)| {
            members.iter().map(|a| a.source_id.as_str()).collect::<HashSet<_>>().len()
                >= min_sources.max(1)
        })
        .map(|(id, members)| cluster_summary(db, id, members))
        .collect();
    rows.sort_by(|a, b| {
        b["sourceCount"].as_u64().cmp(&a["sourceCount"].as_u64())
            .then(b["coverageCount"].as_u64().cmp(&a["coverageCount"].as_u64()))
            .then(b["lastSeenAt"].as_str().cmp(&a["lastSeenAt"].as_str()))
    });
    rows.truncate(limit);
    json!({ "items": rows })
}

/// GET /v1/clusters/{id} detail: summary + representative + members.
pub fn cluster_detail(db: &NewsDb, cluster_id: &str) -> Result<Value, ApiError> {
    let members: Vec<&Article> = db
        .cluster_articles(cluster_id)
        .into_iter()
        .filter(|a| a.is_public())
        .collect();
    if members.is_empty() {
        return Err(ApiError::not_found(format!("cluster {cluster_id} not found")));
    }
    let mut v = cluster_summary(db, cluster_id, &members);
    v["items"] = json!(members.iter().map(|a| article_json(db, a)).collect::<Vec<_>>());
    Ok(v)
}

/// Editorial dedup report: cluster shape + near-duplicate pairs that
/// did NOT cluster (merge candidates for a human).
pub fn dedup_report(db: &NewsDb, candidate_limit: usize) -> Value {
    let mut by_cluster: HashMap<&str, Vec<&Article>> = HashMap::new();
    for a in &db.articles {
        by_cluster.entry(a.cluster_id.as_str()).or_default().push(a);
    }
    let multi = by_cluster.values().filter(|m| m.len() > 1).count();
    let largest = by_cluster.values().map(|m| m.len()).max().unwrap_or(0);
    // Bounded pairwise scan of the newest 300 (same window as ingest).
    let recent: Vec<&Article> = db.articles.iter().rev().take(300).collect();
    let mut candidates: Vec<Value> = Vec::new();
    'outer: for i in 0..recent.len() {
        for j in (i + 1)..recent.len() {
            let (a, b) = (recent[i], recent[j]);
            if a.cluster_id == b.cluster_id {
                continue;
            }
            let (shared, containment, jaccard) =
                title_similarity(&a.normalized_title, &b.normalized_title);
            let title_candidate = shared >= 4 && containment >= 0.6;
            // Body candidates too: wire copy under rewritten
            // headlines that ingest did not cluster (e.g. arrived
            // outside the cluster window) belongs in the merge queue.
            let body_candidate = if title_candidate {
                None
            } else {
                match (a.body_simhash(), b.body_simhash()) {
                    (Some(ha), Some(hb))
                        if crate::simhash::hamming(ha, hb)
                            <= crate::simhash::CANDIDATE_HAMMING =>
                    {
                        crate::simhash::compare(
                            &a.title, a.body_text(), &b.title, b.body_text(),
                        )
                        .filter(|sim| sim.same_story)
                    }
                    _ => None,
                }
            };
            if title_candidate || body_candidate.is_some() {
                candidates.push(json!({
                    "aId": a.id, "bId": b.id,
                    "aClusterId": a.cluster_id, "bClusterId": b.cluster_id,
                    "aTitle": a.title, "bTitle": b.title,
                    "via": if title_candidate { "title" } else { "body" },
                    "sharedTokens": shared,
                    "containment": (containment * 100.0).round() / 100.0,
                    "jaccard": (jaccard * 100.0).round() / 100.0,
                    "bodyJaccard": body_candidate
                        .map(|sim| (sim.jaccard * 100.0).round() / 100.0),
                }));
                if candidates.len() >= candidate_limit.max(1).min(100) {
                    break 'outer;
                }
            }
        }
    }
    json!({
        "totalArticles": db.articles.len(),
        "clusters": by_cluster.len(),
        "multiArticleClusters": multi,
        "singletonClusters": by_cluster.len() - multi,
        "largestCluster": largest,
        "clusteredArticles": by_cluster.values().filter(|m| m.len() > 1).map(|m| m.len()).sum::<usize>(),
        "mergeCandidates": candidates,
    })
}

/// POST /v1/admin/clusters/merge {fromClusterId, intoClusterId}
pub fn merge_clusters(db: &mut NewsDb, from: &str, into: &str) -> Result<Value, ApiError> {
    let moved = db.merge_clusters(from, into);
    if moved == 0 {
        return Err(ApiError::not_found("cluster not found or same cluster"));
    }
    Ok(json!({ "moved": moved, "clusterId": into }))
}

/// POST /v1/admin/articles/{id}/split-cluster
pub fn split_article_cluster(db: &mut NewsDb, article_id: &str) -> Result<Value, ApiError> {
    match db.split_from_cluster(article_id) {
        Some(cluster_id) => Ok(json!({ "articleId": article_id, "clusterId": cluster_id })),
        None => Err(ApiError::conflict(
            "article not found or already alone in its cluster",
        )),
    }
}

// ---------------------------------------------------------------------------
// Search facets + suggestions (fa/ps/en)
// ---------------------------------------------------------------------------

/// GET /v1/search/facets?q= — category/province/language/source
/// counts over the full match set (not just the first page).
pub fn search_facets(db: &NewsDb, q: &str) -> Result<Value, ApiError> {
    if q.trim().chars().count() < 2 {
        return Err(ApiError::invalid("q is required (min length 2)"));
    }
    let page = db
        .query(&ArticleQuery {
            search: Some(q.trim().to_string()),
            limit: 100,
            ..Default::default()
        })
        .map_err(ApiError::invalid)?;
    // query() caps at 100; facets are over that bounded match set.
    let count = |key: &dyn Fn(&Article) -> Option<String>| -> Value {
        let mut map: HashMap<String, usize> = HashMap::new();
        for a in &page.items {
            if let Some(k) = key(a) {
                *map.entry(k).or_insert(0) += 1;
            }
        }
        let mut rows: Vec<(String, usize)> = map.into_iter().collect();
        rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        json!(rows.iter().map(|(id, n)| json!({ "id": id, "count": n })).collect::<Vec<_>>())
    };
    Ok(json!({
        "query": q.trim(),
        "total": page.items.len(),
        "totalCapped": page.items.len() >= 100,
        "byCategory": count(&|a| Some(a.primary_category().to_string())),
        "byProvince": count(&|a| a.province_id.clone()),
        "byLanguage": count(&|a| Some(a.language.clone())),
        "bySource": count(&|a| Some(a.source_name.clone())),
    }))
}

/// GET /v1/search/suggest?q= — title completions + matching
/// province/category names. A fa/ps name is only ever suggested when
/// the query itself is a fa/ps prefix (echoing the searcher's own
/// script, like article titles); the product surface stays English.
pub fn search_suggestions(db: &NewsDb, q: &str, limit: usize) -> Value {
    let limit = if limit == 0 { 8 } else { limit.min(20) };
    let folded = crate::normalize::search_fold(q.trim());
    let mut out: Vec<String> = Vec::new();
    let push = |s: String, out: &mut Vec<String>| {
        if !s.is_empty() && !out.contains(&s) && out.len() < limit {
            out.push(s);
        }
    };
    if folded.chars().count() >= 2 {
        for (id, en, fa, ps) in crate::classify::category_refs().iter().chain(province_refs().iter()) {
            for name in [*en, *fa, *ps] {
                if crate::normalize::search_fold(name).starts_with(&folded) {
                    push(name.to_string(), &mut out);
                }
            }
            let _ = id;
        }
        let mut titles: Vec<&Article> = db.articles.iter().filter(|a| a.is_public()).collect();
        sort_newest(&mut titles);
        for a in titles {
            if crate::normalize::search_fold(&a.title).contains(&folded) {
                push(a.title.clone(), &mut out);
            }
            if out.len() >= limit {
                break;
            }
        }
    }
    json!({ "query": q.trim(), "suggestions": out })
}

// ---------------------------------------------------------------------------
// OPML import/export + feed health/retry visibility
// ---------------------------------------------------------------------------

/// POST /v1/admin/feed-pack/import {opml, replace}
pub fn opml_import(pack: &mut FeedPack, xml: &str, replace: bool) -> Result<Value, ApiError> {
    if xml.trim().is_empty() {
        return Err(ApiError::invalid("opml body is required"));
    }
    let report = pack.import_opml(xml, replace);
    if report.seen == 0 {
        return Err(ApiError::invalid("no feed outlines found in OPML"));
    }
    Ok(json!({
        "packTitle": report.pack_title,
        "seen": report.seen,
        "added": report.added,
        "duplicates": report.duplicates,
        "invalid": report.invalid,
        "invalidUrls": report.invalid_urls,
        "blocked": report.blocked,
        "blockedUrls": report.blocked_urls,
        "truncated": report.truncated,
        "total": report.total,
        "folders": pack.folders(),
    }))
}

/// GET /v1/admin/feed-pack/export.opml (body + counts for transport)
pub fn opml_export(pack: &FeedPack) -> Value {
    json!({
        "title": pack.title,
        "feedCount": pack.feeds.len(),
        "folders": pack.folders(),
        "opml": pack.to_opml(),
    })
}

fn redact_error(err: &str) -> String {
    // Strip query strings (tokens live there) from recorded errors.
    let mut out = String::with_capacity(err.len());
    let mut rest = err;
    while let Some(i) = rest.find('?') {
        out.push_str(&rest[..i]);
        let tail = &rest[i..];
        let end = tail.find(char::is_whitespace).unwrap_or(tail.len());
        out.push_str("?<redacted>");
        rest = &tail[end..];
    }
    out.push_str(rest);
    out.chars().take(300).collect()
}

fn feed_health_json(state: &FeedState, tier: PollTier, now_ms: u128) -> Value {
    let (health, health_score) = state.effective_health(tier, now_ms);
    json!({
        "feedUrl": state.feed_url,
        "health": health,
        "healthScore": health_score,
        "storedHealth": state.health,
        "tier": format!("{tier:?}").to_uppercase(),
        "consecutiveFailures": state.consecutive_failures,
        "lastStatus": state.last_status,
        "lastError": state.last_error.as_deref().map(redact_error),
        "lastSuccessAt": state.last_success_ms.map(|ms| format_rfc3339_ms(ms as i64)),
        "nextPollAt": format_rfc3339_ms(state.next_poll_ms as i64),
        "due": state.due(now_ms),
        "retryInMs": state.next_poll_ms.saturating_sub(now_ms) as u64,
        "hasValidators": state.etag.is_some() || state.last_modified.is_some(),
        "totalRuns": state.total_runs,
        "totalInserted": state.total_inserted,
        "totalNotModified": state.total_not_modified,
        "totalFailures": state.total_failures,
        "totalDeferred": state.total_deferred,
        "successRate": state.success_rate().map(|r| (r * 1000.0).round() / 1000.0),
        "consecutiveEmpty": state.consecutive_empty,
        "totalEmptyRuns": state.total_empty_runs,
        "lastItemCount": state.last_item_count,
        "newestPublishedAt": state.last_newest_published_ms.map(format_rfc3339_ms),
    })
}

/// GET /v1/admin/feeds/health — worst-first per-feed health/retry
/// visibility plus summary counts. `tier_of` maps feed URL -> tier.
pub fn feed_health(
    states: &[FeedState],
    tier_of: &dyn Fn(&str) -> PollTier,
    now_ms: u128,
) -> Value {
    let mut rows: Vec<Value> = states
        .iter()
        .map(|s| feed_health_json(s, tier_of(&s.feed_url), now_ms))
        .collect();
    rows.sort_by(|a, b| {
        a["healthScore"].as_u64().cmp(&b["healthScore"].as_u64())
            .then(b["consecutiveFailures"].as_u64().cmp(&a["consecutiveFailures"].as_u64()))
            .then(a["feedUrl"].as_str().cmp(&b["feedUrl"].as_str()))
    });
    // Counts use effective (as-of-now) health, same as the rows.
    let mut by_health: HashMap<String, usize> = HashMap::new();
    for s in states {
        *by_health.entry(s.effective_health(tier_of(&s.feed_url), now_ms).0).or_insert(0) += 1;
    }
    json!({
        "generatedAt": format_rfc3339_ms(now_ms as i64),
        "total": states.len(),
        "due": states.iter().filter(|s| s.due(now_ms)).count(),
        "byHealth": by_health,
        "items": rows,
    })
}

/// GET /v1/admin/feeds/health/{url} detail + retry explanation:
/// whether the last error is retryable and the poll delay table.
pub fn feed_health_detail(
    state: &FeedState,
    tier: PollTier,
    now_ms: u128,
) -> Value {
    let mut v = feed_health_json(state, tier, now_ms);
    v["retry"] = json!({
        "lastErrorRetryable": state.last_error.as_deref()
            .map(crate::fetch::is_retryable_error).unwrap_or(false),
        "lastErrorStatus": state.last_error.as_deref()
            .and_then(crate::fetch::error_status),
        "retryAfterMs": state.last_error.as_deref()
            .and_then(crate::fetch::error_retry_after)
            .map(|d| d.as_millis() as u64),
        "baseIntervalMs": tier.interval().as_millis() as u64,
        "staleWindowMs": tier.stale_window().as_millis() as u64,
        "nextDelayIfFailsAgainMs": crate::pipeline::next_poll_delay(
            tier, state.consecutive_failures + 1, 0, true, 0.5,
        ).as_millis() as u64,
    });
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::FeedMeta;
    use crate::NewsItem;

    fn seeded_db() -> NewsDb {
        let mut db = NewsDb::new();
        let mk = |title: &str, link: &str, source: &str, ms: u128| NewsItem {
            title: title.into(), link: link.into(), summary: "summary text".into(),
            source: source.into(), category: "general".into(), fetched_ms: ms,
            guid: None, published_ms: Some(1_767_225_600_000), author: None,
            image_url: None, full_text: None, extraction_method: None,
        };
        db.ingest_items(
            vec![mk("Breaking: Floods hit Herat city center", "https://a.af/1", "A", 10_000)],
            &FeedMeta { scope: Some("afghanistan".into()), priority: 5, official_realtime: true, ..Default::default() },
        );
        db.ingest_items(vec![
            mk("Floods hit Herat city center", "https://b.af/2", "B", 20_000),
            mk("Cricket match in Kabul stadium today", "https://a.af/3", "A", 30_000),
            mk("Economy and trade grow in Kabul markets", "https://c.af/4", "C", 40_000),
        ], &FeedMeta::default());
        db
    }

    #[test]
    fn article_page_shape_matches_contract() {
        let db = seeded_db();
        let page = list_articles(&db, &ArticleQuery { limit: 2, ..Default::default() }).unwrap();
        let items = page["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert!(page["nextCursor"].is_string());
        let first = &items[0];
        for key in ["id", "title", "originalUrl", "discoveredAt", "language",
                    "isBreaking", "source", "category", "cluster"] {
            assert!(first.get(key).is_some(), "missing {key}");
        }
        assert!(first["id"].as_str().unwrap().starts_with("art_"));
        assert_eq!(first["cluster"]["coverageCount"], 1);
        // Cursor continues the walk.
        let cursor = page["nextCursor"].as_str().unwrap().to_string();
        let page2 = list_articles(&db, &ArticleQuery {
            limit: 2, cursor: Some(cursor), ..Default::default()
        }).unwrap();
        assert_eq!(page2["items"].as_array().unwrap().len(), 2);
        assert!(page2["nextCursor"].is_null());
    }

    #[test]
    fn search_get_related_cluster() {
        let db = seeded_db();
        assert!(search_articles(&db, "x", None, None, None, 30).is_err());
        let hits = search_articles(&db, "herat", None, None, None, 30).unwrap();
        assert_eq!(hits["items"].as_array().unwrap().len(), 2);

        let herat = db.articles.iter().find(|a| a.source_name == "A" && a.is_breaking).unwrap();
        let one = get_article(&db, &herat.id).unwrap();
        assert_eq!(one["province"]["id"], "herat");
        assert_eq!(one["cluster"]["coverageCount"], 2);
        assert!(get_article(&db, "art_nope").is_err());

        let related = related_articles(&db, &herat.id, 8).unwrap();
        let rel = related["items"].as_array().unwrap();
        assert!(!rel.iter().any(|i| i["id"] == herat.id));
        assert_eq!(rel[0]["source"]["name"], "B"); // cluster coverage first

        let cluster = cluster_articles(&db, &herat.cluster_id).unwrap();
        assert_eq!(cluster["items"].as_array().unwrap().len(), 2);
        assert!(cluster_articles(&db, "cluster_nope").is_err());
    }

    #[test]
    fn reference_home_trending_rss() {
        let db = seeded_db();
        assert_eq!(categories()["items"].as_array().unwrap().len(), 30);
        // English-only display surface (fa/ps names are internal
        // search aliases, never emitted).
        let cats = categories().to_string();
        assert!(!cats.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)), "{cats}");
        assert!(categories()["items"][0]["displayNames"].get("fa").is_none());
        let provs = provinces(&db);
        assert_eq!(provs["items"].as_array().unwrap().len(), 34);
        let herat = provs["items"].as_array().unwrap().iter()
            .find(|p| p["id"] == "herat").unwrap();
        assert_eq!(herat["recentStoryCount"], 2);
        assert!(herat["displayNames"].get("ps").is_none());
        assert_eq!(herat["displayNames"]["en"], "Herat");

        let home = home(&db, Some("herat"), None);
        assert_eq!(home["breaking"].as_array().unwrap().len(), 1);
        assert_eq!(home["followedProvincePreview"].as_array().unwrap().len(), 2);
        assert_eq!(home["followedProvinceName"], "Herat");
        assert_eq!(home["economy"].as_array().unwrap().len(), 1);

        let trend = trending(&db, 48, 20, 50_000).unwrap();
        let top = &trend["items"][0];
        assert_eq!(top["sourceCount"], 2);
        assert_eq!(top["articleCount"], 2);
        assert!(trending(&db, 999, 20, 50_000).is_err());

        let rss = rss_xml(&db, &ArticleQuery::default()).unwrap();
        assert!(rss.starts_with("<?xml"));
        assert!(rss.contains("<item>"));
        assert_eq!(rss.matches("<item>").count(), 4);
    }


    #[test]
    fn wave17_home_diversity_personalized_and_digest() {
        let mut db = NewsDb::new();
        let mk = |title: &str, link: &str, source: &str, ms: u128| NewsItem {
            title: title.into(), link: link.into(), summary: "summary text".into(),
            source: source.into(), category: "general".into(), fetched_ms: ms,
            guid: None, published_ms: Some(1_767_225_600_000), author: None,
            image_url: None, full_text: None, extraction_method: None,
        };
        // Three newest economy stories share one source; diversity
        // must interleave the older second-source story.
        db.ingest_items(vec![
            mk("Economy trade markets grow one", "https://a.af/e1", "A", 50_000),
            mk("Economy trade markets grow two", "https://a.af/e2", "A", 49_000),
            mk("Economy trade markets grow three", "https://a.af/e3", "A", 48_000),
            mk("Economy trade markets grow four", "https://b.af/e4", "B", 47_000),
        ], &FeedMeta::default());
        for a in db.articles.iter_mut() {
            a.category_ids = vec!["economy".into()];
        }
        let home = home_with_topics(&db, None, None, &["economy".to_string(), "nope".to_string()]);
        let economy = home["economy"].as_array().unwrap();
        let sources: Vec<&str> = economy.iter().map(|i| i["source"]["name"].as_str().unwrap()).collect();
        assert_eq!(sources[0], "A");
        assert_eq!(sources[1], "B", "diversity interleaves: {sources:?}");
        let sections = home["personalizedSections"].as_array().unwrap();
        assert_eq!(sections.len(), 1, "empty topic section omitted");
        assert_eq!(sections[0]["key"], "economy");
        assert_eq!(sections[0]["title"], "Economy");
        // Non-editorial-only items are dropped from digest sections.
        for a in db.articles.iter_mut() {
            a.category_ids = vec!["science".into()];
        }
        let home = home_with_topics(&db, None, None, &["science".to_string()]);
        assert!(home["topStories"].as_array().unwrap().is_empty());
        assert!(home["personalizedSections"].as_array().unwrap().is_empty());
    }

    #[test]
    fn error_envelope_shape() {
        let err = ApiError::not_found("nope");
        let env = err.envelope("req-1");
        assert_eq!(env["error"]["code"], "NOT_FOUND");
        assert_eq!(env["error"]["requestId"], "req-1");
    }

    #[test]
    fn push_register_lifecycle() {
        let mut reg = PushRegistry::new();
        assert!(reg.register(&PushRegisterRequest {
            token: "short".into(), platform: None, app_version: None,
            language: None, topics: vec![],
        }, 1000).is_err());
        assert!(reg.register(&PushRegisterRequest {
            token: "device-token-123456".into(), platform: Some("WINDOWS".into()),
            app_version: None, language: None, topics: vec![],
        }, 1000).is_err());

        let req = PushRegisterRequest {
            token: "device-token-123456".into(),
            platform: Some("ANDROID".into()),
            app_version: Some("1.0".into()),
            language: Some("fa".into()),
            topics: vec!["Breaking".into(), "province-kabul".into(), "breaking".into()],
        };
        let resp = reg.register(&req, 1000).unwrap();
        let id = resp["registrationId"].as_str().unwrap().to_string();
        assert_eq!(resp["topics"], json!(["breaking", "province-kabul"]));
        assert_eq!(reg.audience("breaking"), 1);

        // Re-register same token: same id, topics updated, no duplicate.
        let mut req2 = req.clone();
        req2.topics = vec!["economy".into()];
        let resp2 = reg.register(&req2, 2000).unwrap();
        assert_eq!(resp2["registrationId"], id);
        assert_eq!(reg.len(), 1);
        assert_eq!(reg.audience("breaking"), 0);
        assert_eq!(reg.audience("economy"), 1);

        // Raw token is never persisted.
        assert!(!reg.to_json().unwrap().contains("device-token-123456"));
        let restored = PushRegistry::from_json(&reg.to_json().unwrap()).unwrap();
        assert_eq!(restored.len(), 1);

        assert!(reg.unregister(&id));
        assert!(!reg.unregister(&id));
        assert_eq!(reg.len(), 0);

        // Empty topics default to breaking.
        let resp = reg.register(&PushRegisterRequest {
            token: "another-token-987654".into(), platform: None,
            app_version: None, language: None, topics: vec![],
        }, 3000).unwrap();
        assert_eq!(resp["topics"], json!(["breaking"]));
    }

    #[test]
    fn fcm_message_shape() {
        let msg = fcm_message("province-herat", "Title", "Body", "art_x");
        assert_eq!(msg["message"]["topic"], "province-herat");
        assert_eq!(msg["message"]["data"]["articleId"], "art_x");
        assert_eq!(msg["message"]["notification"]["title"], "Title");
    }
    #[test]
    fn validation_source_notifications_stats_etag() {
        let db = seeded_db();
        // Unknown filters are 400s, not silently empty pages.
        assert!(list_articles(&db, &ArticleQuery { category_id: Some("nope".into()), ..Default::default() }).is_err());
        assert!(list_articles(&db, &ArticleQuery { language: Some("de".into()), ..Default::default() }).is_err());
        assert!(list_articles(&db, &ArticleQuery { since_ms: Some(9), until_ms: Some(1), ..Default::default() }).is_err());
        assert!(search_articles_ranked(&db, "herat floods", None, Some("en"), 10).is_ok());
        assert!(search_articles_ranked(&db, "herat", Some("nope"), None, 10).is_err());

        let src_id = db.articles[0].source_id.clone();
        let src = source_by_id(&db, &src_id).unwrap();
        assert_eq!(src["name"], "A");
        assert!(source_by_id(&db, "src_nope").is_err());
        assert_eq!(feed_pack_version(Some("0.3"), 42)["feedCount"], 42);

        // One notification per breaking cluster, since-filtered.
        let inbox = notifications(&db, 0, 20);
        assert_eq!(inbox["items"].as_array().unwrap().len(), 1);
        assert_eq!(notifications(&db, 999_999, 20)["items"].as_array().unwrap().len(), 0);

        let stats = editorial_stats(&db);
        assert_eq!(stats["total"], 4);
        assert_eq!(stats["breaking"], 1);

        let page = list_articles(&db, &ArticleQuery::default()).unwrap();
        let etag = etag_for(&page);
        assert!(etag.starts_with('"') && etag.ends_with('"'));
        assert!(if_none_match_matches(Some(&etag), &etag));
        assert!(if_none_match_matches(Some(&format!("W/{etag}")), &etag));
        assert!(if_none_match_matches(Some("*"), &etag));
        assert!(!if_none_match_matches(Some("\"other\""), &etag));
        assert!(!if_none_match_matches(None, &etag));
    }

    #[test]
    fn monitor_records_api_failures_without_secrets() {
        use crate::monitor::test_support::{find, read_events, temp_monitor};
        let (monitor, path) = temp_monitor("api");
        let db = seeded_db();
        // 404 particle.
        assert!(get_article_with_monitor(&db, "missing-id", &monitor).is_err());
        // 400 particle (short search query; the query itself is not recorded).
        assert!(search_articles_with_monitor(&db, "x", None, None, None, 10, &monitor).is_err());
        // Push registration rejected: device token must never be recorded.
        let mut registry = PushRegistry::new();
        let req = PushRegisterRequest {
            token: "short".into(),
            platform: Some("ANDROID".into()),
            app_version: None,
            language: None,
            topics: vec![],
        };
        assert!(registry.register_with_monitor(&req, 1000, &monitor).is_err());
        let req = PushRegisterRequest {
            token: "a-very-secret-device-token-value".into(),
            platform: Some("TOASTER".into()),
            app_version: None,
            language: None,
            topics: vec![],
        };
        assert!(registry.register_with_monitor(&req, 1000, &monitor).is_err());

        let events = read_events(&path);
        let not_found = find(&events, "api_get_article");
        assert_eq!(not_found["section"], "news");
        assert_eq!(not_found["cause"]["code"], "NEWS_API_NOT_FOUND_HTTP_404");
        assert_eq!(not_found["cause"]["http_status"], 404);
        assert_eq!(not_found["outcome"], "refused");
        assert!(not_found["next_step"]["fa"].is_null() && not_found["next_step"]["en"].as_str().is_some_and(|t| !t.is_empty()), "next step must be English-only");
        let invalid = find(&events, "api_search_articles");
        assert_eq!(invalid["cause"]["code"], "NEWS_API_INVALID_HTTP_400");
        let push: Vec<_> = events.iter()
            .filter(|e| e["operation"] == "api_push_register").collect();
        assert_eq!(push.len(), 2, "{events:?}");
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("a-very-secret-device-token-value"), "token leaked: {raw}");
        assert!(!raw.contains("\"short\""), "token leaked: {raw}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn editorial_crud_review_api() {
        let mut db = seeded_db();
        let req: ArticleCreateRequest = serde_json::from_value(json!({
            "title": "خبر دستی تازه از کابل رسید",
            "originalUrl": "https://editorial.af/manual-1",
            "categoryId": "afghanistan", "provinceId": "kabul", "language": "fa"
        })).unwrap();
        let created = create_article(&mut db, &req, 100_000).unwrap();
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["reviewState"], "pending");
        // Not public yet; in review queue; editorial get works.
        assert!(get_article(&db, &id).is_err());
        let queue = review_queue(&db, "pending", 10).unwrap();
        assert_eq!(queue["items"].as_array().unwrap().len(), 1);
        assert_eq!(queue["total"], 1);
        assert!(get_article_editorial(&db, &id).is_ok());
        // Duplicate create = 409.
        assert_eq!(create_article(&mut db, &req, 101_000).unwrap_err().status, 409);
        // Patch + stale version = 409.
        let patch: ArticlePatchRequest = serde_json::from_value(json!({
            "summary": "خلاصه تازه", "expectedVersion": 1
        })).unwrap();
        let patched = update_article(&mut db, &id, &patch, 102_000).unwrap();
        assert_eq!(patched["version"], 2);
        assert_eq!(update_article(&mut db, &id, &patch, 103_000).unwrap_err().status, 409);
        // Approve via bulk (one bad id does not abort), now public.
        let bulk = review_articles_bulk(
            &mut db, &[id.clone(), "art_nope".into()], "approved", Some("checked".into()), 104_000,
        ).unwrap();
        assert_eq!(bulk["updated"], 1);
        assert_eq!(bulk["failed"], 1);
        assert!(get_article(&db, &id).is_ok());
        assert_eq!(editorial_stats(&db)["pendingReview"], 0);
        assert!(editorial_stats(&db)["published"].as_u64().unwrap() >= 5);
        // Illegal archived->published = 409; delete = gone.
        review_article(&mut db, &id, "archived", None, 105_000).unwrap();
        assert_eq!(review_article(&mut db, &id, "published", None, 106_000).unwrap_err().status, 409);
        assert!(delete_article(&mut db, &id).is_ok());
        assert_eq!(delete_article(&mut db, &id).unwrap_err().status, 404);
    }

    #[test]
    fn clusters_dedup_and_hidden_never_leak() {
        let mut db = seeded_db();
        // Hide one Herat member: public cluster shrinks, counts too.
        let b_id = db.articles.iter().find(|a| a.source_name == "B").unwrap().id.clone();
        let cluster_id = db.articles[0].cluster_id.clone();
        db.set_hidden(&b_id, true);
        let detail = cluster_detail(&db, &cluster_id).unwrap();
        assert_eq!(detail["coverageCount"], 1);
        assert_eq!(detail["items"].as_array().unwrap().len(), 1);
        let page = list_articles(&db, &ArticleQuery::default()).unwrap();
        let herat = page["items"].as_array().unwrap().iter()
            .find(|i| i["cluster"]["id"] == cluster_id).unwrap();
        assert_eq!(herat["cluster"]["coverageCount"], 1);
        assert_eq!(trending(&db, 48, 20, 50_000).unwrap()["items"][0]["sourceCount"], 1);
        db.set_hidden(&b_id, false);
        let clusters = list_clusters(&db, 2, 20);
        assert_eq!(clusters["items"].as_array().unwrap().len(), 1);
        assert_eq!(clusters["items"][0]["sourceCount"], 2);
        let report = dedup_report(&db, 10);
        assert_eq!(report["totalArticles"], 4);
        assert_eq!(report["multiArticleClusters"], 1);
        // Merge/split through the API.
        let cricket = db.articles.iter().find(|a| a.title.contains("Cricket")).unwrap();
        let (cricket_id, cricket_cluster) = (cricket.id.clone(), cricket.cluster_id.clone());
        assert_eq!(merge_clusters(&mut db, &cricket_cluster, &cluster_id).unwrap()["moved"], 1);
        assert!(split_article_cluster(&mut db, &cricket_id).is_ok());
    }

    #[test]
    fn search_facets_suggestions_opml_health_api() {
        let db = seeded_db();
        let facets = search_facets(&db, "herat").unwrap();
        assert_eq!(facets["total"], 2);
        assert!(facets["byProvince"].as_array().unwrap().iter()
            .any(|r| r["id"] == "herat" && r["count"] == 2));
        let suggest = search_suggestions(&db, "هرا", 8);
        assert!(suggest["suggestions"].as_array().unwrap().iter()
            .any(|s| s == "هرات"), "{suggest}");
        let suggest = search_suggestions(&db, "crick", 8);
        assert!(!suggest["suggestions"].as_array().unwrap().is_empty());

        // OPML import/export round-trip through the API.
        let mut pack = FeedPack::default();
        let xml = r#"<opml><head><title>Pack</title></head><body>
          <outline text="افغانستان" categoryKey="afghanistan">
            <outline text="Tolo" xmlUrl="https://tolo.af/feed" language="fa"/>
          </outline></body></opml>"#;
        let imported = opml_import(&mut pack, xml, false).unwrap();
        assert_eq!(imported["added"], 1);
        let exported = opml_export(&pack);
        assert_eq!(exported["feedCount"], 1);
        let mut pack2 = FeedPack::default();
        opml_import(&mut pack2, exported["opml"].as_str().unwrap(), false).unwrap();
        assert_eq!(pack, pack2);
        assert!(opml_import(&mut pack, "  ", false).is_err());
        assert!(opml_import(&mut pack, "<opml><body/></opml>", false).is_err());

        // Feed health: worst first, retry visibility, token redaction.
        let mut bad = FeedState::new("https://bad.af/feed");
        bad.record_failure(
            "fetcher: http status 429 retry-after=120 https://bad.af/feed?token=secret123",
            PollTier::Normal, 1_000_000, 0.5);
        let mut good = FeedState::new("https://good.af/feed");
        good.record_success(200, Some("\"e1\"".into()), None, 5, Some(999_000),
            PollTier::Normal, 1_000_000, 0.5);
        let health = feed_health(&[good.clone(), bad.clone()], &|_| PollTier::Normal, 1_000_000);
        assert_eq!(health["total"], 2);
        assert_eq!(health["items"][0]["feedUrl"], "https://bad.af/feed");
        assert_eq!(health["items"][0]["health"], "RATE_LIMITED");
        assert!(!health.to_string().contains("secret123"), "{health}");
        let detail = feed_health_detail(&bad, PollTier::Normal, 1_000_000);
        assert_eq!(detail["retry"]["lastErrorStatus"], 429);
        assert!(detail["retry"]["retryInMs"].is_null() || detail["retryInMs"].as_u64().unwrap() > 0);
        assert!(detail["retry"]["nextDelayIfFailsAgainMs"].as_u64().unwrap() > 0);
    }

    #[test]
    fn wave12_rss_rfc822_guid_and_xml_safety() {
        let mut db = seeded_db();
        db.articles[0].title = "Floods \u{1} hit <Herat> & beyond".into();
        db.articles[0].published_ms = Some(1_767_225_600_000);
        let rss = rss_xml(&db, &ArticleQuery::default()).unwrap();
        assert!(rss.contains("<pubDate>Thu, 01 Jan 2026 00:00:00 GMT</pubDate>"), "{rss}");
        assert!(rss.contains("isPermaLink=\"false\""));
        assert!(!rss.contains('\u{1}'), "invalid XML char stripped");
        assert!(rss.contains("&lt;Herat&gt; &amp; beyond"));
    }

    #[test]
    fn wave12_push_bounds_topics_and_registry_validation() {
        let mut reg = PushRegistry::new();
        // 100 valid catalogue topics (categories + provinces),
        // capped at 32 stored.
        let mut many_topics: Vec<String> = crate::classify::category_refs()
            .iter().map(|c| c.0.to_string()).collect();
        many_topics.extend(crate::classify::province_refs().iter()
            .map(|p| format!("province-{}", p.0)));
        many_topics.extend(many_topics.clone());
        let out = reg.register(&PushRegisterRequest {
            token: "device-token-123456".into(),
            platform: Some("ANDROID".into()),
            app_version: None, language: None, topics: many_topics,
        }, 1000).unwrap();
        assert_eq!(out["topics"].as_array().unwrap().len(), 32);
        assert_eq!(reg.audience("ECONOMY"), 1);
        // Oversized token / metadata refuse.
        assert!(reg.register(&PushRegisterRequest {
            token: "x".repeat(5000), platform: None,
            app_version: None, language: None, topics: vec![],
        }, 1000).is_err());
        // Corrupt registry JSON fails closed.
        let dup = r#"[{"id":"push_a","token_hash":"h","platform":"ANDROID","topics":[],"active":true,"created_ms":1,"updated_ms":1},{"id":"push_a","token_hash":"h","platform":"ANDROID","topics":[],"active":true,"created_ms":1,"updated_ms":1}]"#;
        assert!(PushRegistry::from_json(dup).is_err());
        // FCM topic sanitization + payload caps.
        let msg = fcm_message("Province-Kabul!", &"t".repeat(500), &"b".repeat(5000), "art_1");
        assert_eq!(msg["message"]["topic"], "breaking");
        assert_eq!(msg["message"]["notification"]["title"].as_str().unwrap().chars().count(), 200);
        assert_eq!(msg["message"]["notification"]["body"].as_str().unwrap().chars().count(), 1000);
        let msg = fcm_message("province-Kabul", "t", "b", "art_1");
        assert_eq!(msg["message"]["topic"], "province-kabul");
    }

    #[test]
    fn wave12_trending_respects_embargo_at_caller_now() {
        let mut db = seeded_db();
        for a in &mut db.articles {
            a.publish_at_ms = Some(60_000);
        }
        // At caller-now 50s the embargo has not lifted: no leak,
        // even though the wall clock is far past 60s.
        let trend = trending(&db, 48, 20, 50_000).unwrap();
        assert_eq!(trend["items"].as_array().unwrap().len(), 0);
        let trend = trending(&db, 48, 20, 70_000).unwrap();
        assert!(!trend["items"].as_array().unwrap().is_empty());
    }

    #[test]
    fn wave21_push_topics_validated_and_jobs_tenders_honest() {
        let mut reg = PushRegistry::new();
        // Bogus topic refused, not stored (probe B4).
        let bogus = PushRegisterRequest {
            token: "device-token-123456".into(), platform: None, app_version: None,
            language: Some("EN-us".into()),
            topics: vec!["breaking".into(), "province-kabul".into(), "bogus-topic-xyz".into()],
        };
        let err = reg.register(&bogus, 1000).unwrap_err();
        assert_eq!(err.status, 400);
        assert!(err.message.contains("bogus-topic-xyz"), "{}", err.message);
        assert_eq!(reg.len(), 0, "failed registration stored nothing");
        // Catalogue topics pass; tender normalizes to tenders.
        let mut ok_req = bogus.clone();
        ok_req.topics = vec!["jobs".into(), "tender".into(), "province-herat".into()];
        let out = reg.register(&ok_req, 1000).unwrap();
        assert_eq!(out["topics"], json!(["jobs", "tenders", "province-herat"]));
        assert_eq!(reg.audience("tender"), 1);
        assert_eq!(reg.audience("province-nowhere"), 0);
        // Unknown language refused instead of stored unmatchable.
        let mut bad_lang = ok_req.clone();
        bad_lang.language = Some("de".into());
        assert!(reg.register(&bad_lang, 1000).is_err());
        // Persisted bogus topics from before validation load dropped.
        let legacy = r#"[{"id":"push_a","token_hash":"h","platform":"ANDROID","topics":["bogus-topic-xyz","jobs"],"active":true,"created_ms":1,"updated_ms":1}]"#;
        let loaded = PushRegistry::from_json(legacy).unwrap();
        assert_eq!(loaded.audience("jobs"), 1);
        assert_eq!(loaded.audience("bogus-topic-xyz"), 0);

        // Jobs/tenders: expired hidden, tender not in jobs, counts real.
        let mut db = seeded_db();
        let now = unified_core::now_ms();
        let mk_opp = |db: &mut NewsDb, title: &str, url: &str, cat: &str, ty: &str, deadline: i64| {
            db.ingest_items(vec![crate::NewsItem {
                title: title.into(), link: url.into(),
                summary: "Apply now for this opening in Kabul province today".into(),
                source: "Jobs Wire".into(), category: cat.into(), fetched_ms: now,
                guid: None, published_ms: Some(now as i64), author: None,
                image_url: None, full_text: None, extraction_method: None,
            }], &FeedMeta::default());
            let a = db.articles.iter_mut().find(|a| a.original_url == url).unwrap();
            a.category_ids = vec![cat.into()];
            a.opportunity = Some(crate::classify::Opportunity {
                opportunity_type: ty.into(), organization: None, location: None,
                employment_type: None, reference_number: None,
                deadline_ms: Some(deadline), expired: false,
            });
        };
        mk_opp(&mut db, "Open job vacancy in Kabul office", "https://j.af/1", "jobs", "JOB", now as i64 + 86_400_000);
        mk_opp(&mut db, "Expired job vacancy in Kabul office", "https://j.af/2", "jobs", "JOB", now as i64 - 86_400_000);
        mk_opp(&mut db, "Open road tender notice for Herat", "https://j.af/3", "tender", "TENDER", now as i64 + 86_400_000);
        let home = home(&db, None, Some("EN"));
        let job_titles: Vec<&str> = home["jobs"].as_array().unwrap().iter()
            .map(|a| a["title"].as_str().unwrap()).collect();
        assert!(job_titles.iter().any(|t| t.contains("Open job")), "{job_titles:?}");
        assert!(!job_titles.iter().any(|t| t.contains("Expired") || t.contains("tender")), "{job_titles:?}");
        let tender_titles: Vec<&str> = home["tenders"].as_array().unwrap().iter()
            .map(|a| a["title"].as_str().unwrap()).collect();
        assert_eq!(tender_titles.len(), 1, "{tender_titles:?}");
        let opps = opportunities(&db, Some("tenders"), None, 30).unwrap();
        assert_eq!(opps["total"], 1);
        assert_eq!(opportunities(&db, Some("jobs"), None, 30).unwrap()["total"], 1);
        assert!(opportunities(&db, Some("bogus"), None, 30).is_err());
        let config = server_config_for(&db, None);
        assert_eq!(config["counts"]["jobs"], 1);
        assert_eq!(config["counts"]["tenders"], 1);
        // Expired flag judged at read time, not the stored false.
        let expired = db.articles.iter().find(|a| a.original_url == "https://j.af/2").unwrap();
        assert_eq!(article_json(&db, expired)["opportunity"]["expired"], true);
        // A JOB filed under the tender category is a job only —
        // never double-listed in both sections.
        mk_opp(&mut db, "Misfiled job vacancy in Kandahar office", "https://j.af/4", "tender", "JOB", now as i64 + 86_400_000);
        assert_eq!(opportunities(&db, Some("tenders"), None, 30).unwrap()["total"], 1);
        assert_eq!(opportunities(&db, Some("jobs"), None, 30).unwrap()["total"], 2);
        // Search operators normalize public aliases like the API:
        // category:tenders / lang:dari-style tags must not match
        // nothing silently.
        let found = search_articles_ranked(&db, "category:tenders road", None, None, 30).unwrap();
        assert_eq!(found["items"].as_array().unwrap().len(), 1, "{found}");
        let found = search_articles_ranked(&db, "lang:en-US vacancy", None, None, 30).unwrap();
        assert!(!found["items"].as_array().unwrap().is_empty(), "{found}");
        // Home topic alias tenders -> tender section has content.
        let home = home_with_topics(&db, Some("KABUL"), Some("en"), &["tenders".into()]);
        assert!(home["personalizedSections"].as_array().unwrap().iter()
            .any(|sec| sec["key"] == "tender"), "{home}");
        // tenders alias works as a category query.
        let page = list_articles(&db, &ArticleQuery {
            category_id: Some("tenders".into()), language: Some("EN".into()),
            ..Default::default()
        }).unwrap();
        // Both tender-category articles (the tender notice and
        // the misfiled job) list under the category alias.
        assert_eq!(page["items"].as_array().unwrap().len(), 2);
    }
}
