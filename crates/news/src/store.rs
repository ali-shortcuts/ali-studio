//! SQLite/Postgres-free article store: an append-only JSONL file with
//! upsert-on-reload semantics (a later line with the same `id` replaces
//! the earlier one, which is how cluster assignment updates persist).
//!
//! Dedup mirrors the Go pipeline (§34, §159): canonical URL is the
//! identity; an exact title fingerprint from the *same* source is a
//! repost duplicate, while the same/near-duplicate title from another
//! source is independent coverage and joins the story cluster.

use crate::classify::{classify_article, extract_opportunity, Opportunity};
use crate::classify::{category_ref, province_ref};
use crate::normalize::{
    canonicalize_url, content_hash, detect_language, normalized_title, parse_search_query,
    search_alternatives, search_fold, stable_id, title_fingerprint, title_similarity,
    within_one_edit,
};
use crate::extract::{word_count, ExtractedArticle};
use crate::simhash;
use crate::NewsItem;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};

/// Feed-level metadata the classifier/store need beyond the item itself.
#[derive(Debug, Clone, Default)]
pub struct FeedMeta {
    pub source_name: String,
    pub category_key: Option<String>,
    pub language: Option<String>,
    pub scope: Option<String>,
    pub feed_url: String,
    /// Editorial priority 0..=5 (Go feed priority; breaking score input).
    pub priority: u8,
    /// Official realtime source (Go SourceOfficialRealtime).
    pub official_realtime: bool,
}

/// Editorial review lifecycle. Feed-ingested articles start
/// `Published` (existing public behaviour); manually created ones
/// start `Pending` and stay invisible publicly until approved.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReviewState {
    #[default]
    Published,
    Pending,
    Rejected,
    Archived,
}

impl ReviewState {
    pub fn as_str(self) -> &'static str {
        match self {
            ReviewState::Published => "published",
            ReviewState::Pending => "pending",
            ReviewState::Rejected => "rejected",
            ReviewState::Archived => "archived",
        }
    }
    pub fn parse(raw: &str) -> Option<ReviewState> {
        match raw.trim().to_lowercase().as_str() {
            "published" | "approved" | "approve" => Some(ReviewState::Published),
            "pending" | "draft" | "review" => Some(ReviewState::Pending),
            "rejected" | "reject" => Some(ReviewState::Rejected),
            "archived" | "archive" => Some(ReviewState::Archived),
            _ => None,
        }
    }
    /// Legal transitions; same-state is an idempotent no-op.
    pub fn can_transition_to(self, next: ReviewState) -> bool {
        use ReviewState::*;
        self == next
            || matches!(
                (self, next),
                (Pending, Published | Rejected | Archived)
                    | (Published, Pending | Rejected | Archived)
                    | (Rejected, Pending | Archived)
                    | (Archived, Pending)
            )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Article {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub original_url: String,
    pub canonical_url: String,
    pub normalized_url: String,
    pub source_id: String,
    pub source_name: String,
    pub category_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub province_id: Option<String>,
    pub language: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published_ms: Option<i64>,
    pub discovered_ms: u128,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<String>,
    pub cluster_id: String,
    pub is_breaking: bool,
    /// Breaking score at ingest (Go §164); 0 when never evaluated.
    #[serde(default)]
    pub breaking_score: f64,
    /// Primary safety category (security|disasters) when the classifier's
    /// strongest assignment is one; folder labels alone do not count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub safety_category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub opportunity: Option<Opportunity>,
    /// Editorial hide: excluded from public query/API unless requested.
    #[serde(default)]
    pub hidden: bool,
    /// Editorial feature: floats to the top of home top-stories.
    #[serde(default)]
    pub featured: bool,
    pub normalized_title: String,
    pub title_fingerprint: String,
    pub content_hash: String,
    /// Extracted/feed-shipped full article text; `None` = summary
    /// only (extraction is opt-in enrichment, never assumed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub full_text: Option<String>,
    /// `json-ld` | `source-selector` | `dom-scoring` | `feed-content`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extraction_method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extracted_at_ms: Option<u128>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub full_text_word_count: usize,
    /// SimHash-64 over title+body (see [`crate::simhash`]); `None`
    /// when the body is too short to fingerprint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simhash: Option<u64>,
    #[serde(default)]
    pub review_state: ReviewState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewed_ms: Option<u128>,
    /// Last editorial update (0 = never edited after ingest).
    #[serde(default)]
    pub updated_ms: u128,
    /// Optimistic-concurrency version, bumped on every edit/review.
    #[serde(default = "one_version")]
    pub version: u64,
    /// Scheduled publication: a Published article stays invisible
    /// publicly until this time (editorial embargo).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub publish_at_ms: Option<u128>,
    /// Scheduled expiry (wave 16): a Published article stops being
    /// public at this time (time-boxed notices, stale alerts)
    /// without an editor having to hide it by hand.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire_at_ms: Option<u128>,
    /// Bounded editorial audit trail (newest last, capped).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub edit_history: Vec<EditEvent>,
}

/// One editorial audit entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EditEvent {
    pub at_ms: u128,
    /// created | updated | review | hidden | featured | breaking |
    /// cluster-merge | cluster-split | scheduled | expiry-scheduled
    pub action: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

pub const MAX_EDIT_HISTORY: usize = 50;

fn push_history(article: &mut Article, at_ms: u128, action: &str, detail: Option<String>) {
    article.edit_history.push(EditEvent {
        at_ms,
        action: action.to_string(),
        detail,
    });
    if article.edit_history.len() > MAX_EDIT_HISTORY {
        let excess = article.edit_history.len() - MAX_EDIT_HISTORY;
        article.edit_history.drain(..excess);
    }
}

fn one_version() -> u64 { 1 }

fn is_zero(n: &usize) -> bool {
    *n == 0
}

fn urgency_markers() -> &'static [&'static str] {
    static TABLE: std::sync::OnceLock<Vec<&'static str>> =
        std::sync::OnceLock::new();
    TABLE.get_or_init(|| vec![
    "breaking", "urgent", unified_core::encoded_text::dw("7d1c7d027d097c21"), unified_core::encoded_text::dw("7c247c2d7d147e29"), unified_core::encoded_text::dw("7d0d7e297f367c237e29"), unified_core::encoded_text::dw("7d0b7d0d7d14857c247c2d7d147e29"),
    ])
}

impl Article {
    /// Build a stored article from a parsed item. `Err` = rejected item
    /// (unusable URL, title too short), counted by the pipeline (§53).
    pub fn from_item(item: &NewsItem, meta: &FeedMeta) -> Result<Article, String> {
        let title = item.title.trim().to_string();
        if title.chars().count() < 6 {
            return Err(format!("rejected: title too short {title:?}"));
        }
        let (normalized_url, canonical_url) = canonicalize_url(&item.link)?;
        let summary: String = item.summary.chars().take(600).collect();
        let full_text: Option<String> = item
            .full_text
            .as_deref()
            .map(|t| t.trim().chars().take(200_000).collect::<String>())
            .filter(|t| word_count(t) >= 30);
        // Classification sees the opening of the body too when the
        // feed shipped one (province/topic signal lives there).
        let classify_text = match &full_text {
            Some(body) => format!("{summary} {}", body.chars().take(1000).collect::<String>()),
            None => summary.clone(),
        };
        let cls = classify_article(
            meta.category_key.as_deref(),
            meta.scope.as_deref(),
            &meta.feed_url,
            &title,
            &classify_text,
        );
        let source_name = if !meta.source_name.is_empty() {
            meta.source_name.clone()
        } else if !item.source.is_empty() {
            item.source.clone()
        } else {
            canonical_url.clone()
        };
        let norm_title = normalized_title(&title);
        let fingerprint = title_fingerprint(
            &norm_title,
            item.published_ms.unwrap_or(item.fetched_ms as i64),
        );
        let lower_title = title.to_lowercase();
        // Provisional only: ingest re-decides with the full Go §164
        // score (corroboration, run cap, bulk-stream guard).
        let is_breaking = cls.category_ids().iter().any(|c| c == "breaking")
            || urgency_markers().iter().any(|m| lower_title.contains(m));
        let safety_category = cls
            .categories
            .iter()
            .filter(|c| c.origin == "RULE")
            .max_by(|a, b| a.confidence.partial_cmp(&b.confidence).unwrap_or(std::cmp::Ordering::Equal))
            .filter(|c| c.id == "security" || c.id == "disasters")
            .map(|c| c.id.clone());
        let opportunity = extract_opportunity(
            meta.category_key.as_deref(),
            &title,
            &summary,
            item.fetched_ms as i64,
        );
        let body_simhash =
            simhash::simhash(&title, full_text.as_deref().unwrap_or(&summary));
        Ok(Article {
            // Go: StableID("art", canonicalURL+feedID); feed identity here
            // is the feed URL (empty for ad-hoc parses).
            id: stable_id("art", &format!("{canonical_url}{}", meta.feed_url)),
            title,
            summary,
            original_url: item.link.clone(),
            canonical_url: canonical_url.clone(),
            normalized_url,
            source_id: stable_id("src", &source_name)[..16].to_string(),
            source_name,
            category_ids: cls.category_ids(),
            province_id: cls.province_id,
            language: detect_language(
                meta.language.as_deref().unwrap_or(""),
                &item.title,
                &item.summary,
            ),
            // A publish time far in the future is a broken feed
            // clock, not an embargo: drop it, keep discovery time.
            published_ms: item.published_ms.filter(|p| {
                *p <= item.fetched_ms as i64 + 48 * 3600 * 1000
            }),
            discovered_ms: item.fetched_ms,
            image_url: item
                .image_url
                .clone()
                .filter(|u| u.starts_with("http://") || u.starts_with("https://")),
            author: item
                .author
                .as_deref()
                .map(|a| a.trim().chars().take(200).collect::<String>())
                .filter(|a| !a.is_empty()),
            // GUIDs are identity: trim and bound them so a padded or
            // flood-length guid cannot split/merge dedup identity.
            guid: item
                .guid
                .as_deref()
                .map(|g| g.trim().chars().take(512).collect::<String>())
                .filter(|g| !g.is_empty()),
            // Fresh cluster keyed by fingerprint; ingest may reassign
            // to an existing near-duplicate cluster. A short/generic
            // title (<4 tokens, e.g. a daily briefing slug) is not
            // story identity (wave 13): key its cluster by URL too,
            // so unrelated generic-titled items never share one.
            cluster_id: stable_id(
                "cluster",
                &if norm_title.split_whitespace().count() >= 4 {
                    fingerprint.clone()
                } else {
                    format!("{fingerprint}|{canonical_url}")
                },
            ),
            is_breaking,
            breaking_score: 0.0,
            safety_category,
            opportunity,
            hidden: false,
            featured: false,
            normalized_title: norm_title.clone(),
            title_fingerprint: fingerprint,
            content_hash: content_hash(&norm_title, &item.summary),
            extraction_method: if full_text.is_some() {
                Some(
                    item.extraction_method
                        .clone()
                        .unwrap_or_else(|| "feed-content".to_string()),
                )
            } else {
                None
            },
            extracted_at_ms: full_text.as_ref().map(|_| item.fetched_ms),
            full_text_word_count: full_text.as_deref().map(word_count).unwrap_or(0),
            simhash: body_simhash,
            full_text,
            review_state: ReviewState::Published,
            review_note: None,
            reviewed_ms: None,
            updated_ms: 0,
            version: 1,
            publish_at_ms: None,
            expire_at_ms: None,
            edit_history: Vec::new(),
        })
    }

    /// Visible on the public API: published and not editorially hidden.
    pub fn is_public(&self) -> bool {
        self.is_public_at(unified_core::now_ms())
    }

    /// Public visibility at a given time (scheduled embargo aware).
    pub fn is_public_at(&self, now_ms: u128) -> bool {
        !self.hidden
            && self.review_state == ReviewState::Published
            && self.publish_at_ms.map(|at| now_ms >= at).unwrap_or(true)
            && self.expire_at_ms.map(|at| now_ms < at).unwrap_or(true)
    }

    pub fn primary_category(&self) -> &str {
        self.category_ids.first().map(|s| s.as_str()).unwrap_or("afghanistan")
    }

    /// Best body available for fingerprinting/search: full text when
    /// extracted, otherwise the summary.
    pub fn body_text(&self) -> &str {
        self.full_text.as_deref().unwrap_or(&self.summary)
    }

    /// Stored fingerprint, recomputed for rows persisted before
    /// SimHash existed (or after a body change).
    pub fn body_simhash(&self) -> Option<u64> {
        self.simhash.or_else(|| simhash::simhash(&self.title, self.body_text()))
    }
}

/// How an article joined an existing story cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClusterVia {
    Title,
    Body,
    CrossLanguage,
}

/// Outcome of attaching extracted full text to a stored article.
#[derive(Debug, Clone, PartialEq)]
pub struct AttachOutcome {
    pub article_id: String,
    pub method: String,
    pub word_count: usize,
    /// Set when the newly-fingerprinted article turned out to be
    /// coverage of an existing story and moved into its cluster
    /// (only singleton clusters move; established clusters are
    /// never merged retroactively).
    pub reclustered_to: Option<String>,
    /// Set when the updated row could not be persisted.
    pub persist_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IngestReport {
    pub seen: usize,
    pub inserted: usize,
    pub duplicates_url: usize,
    pub duplicates_title: usize,
    pub rejected: usize,
    /// Inserted articles that joined a pre-existing story cluster.
    pub clustered: usize,
    /// Of those, joined via body SimHash+Jaccard (not the title):
    /// same wire story under a rewritten headline.
    #[serde(default)]
    pub clustered_body: usize,
    /// Of those, joined via the cross-language anchor bridge
    /// (fa/ps/en coverage of one story: province + event + numbers).
    #[serde(default)]
    pub clustered_cross_language: usize,
    /// Same-source repost carrying an already-seen feed GUID.
    #[serde(default)]
    pub duplicates_guid: usize,
    /// Articles flagged breaking by the §164 score in this run.
    #[serde(default)]
    pub breaking_flagged: usize,
    /// Set when the file-backed store could not persist this
    /// ingest: `inserted` counts in-memory articles that will NOT
    /// survive a restart. Callers must surface this as a failure,
    /// never as a successful ingest (wave 21: this used to be
    /// silently swallowed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persist_error: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StoreStats {
    pub total: usize,
    pub clusters: usize,
    pub sources: usize,
    pub breaking: usize,
    pub hidden: usize,
    pub featured: usize,
    pub opportunities: usize,
    #[serde(default)]
    pub with_full_text: usize,
    #[serde(default)]
    pub published: usize,
    #[serde(default)]
    pub pending_review: usize,
    #[serde(default)]
    pub rejected: usize,
    #[serde(default)]
    pub archived: usize,
    pub newest_ms: u128,
    pub oldest_ms: u128,
    pub by_language: std::collections::HashMap<String, usize>,
    pub by_category: std::collections::HashMap<String, usize>,
    pub by_province: std::collections::HashMap<String, usize>,
}

/// One editorial duplicate-warning hit (see
/// [`NewsDb::editorial_duplicates`]).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DuplicateCandidate {
    pub article_id: String,
    pub title: String,
    pub source_name: String,
    pub cluster_id: String,
    pub review_state: String,
    /// `same_url` | `same_title` | `near_title`
    pub reason: String,
    pub score: f64,
}

/// Manual editorial create input (see [`NewsDb::create_article`]).
#[derive(Debug, Clone, Default)]
pub struct ArticleInput {
    pub title: String,
    pub summary: Option<String>,
    pub original_url: String,
    pub source_name: Option<String>,
    pub category_id: Option<String>,
    pub province_id: Option<String>,
    pub language: Option<String>,
    pub image_url: Option<String>,
    pub author: Option<String>,
    pub full_text: Option<String>,
    pub published_ms: Option<i64>,
    pub review_state: Option<ReviewState>,
    pub featured: Option<bool>,
    pub is_breaking: Option<bool>,
    pub publish_at_ms: Option<u128>,
    pub expire_at_ms: Option<u128>,
}

/// Editorial patch; `None` = leave unchanged. `province_id:
/// Some(None)` clears the province (same for image/author/full_text).
#[derive(Debug, Clone, Default)]
pub struct ArticlePatch {
    pub title: Option<String>,
    pub summary: Option<String>,
    pub category_id: Option<String>,
    pub province_id: Option<Option<String>>,
    pub language: Option<String>,
    pub image_url: Option<Option<String>>,
    pub author: Option<Option<String>>,
    pub full_text: Option<Option<String>>,
    pub featured: Option<bool>,
    pub is_breaking: Option<bool>,
    pub hidden: Option<bool>,
    /// Outer None = unchanged; Some(None) clears the schedule.
    pub publish_at_ms: Option<Option<u128>>,
    /// Outer None = unchanged; Some(None) clears the expiry.
    pub expire_at_ms: Option<Option<u128>>,
}

#[derive(Debug, Default)]
pub struct NewsDb {
    pub articles: Vec<Article>,
    path: Option<PathBuf>,
    /// Last persistence failure, if any (cleared by the next
    /// successful write). Mutators keep the in-memory change but
    /// record the failure here instead of swallowing it, so a
    /// caller can tell "stored" from "only in RAM".
    last_persist_error: Option<String>,
}

impl NewsDb {
    pub fn new() -> Self {
        Self::default()
    }

    /// Open (or create on first write) a JSONL store. Missing file =
    /// empty store; a corrupt line is an error naming the line, so data
    /// loss is never silent. Later lines upsert by `id`.
    pub fn open(path: &Path) -> Result<NewsDb, String> {
        // Read under the writer lock so a concurrent append/compact
        // in another process cannot hand us a torn snapshot.
        let _lock = crate::persist::FileLock::acquire(path)
            .map_err(|e| format!("news db lock {}: {e}", path.display()))?;
        let mut db = NewsDb {
            articles: Vec::new(),
            path: Some(path.to_path_buf()),
            last_persist_error: None,
        };
        let raw = match std::fs::read_to_string(path) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(db),
            Err(e) => return Err(format!("news db read {}: {e}", path.display())),
        };
        let lines: Vec<&str> = raw.lines().collect();
        let last_content = lines.iter().rposition(|l| !l.trim().is_empty());
        for (i, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Article>(line) {
                Ok(article) => db.upsert(article),
                Err(e) => {
                    // A torn final line is a crash mid-append: the
                    // rest of the store is intact, so recover it
                    // instead of bricking the whole database.
                    // Corruption anywhere earlier is still an error.
                    if Some(i) == last_content && !raw.ends_with('\n') {
                        break;
                    }
                    return Err(format!(
                        "news db decode {} line {}: {e}",
                        path.display(),
                        i + 1
                    ));
                }
            }
        }
        Ok(db)
    }

    fn upsert(&mut self, article: Article) {
        if let Some(slot) = self.articles.iter_mut().find(|a| a.id == article.id) {
            *slot = article;
        } else {
            self.articles.push(article);
        }
    }

    fn append_lines(&self, articles: &[Article]) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        if articles.is_empty() {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("news db mkdir {}: {e}", parent.display()))?;
            }
        }
        // Serialize appends across processes: two writers appending
        // JSONL at once can interleave bytes mid-line and corrupt
        // both rows.
        let _lock = crate::persist::FileLock::acquire(path)
            .map_err(|e| format!("news db lock {}: {e}", path.display()))?;
        // Repair phase, on a read+write handle — deliberately NOT
        // append mode. An append handle on Windows carries
        // FILE_APPEND_DATA without GENERIC_WRITE, and set_len
        // (SetEndOfFile) on it is denied, so truncating a torn
        // tail through the append handle works on Unix and fails
        // on Windows. The append itself happens below on a real
        // append handle, after this one is closed, so EOF
        // positioning stays atomic; the file lock above is held
        // across both phases.
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| format!("news db open {}: {e}", path.display()))?;
        // A crash mid-append leaves a torn final line with no
        // newline; appending directly would merge the next row
        // into it, and merely terminating it would leave a corrupt
        // line that bricks the next open(). Truncate a final line
        // that does not parse as an article; terminate one that
        // does (complete row, missing newline only) by prefixing
        // the appended batch with the missing newline.
        let mut prefix = "";
        use std::io::{Read, Seek, SeekFrom};
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        if len > 0 {
            let mut last = [0u8; 1];
            let torn = file.seek(SeekFrom::End(-1)).is_ok()
                && file.read_exact(&mut last).is_ok()
                && last[0] != b'\n';
            if torn {
                // Inspect the tail (bounded: one article line is
                // well under 4 MiB) to find the final line start.
                let tail_len = len.min(4 * 1024 * 1024);
                let tail_start = len - tail_len;
                let mut tail = vec![0u8; tail_len as usize];
                let read_ok = file.seek(SeekFrom::Start(tail_start)).is_ok()
                    && file.read_exact(&mut tail).is_ok();
                let line_start = if read_ok {
                    tail.iter().rposition(|b| *b == b'\n')
                        .map(|i| tail_start + i as u64 + 1)
                        .or(if tail_start == 0 { Some(0) } else { None })
                } else {
                    None
                };
                match line_start {
                    Some(start) => {
                        let final_line = &tail[(start - tail_start) as usize..];
                        let parses = std::str::from_utf8(final_line)
                            .map(|text| serde_json::from_str::<Article>(text).is_ok())
                            .unwrap_or(false);
                        if parses {
                            prefix = "\n";
                        } else {
                            file.set_len(start)
                                .map_err(|e| format!("news db truncate torn line: {e}"))?;
                        }
                    }
                    // Final line longer than the tail window: just
                    // terminate it; open() judges it from there.
                    None => {
                        prefix = "\n";
                    }
                }
            }
        }
        // Close the repair handle before appending (Windows
        // sharing: our own open handle must not be in the way),
        // then append the whole batch in one write on an append
        // handle so rows cannot interleave mid-line.
        drop(file);
        let mut batch = String::from(prefix);
        for article in articles {
            let line = serde_json::to_string(article)
                .map_err(|e| format!("news db encode: {e}"))?;
            batch.push_str(&line);
            batch.push('\n');
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map_err(|e| format!("news db open {}: {e}", path.display()))?;
        file.write_all(batch.as_bytes())
            .map_err(|e| format!("news db write: {e}"))?;
        // Durability: an acknowledged ingest survives a crash.
        // This also flushes the torn-tail truncation above.
        file.sync_data()
            .map_err(|e| format!("news db sync: {e}"))?;
        Ok(())
    }

    /// Record a persistence outcome: success clears any earlier
    /// failure, failure is kept for [`NewsDb::persist_error`].
    fn record_persist(&mut self, result: Result<(), String>) -> Option<String> {
        match result {
            Ok(()) => {
                self.last_persist_error = None;
                None
            }
            Err(e) => {
                self.last_persist_error = Some(e.clone());
                Some(e)
            }
        }
    }

    /// The backing JSONL path, when file-backed.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Last persistence failure not yet healed by a successful
    /// write. `Some` means recent changes exist only in memory.
    pub fn persist_error(&self) -> Option<&str> {
        self.last_persist_error.as_deref()
    }

    pub fn len(&self) -> usize {
        self.articles.len()
    }

    pub fn is_empty(&self) -> bool {
        self.articles.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Article> {
        self.articles.iter().find(|a| a.id == id)
    }

    /// Ingest parsed items from one feed. Persists inserted articles
    /// (and any cluster reassignment) when backed by a file.
    pub fn ingest_items(&mut self, items: Vec<NewsItem>, meta: &FeedMeta) -> IngestReport {
        let mut report = IngestReport::default();
        let run_items = items.len();
        let mut to_persist: Vec<Article> = Vec::new();
        // Identity indexes built once per batch (the per-item linear
        // scans made large-pack ingest quadratic in store size).
        let mut seen_canonical: HashSet<String> =
            self.articles.iter().map(|a| a.canonical_url.clone()).collect();
        let mut seen_guids: HashSet<(String, String)> = self
            .articles
            .iter()
            .filter_map(|a| a.guid.clone().map(|g| (a.source_id.clone(), g)))
            .collect();
        let mut fingerprint_index: std::collections::HashMap<String, (String, String)> =
            std::collections::HashMap::new();
        for a in &self.articles {
            fingerprint_index
                .entry(a.title_fingerprint.clone())
                .or_insert_with(|| (a.source_id.clone(), a.cluster_id.clone()));
        }
        // Exact content identity per source (wave 13): a repost
        // under a generic/short title and a fresh URL is still a
        // duplicate when title+summary hash matches and the summary
        // is substantial enough to carry identity.
        let mut seen_content: HashSet<(String, String)> = self
            .articles
            .iter()
            .filter(|a| a.summary.trim().chars().count() >= 40)
            .map(|a| (a.source_id.clone(), a.content_hash.clone()))
            .collect();
        let mut cluster_sources: std::collections::HashMap<String, HashSet<String>> =
            std::collections::HashMap::new();
        for a in &self.articles {
            cluster_sources
                .entry(a.cluster_id.clone())
                .or_default()
                .insert(a.source_id.clone());
        }
        for item in &items {
            report.seen += 1;
            let mut article = match Article::from_item(item, meta) {
                Ok(a) => a,
                Err(_) => {
                    report.rejected += 1;
                    continue;
                }
            };
            if seen_canonical.contains(&article.canonical_url) {
                report.duplicates_url += 1;
                continue;
            }
            // GUID identity is per-feed: the same GUID from the same
            // source is a repost even when the URL was rewritten;
            // another source reusing a GUID string is not a duplicate.
            if let Some(guid) = article.guid.as_deref().filter(|g| !g.is_empty()) {
                if seen_guids.contains(&(article.source_id.clone(), guid.to_string())) {
                    report.duplicates_guid += 1;
                    continue;
                }
            }
            if article.summary.trim().chars().count() >= 40
                && seen_content.contains(&(article.source_id.clone(), article.content_hash.clone()))
            {
                report.duplicates_title += 1;
                continue;
            }
            // Exact title fingerprint: same source = repost duplicate;
            // another source = coverage of the same story (cluster).
            // Only for titles with >=4 tokens (wave 13): generic
            // short titles repeat across unrelated stories and must
            // neither drop nor cluster them.
            let fingerprint_match = if article.normalized_title.split_whitespace().count() >= 4 {
                fingerprint_index.get(&article.title_fingerprint).cloned()
            } else {
                None
            };
            if let Some((source_id, cluster_id)) = fingerprint_match {
                if source_id == article.source_id {
                    report.duplicates_title += 1;
                    continue;
                }
                article.cluster_id = cluster_id;
                report.clustered += 1;
            } else if let Some((cluster_id, via)) = self.near_duplicate_cluster(&article) {
                article.cluster_id = cluster_id;
                report.clustered += 1;
                match via {
                    ClusterVia::Body => report.clustered_body += 1,
                    ClusterVia::CrossLanguage => report.clustered_cross_language += 1,
                    ClusterVia::Title => {}
                }
            }
            // Breaking decision (Go §164): full score with cluster
            // corroboration, per-run cap and bulk-stream guard. An
            // urgency word alone no longer flags a story.
            let distinct_sources = {
                let mut set: HashSet<&str> = cluster_sources
                    .get(&article.cluster_id)
                    .map(|s| s.iter().map(|x| x.as_str()).collect())
                    .unwrap_or_default();
                set.insert(article.source_id.as_str());
                set.len()
            };
            let signals = crate::pipeline::BreakingSignals {
                official_realtime: meta.official_realtime,
                priority: meta.priority,
                scope: meta.scope.clone().unwrap_or_default(),
                safety_category: article.safety_category.clone().unwrap_or_default(),
                recent_publish: article
                    .published_ms
                    .map(|pub_ms| article.discovered_ms as i64 - pub_ms < 45 * 60 * 1000)
                    .unwrap_or(false),
                distinct_sources,
                urgency_marker: crate::pipeline::has_urgency_marker(&format!(
                    "{} {}",
                    article.title, article.summary
                )),
            };
            let (flag, score, _reasons) = crate::pipeline::decide_breaking(
                &signals,
                run_items,
                report.breaking_flagged,
                2,
            );
            article.is_breaking = flag;
            article.breaking_score = score;
            if flag {
                report.breaking_flagged += 1;
            }
            report.inserted += 1;
            seen_canonical.insert(article.canonical_url.clone());
            if let Some(guid) = &article.guid {
                if !guid.is_empty() {
                    seen_guids.insert((article.source_id.clone(), guid.clone()));
                }
            }
            fingerprint_index
                .entry(article.title_fingerprint.clone())
                .or_insert_with(|| (article.source_id.clone(), article.cluster_id.clone()));
            if article.summary.trim().chars().count() >= 40 {
                seen_content.insert((article.source_id.clone(), article.content_hash.clone()));
            }
            cluster_sources
                .entry(article.cluster_id.clone())
                .or_default()
                .insert(article.source_id.clone());
            to_persist.push(article.clone());
            self.articles.push(article);
        }
        // Persistence failure keeps the in-memory ingest but is
        // reported on the report (and the db), never swallowed:
        // `inserted` without durability is not a successful ingest.
        let result = self.append_lines(&to_persist);
        report.persist_error = self.record_persist(result);
        report
    }

    /// Newest-first scan of the last 300 articles for a near-duplicate
    /// title (Go `nearDupScanLimit`), 36h window on discovery time;
    /// when titles do not match, body SimHash+Jaccard over cluster
    /// representatives (48h) catches wire republication under a
    /// rewritten headline; finally the cross-language anchor bridge
    /// (province + event type + shared numbers) joins fa/ps/en
    /// coverage of one story that shares no tokens across scripts.
    fn near_duplicate_cluster(&self, article: &Article) -> Option<(String, ClusterVia)> {
        let window_start = article.discovered_ms.saturating_sub(36 * 3600 * 1000);
        let my_text = format!("{} {}", article.title, article.summary);
        let my_provinces = crate::opml::provinces_in(&my_text);
        let my_nums = simhash::numeric_anchors(&my_text);
        // Best match, not first match: when two live stories share
        // vocabulary (two Herat floods), the candidate joins the
        // cluster it most resembles; ties go to the newest seed.
        let mut best: Option<(f64, f64, u128, String)> = None;
        for seed in self.articles.iter().rev().take(300) {
            if seed.discovered_ms < window_start || seed.id == article.id {
                continue;
            }
            let (shared, containment, jaccard) =
                title_similarity(&article.normalized_title, &seed.normalized_title);
            if shared < 4 || containment < 0.5 {
                continue;
            }
            // Anchor-conflict veto (wave 15, labelled sample):
            // headlines that differ only in province and/or figures
            // ("explosion in Kandahar, 5 killed" vs "explosion in
            // Kabul, 7 killed") share most tokens but are different
            // events. Disjoint provinces, or disjoint numeric
            // anchors on both sides, veto the title match. An
            // updated toll still shares its other figures, so real
            // updates are not vetoed.
            let seed_text = format!("{} {}", seed.title, seed.summary);
            let seed_provinces = crate::opml::provinces_in(&seed_text);
            if !my_provinces.is_empty()
                && !seed_provinces.is_empty()
                && !my_provinces.iter().any(|p| seed_provinces.contains(p))
            {
                continue;
            }
            let seed_nums = simhash::numeric_anchors(&seed_text);
            let shared_nums = my_nums.intersection(&seed_nums).count();
            if !my_nums.is_empty() && !seed_nums.is_empty() && shared_nums == 0 {
                continue;
            }
            // Primary tier: containment >= 0.6 (Go gate). Second
            // tier (wave 15): containment >= 0.5 plus a shared
            // numeric anchor, scored below any primary match, for
            // rewritten headlines that keep the figures.
            let score = if containment >= 0.6 {
                containment
            } else if shared_nums >= 1 {
                containment - 0.25
            } else {
                continue;
            };
            let cand = (score, jaccard, seed.discovered_ms, seed.cluster_id.clone());
            if best.as_ref().map(|b| cand.0 > b.0 || (cand.0 == b.0 && cand.1 > b.1)).unwrap_or(true) {
                best = Some(cand);
            }
        }
        if let Some(best) = best {
            return Some((best.3, ClusterVia::Title));
        }
        if let Some(hash) = article.body_simhash() {
            if let Some(cluster_id) = self.body_cluster_match(
                &article.title,
                article.body_text(),
                hash,
                article.discovered_ms,
                None,
            ) {
                return Some((cluster_id, ClusterVia::Body));
            }
        }
        self.cross_language_cluster(article)
            .map(|cluster_id| (cluster_id, ClusterVia::CrossLanguage))
    }

    /// Cross-language coverage match: different language, shared
    /// place (province or regional gazetteer) + event/topic +
    /// numeric evidence (see [`simhash::cross_language_match`]).
    /// 36h discovery window; when both publish times are known they
    /// must be within 24h (same numbers a week apart = another event).
    fn cross_language_cluster(&self, article: &Article) -> Option<String> {
        let my_text = format!("{} {}", article.title, article.summary);
        let provinces = crate::opml::provinces_in(&my_text);
        // Cheap prefilter before the 300-seed scan: without a place,
        // an event anchor and a number this article can never pass
        // the gate (wave 15 widened places beyond provinces, so the
        // old province-only early return no longer applies).
        if (provinces.is_empty() && simhash::place_anchors(&my_text).is_empty())
            || simhash::event_anchors(&my_text).is_empty()
            || simhash::numeric_anchors(&my_text).is_empty()
        {
            return None;
        }
        let window_start = article.discovered_ms.saturating_sub(36 * 3600 * 1000);
        let mut best: Option<(f64, u128, String)> = None;
        for seed in self.articles.iter().rev().take(300) {
            if seed.discovered_ms < window_start
                || seed.id == article.id
                || seed.language == article.language
            {
                continue;
            }
            if let (Some(a), Some(b)) = (article.published_ms, seed.published_ms) {
                if (a - b).abs() > 24 * 3600 * 1000 {
                    continue;
                }
            }
            let seed_provinces = crate::opml::provinces_in(&format!(
                "{} {}", seed.title, seed.summary));
            let Some(score) = simhash::cross_language_match(
                &article.title, &article.summary, &article.language, &provinces,
                &seed.title, &seed.summary, &seed.language, &seed_provinces,
            ) else {
                continue;
            };
            let cand = (score, seed.discovered_ms, seed.cluster_id.clone());
            if best.as_ref().map(|b| cand.0 > b.0).unwrap_or(true) {
                best = Some(cand);
            }
        }
        best.map(|(_, _, cluster_id)| cluster_id)
    }

    /// Body-level story match against cluster *representatives*
    /// (earliest article per cluster in the 48h window, last 600
    /// articles scanned) — comparing to representatives only, never
    /// chaining member-to-member (A~B, B~C, A≁C must not merge).
    /// SimHash Hamming is the cheap prefilter; exact shingle
    /// Jaccard/containment confirms (see [`crate::simhash`]).
    fn body_cluster_match(
        &self,
        title: &str,
        body: &str,
        hash: u64,
        discovered_ms: u128,
        exclude_cluster: Option<&str>,
    ) -> Option<String> {
        let window_start = discovered_ms.saturating_sub(48 * 3600 * 1000);
        let mut reps: std::collections::HashMap<&str, &Article> = std::collections::HashMap::new();
        for seed in self.articles.iter().rev().take(600) {
            if seed.discovered_ms < window_start
                || Some(seed.cluster_id.as_str()) == exclude_cluster
            {
                continue;
            }
            let entry = reps.entry(seed.cluster_id.as_str()).or_insert(seed);
            if seed.discovered_ms < entry.discovered_ms {
                *entry = seed;
            }
        }
        let my_shingles = simhash::shingles(title, body);
        let mut best: Option<(f64, String)> = None;
        for rep in reps.values() {
            let Some(rep_hash) = rep.body_simhash() else { continue };
            let ham = simhash::hamming(hash, rep_hash);
            if ham > simhash::CANDIDATE_HAMMING {
                continue;
            }
            let rep_shingles = simhash::shingles(&rep.title, rep.body_text());
            let jac = simhash::jaccard(&my_shingles, &rep_shingles);
            let cont = simhash::containment(&my_shingles, &rep_shingles);
            let tokens =
                simhash::token_containment(title, body, &rep.title, rep.body_text());
            if !simhash::same_story_gate_tokens(ham, jac, cont, tokens) {
                continue;
            }
            // Anchor-conflict veto (wave 15): near-identical wire
            // text (Jaccard >= 0.60) with edited figures is an
            // update of one story, but a merely similar body whose
            // provinces and/or figures are wholly disjoint is a
            // different event on the same topic.
            if jac < 0.60 {
                let my_text = format!("{title} {body}");
                let rep_text = format!("{} {}", rep.title, rep.body_text());
                let my_prov = crate::opml::provinces_in(&my_text);
                let rep_prov = crate::opml::provinces_in(&rep_text);
                if !my_prov.is_empty()
                    && !rep_prov.is_empty()
                    && !my_prov.iter().any(|p| rep_prov.contains(p))
                {
                    continue;
                }
                let my_nums = simhash::numeric_anchors(&my_text);
                let rep_nums = simhash::numeric_anchors(&rep_text);
                if !my_nums.is_empty()
                    && !rep_nums.is_empty()
                    && my_nums.is_disjoint(&rep_nums)
                {
                    continue;
                }
            }
            let score = jac + cont;
            if best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
                best = Some((score, rep.cluster_id.clone()));
            }
        }
        best.map(|(_, cluster_id)| cluster_id)
    }

    /// Attach extracted full text (opt-in enrichment result):
    /// stores body/method/word-count, recomputes the SimHash, and
    /// moves the article into an existing story cluster when the
    /// body proves it is coverage of that story and it currently
    /// sits alone. Persists the updated row. `None` = unknown id.
    pub fn attach_full_text(
        &mut self,
        id: &str,
        extracted: &ExtractedArticle,
        now_ms: u128,
    ) -> Option<AttachOutcome> {
        let idx = self.articles.iter().position(|a| a.id == id)?;
        let (title, discovered_ms, own_cluster) = {
            let a = &self.articles[idx];
            (a.title.clone(), a.discovered_ms, a.cluster_id.clone())
        };
        let hash = simhash::simhash(&title, &extracted.text);
        let singleton = self.cluster_coverage(&own_cluster) == 1;
        let reclustered_to = if singleton {
            hash.and_then(|h| {
                self.body_cluster_match(
                    &title,
                    &extracted.text,
                    h,
                    discovered_ms,
                    Some(&own_cluster),
                )
            })
        } else {
            None
        };
        let article = &mut self.articles[idx];
        article.full_text = Some(extracted.text.clone());
        article.extraction_method = Some(extracted.method.as_str().to_string());
        article.extracted_at_ms = Some(now_ms);
        article.full_text_word_count = extracted.word_count;
        article.simhash = hash;
        if article.author.is_none() {
            article.author = extracted.author.clone();
        }
        if article.image_url.is_none() {
            article.image_url = extracted.image_url.clone();
        }
        if let Some(cluster_id) = &reclustered_to {
            article.cluster_id = cluster_id.clone();
        }
        let snapshot = article.clone();
        let result = self.append_lines(&[snapshot]);
        let persist_error = self.record_persist(result);
        Some(AttachOutcome {
            article_id: id.to_string(),
            method: extracted.method.as_str().to_string(),
            word_count: extracted.word_count,
            reclustered_to,
            persist_error,
        })
    }


    pub fn cluster_articles(&self, cluster_id: &str) -> Vec<&Article> {
        let mut out: Vec<&Article> = self
            .articles
            .iter()
            .filter(|a| a.cluster_id == cluster_id)
            .collect();
        sort_newest(&mut out);
        out
    }

    pub fn cluster_coverage(&self, cluster_id: &str) -> usize {
        self.articles.iter().filter(|a| a.cluster_id == cluster_id).count()
    }

    /// Public coverage (hidden/unpublished members never leak counts).
    pub fn cluster_coverage_public(&self, cluster_id: &str) -> usize {
        self.articles
            .iter()
            .filter(|a| a.cluster_id == cluster_id && a.is_public())
            .count()
    }

    pub fn cluster_source_count_public(&self, cluster_id: &str) -> usize {
        self.articles
            .iter()
            .filter(|a| a.cluster_id == cluster_id && a.is_public())
            .map(|a| a.source_id.as_str())
            .collect::<HashSet<_>>()
            .len()
    }

    /// Distinct publishers covering a cluster (trending/breaking input;
    /// one source reposting is not corroboration).
    pub fn cluster_source_count(&self, cluster_id: &str) -> usize {
        self.articles
            .iter()
            .filter(|a| a.cluster_id == cluster_id)
            .map(|a| a.source_id.as_str())
            .collect::<HashSet<_>>()
            .len()
    }

    /// Cluster representative: featured first, then breaking, then the
    /// earliest report (the story's origin), for cluster headlines.
    pub fn cluster_representative(&self, cluster_id: &str) -> Option<&Article> {
        self.articles
            .iter()
            .filter(|a| a.cluster_id == cluster_id && a.is_public())
            .max_by(|a, b| {
                a.featured.cmp(&b.featured)
                    .then(a.is_breaking.cmp(&b.is_breaking))
                    .then(b.discovered_ms.cmp(&a.discovered_ms))
            })
    }

    // -- Editorial surface (admin article PATCH equivalent) ----------

    fn editorial_update(&mut self, id: &str, action: &str, f: impl Fn(&mut Article)) -> bool {
        let Some(article) = self.articles.iter_mut().find(|a| a.id == id) else {
            return false;
        };
        f(article);
        push_history(article, unified_core::now_ms(), action, None);
        article.version += 1;
        let snapshot = article.clone();
        let result = self.append_lines(&[snapshot]);
        self.record_persist(result);
        true
    }
    pub fn set_hidden(&mut self, id: &str, hidden: bool) -> bool {
        self.editorial_update(id, "hidden", |a| a.hidden = hidden)
    }
    pub fn set_featured(&mut self, id: &str, featured: bool) -> bool {
        self.editorial_update(id, "featured", |a| a.featured = featured)
    }
    pub fn set_breaking(&mut self, id: &str, breaking: bool) -> bool {
        self.editorial_update(id, "breaking", |a| a.is_breaking = breaking)
    }


    // -- Editorial CRUD / review lifecycle ---------------------------

    /// Create a manual article (starts `Pending`, invisible publicly
    /// until approved). `Err` on short title, bad/duplicate URL,
    /// unknown category/province/language.
    pub fn create_article(&mut self, input: &ArticleInput, now_ms: u128) -> Result<Article, String> {
        let title = input.title.trim().to_string();
        if title.chars().count() < 6 {
            return Err("title too short (min 6 chars)".into());
        }
        let (normalized_url, canonical_url) = canonicalize_url(&input.original_url)?;
        if self.articles.iter().any(|a| a.canonical_url == canonical_url) {
            return Err(format!("duplicate canonical_url {canonical_url}"));
        }
        if let Some(c) = &input.category_id {
            if category_ref(c).is_none() {
                return Err(format!("unknown category {c:?}"));
            }
        }
        if let Some(pr) = &input.province_id {
            if province_ref(pr).is_none() {
                return Err(format!("unknown province {pr:?}"));
            }
        }
        if let Some(l) = &input.language {
            if !["fa", "ps", "en"].contains(&l.as_str()) {
                return Err(format!("unsupported language {l:?} (fa|ps|en)"));
            }
        }
        if title.chars().count() > crate::MAX_TITLE_CHARS {
            return Err(format!("title too long (max {} chars)", crate::MAX_TITLE_CHARS));
        }
        if let Some(image) = &input.image_url {
            if !image.starts_with("http://") && !image.starts_with("https://") {
                return Err("image_url must be http(s)".into());
            }
        }
        if let Some(body) = &input.full_text {
            if !body.trim().is_empty() && word_count(body) < 30 {
                return Err("full_text too short (min 30 words)".into());
            }
            if body.chars().count() > crate::MAX_BODY_CHARS {
                return Err("full_text too long".into());
            }
        }
        if let (Some(publish), Some(expire)) = (input.publish_at_ms, input.expire_at_ms) {
            if expire <= publish {
                return Err("expire_at_ms must be after publish_at_ms".into());
            }
        }
        let item = NewsItem {
            title,
            link: input.original_url.clone(),
            summary: input.summary.clone().unwrap_or_default(),
            source: input.source_name.clone().unwrap_or_else(|| "Editorial".into()),
            category: "general".into(),
            fetched_ms: now_ms,
            guid: None,
            published_ms: input.published_ms,
            author: input.author.clone(),
            image_url: input.image_url.clone(),
            full_text: input.full_text.clone(),
            extraction_method: input.full_text.as_ref().map(|_| "editorial".to_string()),
        };
        let meta = FeedMeta {
            source_name: item.source.clone(),
            category_key: None,
            language: input.language.clone(),
            scope: None,
            feed_url: "editorial".into(),
            priority: 0,
            official_realtime: false,
        };
        let mut article = Article::from_item(&item, &meta)?;
        article.normalized_url = normalized_url;
        article.canonical_url = canonical_url;
        if let Some(c) = &input.category_id {
            article.category_ids.retain(|x| x != c);
            article.category_ids.insert(0, c.clone());
        }
        if input.province_id.is_some() {
            article.province_id = input.province_id.clone();
        }
        if let Some(l) = &input.language {
            article.language = l.clone();
        }
        article.review_state = input.review_state.unwrap_or(ReviewState::Pending);
        article.featured = input.featured.unwrap_or(false);
        article.is_breaking = input.is_breaking.unwrap_or(false);
        article.publish_at_ms = input.publish_at_ms;
        article.expire_at_ms = input.expire_at_ms;
        article.updated_ms = now_ms;
        push_history(&mut article, now_ms, "created", None);
        if input.publish_at_ms.is_some() {
            push_history(&mut article, now_ms, "scheduled", None);
        }
        if input.expire_at_ms.is_some() {
            push_history(&mut article, now_ms, "expiry-scheduled", None);
        }
        // Join an existing story cluster when it is coverage of one.
        if let Some((cluster_id, _)) = self.near_duplicate_cluster(&article) {
            article.cluster_id = cluster_id;
        }
        let snapshot = article.clone();
        self.articles.push(article);
        let result = self.append_lines(&[snapshot.clone()]);
        self.record_persist(result);
        Ok(snapshot)
    }

    /// Patch editable fields. `expected_version` (when given) is an
    /// optimistic-concurrency guard: mismatch = `Err("version conflict…")`.
    pub fn update_article(
        &mut self,
        id: &str,
        patch: &ArticlePatch,
        expected_version: Option<u64>,
        now_ms: u128,
    ) -> Result<Article, String> {
        let idx = self.articles.iter().position(|a| a.id == id)
            .ok_or_else(|| format!("article {id} not found"))?;
        if let Some(v) = expected_version {
            if self.articles[idx].version != v {
                return Err(format!(
                    "version conflict: expected {v}, current {}",
                    self.articles[idx].version
                ));
            }
        }
        if let Some(c) = &patch.category_id {
            if category_ref(c).is_none() {
                return Err(format!("unknown category {c:?}"));
            }
        }
        if let Some(Some(pr)) = &patch.province_id {
            if province_ref(pr).is_none() {
                return Err(format!("unknown province {pr:?}"));
            }
        }
        if let Some(l) = &patch.language {
            if !["fa", "ps", "en"].contains(&l.as_str()) {
                return Err(format!("unsupported language {l:?} (fa|ps|en)"));
            }
        }
        if let Some(t) = &patch.title {
            if t.trim().chars().count() < 6 {
                return Err("title too short (min 6 chars)".into());
            }
            if t.chars().count() > crate::MAX_TITLE_CHARS {
                return Err(format!("title too long (max {} chars)", crate::MAX_TITLE_CHARS));
            }
        }
        if let Some(Some(image)) = &patch.image_url {
            if !image.starts_with("http://") && !image.starts_with("https://") {
                return Err("image_url must be http(s)".into());
            }
        }
        if let Some(Some(body)) = &patch.full_text {
            if !body.trim().is_empty() && word_count(body) < 30 {
                return Err("full_text too short (min 30 words)".into());
            }
            if body.chars().count() > crate::MAX_BODY_CHARS {
                return Err("full_text too long".into());
            }
        }
        // Expiry must stay after the (possibly patched) publish time.
        let effective_publish = match &patch.publish_at_ms {
            Some(v) => *v,
            None => self.articles[idx].publish_at_ms,
        };
        let effective_expire = match &patch.expire_at_ms {
            Some(v) => *v,
            None => self.articles[idx].expire_at_ms,
        };
        if let (Some(publish), Some(expire)) = (effective_publish, effective_expire) {
            if expire <= publish {
                return Err("expire_at_ms must be after publish_at_ms".into());
            }
        }
        let a = &mut self.articles[idx];
        if let Some(t) = &patch.title { a.title = t.trim().to_string(); }
        if let Some(s) = &patch.summary { a.summary = s.chars().take(600).collect(); }
        if let Some(c) = &patch.category_id {
            a.category_ids.retain(|x| x != c);
            a.category_ids.insert(0, c.clone());
        }
        if let Some(pr) = &patch.province_id { a.province_id = pr.clone(); }
        if let Some(l) = &patch.language { a.language = l.clone(); }
        if let Some(v) = &patch.image_url { a.image_url = v.clone(); }
        if let Some(v) = &patch.author { a.author = v.clone(); }
        if let Some(v) = patch.featured { a.featured = v; }
        if let Some(v) = patch.is_breaking { a.is_breaking = v; }
        if let Some(v) = patch.hidden { a.hidden = v; }
        if let Some(v) = &patch.publish_at_ms { a.publish_at_ms = *v; }
        if let Some(v) = &patch.expire_at_ms { a.expire_at_ms = *v; }
        if let Some(v) = &patch.full_text {
            a.full_text = v.clone().filter(|t| word_count(t) >= 30);
            a.full_text_word_count = a.full_text.as_deref().map(word_count).unwrap_or(0);
            a.extraction_method = a.full_text.as_ref().map(|_| "editorial".to_string());
        }
        // Derived identity fields follow the edited text.
        a.normalized_title = normalized_title(&a.title);
        a.title_fingerprint = title_fingerprint(
            &a.normalized_title,
            a.published_ms.unwrap_or(a.discovered_ms as i64),
        );
        a.content_hash = content_hash(&a.normalized_title, &a.summary);
        a.simhash = simhash::simhash(&a.title, a.body_text());
        a.updated_ms = now_ms;
        a.version += 1;
        push_history(a, now_ms, "updated", None);
        if patch.publish_at_ms.is_some() {
            push_history(a, now_ms, "scheduled", None);
        }
        if patch.expire_at_ms.is_some() {
            push_history(a, now_ms, "expiry-scheduled", None);
        }
        let snapshot = a.clone();
        let result = self.append_lines(&[snapshot.clone()]);
        self.record_persist(result);
        Ok(snapshot)
    }

    /// Hard delete (editorial). Persists by compaction when file-backed.
    pub fn delete_article(&mut self, id: &str) -> bool {
        let before = self.articles.len();
        self.articles.retain(|a| a.id != id);
        if self.articles.len() == before {
            return false;
        }
        let result = self.compact();
        self.record_persist(result);
        true
    }

    /// One validated review transition; persists + bumps version.
    pub fn set_review_state(
        &mut self,
        id: &str,
        next: ReviewState,
        note: Option<String>,
        now_ms: u128,
    ) -> Result<Article, String> {
        let idx = self.articles.iter().position(|a| a.id == id)
            .ok_or_else(|| format!("article {id} not found"))?;
        let current = self.articles[idx].review_state;
        // Same-state with no new note is a true no-op: no version bump,
        // no reviewed timestamp churn (optimistic concurrency stays
        // meaningful for real edits).
        if current == next
            && (note.is_none() || note.as_deref() == self.articles[idx].review_note.as_deref())
        {
            return Ok(self.articles[idx].clone());
        }
        if !current.can_transition_to(next) {
            return Err(format!(
                "invalid review transition {} -> {}",
                current.as_str(),
                next.as_str()
            ));
        }
        let a = &mut self.articles[idx];
        a.review_state = next;
        if note.is_some() {
            a.review_note = note;
        }
        a.reviewed_ms = Some(now_ms);
        a.updated_ms = now_ms;
        a.version += 1;
        push_history(
            a,
            now_ms,
            "review",
            Some(format!("{} -> {}", current.as_str(), next.as_str())),
        );
        let snapshot = a.clone();
        let result = self.append_lines(&[snapshot.clone()]);
        self.record_persist(result);
        Ok(snapshot)
    }

    /// Bulk review: per-id outcomes, one bad id never aborts the batch.
    pub fn bulk_review(
        &mut self,
        ids: &[String],
        next: ReviewState,
        note: Option<String>,
        now_ms: u128,
    ) -> Vec<(String, Result<ReviewState, String>)> {
        // Duplicate ids in one batch apply once (first occurrence
        // wins); counting them twice would inflate `updated`.
        let mut seen = HashSet::new();
        ids.iter()
            .filter(|id| seen.insert((*id).clone()))
            .map(|id| {
                let r = self
                    .set_review_state(id, next, note.clone(), now_ms)
                    .map(|a| a.review_state);
                (id.clone(), r)
            })
            .collect()
    }

    /// Editorial merge: every member of `from` joins `into`.
    /// Returns moved count (0 = either cluster unknown).
    pub fn merge_clusters(&mut self, from: &str, into: &str) -> usize {
        if from == into
            || !self.articles.iter().any(|a| a.cluster_id == from)
            || !self.articles.iter().any(|a| a.cluster_id == into)
        {
            return 0;
        }
        let mut moved = Vec::new();
        for a in self.articles.iter_mut().filter(|a| a.cluster_id == from) {
            a.cluster_id = into.to_string();
            a.version += 1;
            push_history(a, unified_core::now_ms(), "cluster-merge", Some(into.to_string()));
            moved.push(a.clone());
        }
        let n = moved.len();
        let result = self.append_lines(&moved);
        self.record_persist(result);
        n
    }

    /// Split one article out of its cluster into a fresh singleton.
    /// Returns the new cluster id (`None` = unknown / already alone).
    pub fn split_from_cluster(&mut self, article_id: &str) -> Option<String> {
        let idx = self.articles.iter().position(|a| a.id == article_id)?;
        let old = self.articles[idx].cluster_id.clone();
        if self.cluster_coverage(&old) <= 1 {
            return None;
        }
        let new_id = stable_id("cluster", &format!("split:{article_id}:{}", self.articles[idx].version));
        let a = &mut self.articles[idx];
        a.cluster_id = new_id.clone();
        a.version += 1;
        push_history(a, unified_core::now_ms(), "cluster-split", Some(new_id.clone()));
        let snapshot = a.clone();
        let result = self.append_lines(&[snapshot]);
        self.record_persist(result);
        Some(new_id)
    }

    /// Editorial duplicate warning (wave 16): existing articles a
    /// proposed title/URL would duplicate or closely repeat, so an
    /// editor sees the collision before creating a second copy.
    /// Reasons: `same_url`, `same_title`, `near_title`. Sorted by
    /// score (1.0 = certain), capped at 10. `exclude_id` skips the
    /// article being edited.
    pub fn editorial_duplicates(
        &self,
        title: &str,
        url: Option<&str>,
        exclude_id: Option<&str>,
    ) -> Vec<DuplicateCandidate> {
        let norm = normalized_title(title);
        let canonical = url.and_then(|u| canonicalize_url(u).ok().map(|(_, c)| c));
        let mut out: Vec<DuplicateCandidate> = Vec::new();
        for a in &self.articles {
            if Some(a.id.as_str()) == exclude_id {
                continue;
            }
            let (reason, score) = if canonical.as_deref() == Some(a.canonical_url.as_str()) {
                ("same_url", 1.0)
            } else if !norm.is_empty() && norm == a.normalized_title {
                ("same_title", 0.95)
            } else {
                let (shared, containment, _) =
                    title_similarity(&norm, &a.normalized_title);
                if shared >= 4 && containment >= 0.6 {
                    ("near_title", containment)
                } else {
                    continue;
                }
            };
            out.push(DuplicateCandidate {
                article_id: a.id.clone(),
                title: a.title.clone(),
                source_name: a.source_name.clone(),
                cluster_id: a.cluster_id.clone(),
                review_state: a.review_state.as_str().to_string(),
                reason: reason.to_string(),
                score,
            });
        }
        out.sort_by(|x, y| {
            y.score.partial_cmp(&x.score).unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| x.article_id.cmp(&y.article_id))
        });
        out.truncate(10);
        out
    }

    /// Retention: drop articles discovered before `cutoff_ms`
    /// (breaking/featured kept when `keep_flagged`), persist by
    /// compaction. Returns how many were removed.
    pub fn prune_before(&mut self, cutoff_ms: u128, keep_flagged: bool) -> usize {
        let before = self.articles.len();
        self.articles.retain(|a| {
            a.discovered_ms >= cutoff_ms || (keep_flagged && (a.is_breaking || a.featured))
        });
        let removed = before - self.articles.len();
        if removed > 0 {
            let result = self.compact();
            self.record_persist(result);
        }
        removed
    }

    /// Store-wide counts for the editorial dashboard / health surface.
    pub fn stats(&self) -> StoreStats {
        let mut stats = StoreStats { total: self.articles.len(), ..Default::default() };
        let mut clusters = HashSet::new();
        for a in &self.articles {
            clusters.insert(a.cluster_id.as_str());
            if a.is_breaking { stats.breaking += 1; }
            if a.hidden { stats.hidden += 1; }
            if a.featured { stats.featured += 1; }
            if a.opportunity.is_some() { stats.opportunities += 1; }
            if a.full_text.is_some() { stats.with_full_text += 1; }
            match a.review_state {
                ReviewState::Pending => stats.pending_review += 1,
                ReviewState::Rejected => stats.rejected += 1,
                ReviewState::Archived => stats.archived += 1,
                ReviewState::Published => stats.published += 1,
            }
            *stats.by_language.entry(a.language.clone()).or_insert(0) += 1;
            *stats.by_category.entry(a.primary_category().to_string()).or_insert(0) += 1;
            if let Some(p) = &a.province_id {
                *stats.by_province.entry(p.clone()).or_insert(0) += 1;
            }
            stats.newest_ms = stats.newest_ms.max(a.discovered_ms);
            stats.oldest_ms = if stats.oldest_ms == 0 { a.discovered_ms } else { stats.oldest_ms.min(a.discovered_ms) };
        }
        stats.clusters = clusters.len();
        stats.sources = self.sources().len();
        stats
    }

    /// Rewrite the JSONL file compactly (one line per article),
    /// atomically via temp + rename.
    pub fn compact(&self) -> Result<(), String> {
        let Some(path) = &self.path else { return Ok(()) };
        let mut out = String::new();
        for article in &self.articles {
            out.push_str(&serde_json::to_string(article).map_err(|e| e.to_string())?);
            out.push('\n');
        }
        // Locked + atomic (unique temp, fsync, rename): a fixed
        // temp name let two compactors corrupt each other, and an
        // unlocked rename could lose a concurrent append.
        let _lock = crate::persist::FileLock::acquire(path)
            .map_err(|e| format!("news db lock {}: {e}", path.display()))?;
        crate::persist::atomic_write_locked(path, out.as_bytes())
            .map_err(|e| format!("news db compact {}: {e}", path.display()))
    }
}

pub fn sort_newest(articles: &mut Vec<&Article>) {
    articles.sort_by(|a, b| {
        b.discovered_ms
            .cmp(&a.discovered_ms)
            .then_with(|| b.id.cmp(&a.id))
    });
}

// ---------------------------------------------------------------------------
// Cursor pagination (contract: items + nextCursor, default 30, max 100)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QuerySort {
    #[default]
    Newest,
    Oldest,
    /// Search relevance: title hits > summary hits > recency.
    /// Cursor pagination is not defined for relevance (scores shift
    /// as new articles land); use limit-only pages.
    Relevance,
}

#[derive(Debug, Clone, Default)]
pub struct ArticleQuery {
    pub category_id: Option<String>,
    pub province_id: Option<String>,
    pub source_id: Option<String>,
    pub language: Option<String>,
    pub search: Option<String>,
    pub breaking_only: bool,
    pub since_ms: Option<u128>,
    pub until_ms: Option<u128>,
    pub cluster_id: Option<String>,
    pub has_image_only: bool,
    pub featured_only: bool,
    /// Editorial view: include hidden articles (public default: no).
    pub include_hidden: bool,
    /// Editorial view: include pending/rejected/archived.
    pub include_unpublished: bool,
    /// Editorial queue filter (implies include_unpublished).
    pub review_state: Option<ReviewState>,
    pub sort: QuerySort,
    pub limit: usize,
    pub cursor: Option<String>,
}

impl ArticleQuery {
    pub fn clamped_limit(&self) -> usize {
        if self.limit == 0 { 30 } else { self.limit.min(100) }
    }
}

#[derive(Debug, Clone)]
pub struct ArticlePage<'a> {
    pub items: Vec<&'a Article>,
    pub next_cursor: Option<String>,
}

/// Opaque cursor: hex of `"<discovered_ms>:<id>"` of the last item.
pub fn encode_cursor(article: &Article) -> String {
    format!("{}:{}", article.discovered_ms, article.id)
        .bytes()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub fn decode_cursor(cursor: &str) -> Result<(u128, String), String> {
    // A real cursor is hex of "<ms>:<id>" (well under 200 chars);
    // refuse unbounded input before decoding it (wave 12).
    if cursor.len() % 2 != 0 || cursor.len() > 512 {
        return Err("invalid cursor".into());
    }
    let mut bytes = Vec::new();
    let raw = cursor.as_bytes();
    for i in (0..raw.len()).step_by(2) {
        let hex = std::str::from_utf8(&raw[i..i + 2]).map_err(|_| "invalid cursor")?;
        bytes.push(u8::from_str_radix(hex, 16).map_err(|_| "invalid cursor")?);
    }
    let text = String::from_utf8(bytes).map_err(|_| "invalid cursor")?;
    let (ms, id) = text.split_once(':').ok_or("invalid cursor")?;
    if id.is_empty() || !ms.bytes().all(|b| b.is_ascii_digit()) {
        return Err("invalid cursor".into());
    }
    Ok((ms.parse().map_err(|_| "invalid cursor")?, id.to_string()))
}

impl NewsDb {
    pub fn query(&self, query: &ArticleQuery) -> Result<ArticlePage<'_>, String> {
        if query.sort == QuerySort::Relevance && query.cursor.is_some() {
            return Err("cursor is not supported for relevance sort".into());
        }
        // Token-AND search over folded title+summary+source+category,
        // so Persian queries, Arabic-spelling variants and multi-word
        // English queries all match regardless of word order.
        let parsed = query.search.as_deref().map(parse_search_query).unwrap_or_default();
        let tokens = &parsed.tokens;
        // Token match with fa/ps joining rules, word-boundary aware:
        // a token hits when a word equals it (or a spelling
        // alternative), starts with it (fa suffixes, en plurals:
        // flood -> floods), or an adjacent word pair joins to it
        // (spaced vs ZWNJ-joined spellings). Mid-word substrings no
        // longer match ("cat" in "category", "12" in "120" were
        // false positives).
        let field_hit = |field: &str, alternatives: &[String]| -> bool {
            let words: Vec<&str> = field
                .split(|c: char| !c.is_alphanumeric())
                .filter(|w| !w.is_empty())
                .collect();
            alternatives.iter().any(|alt| {
                let alt_len = alt.chars().count();
                words.iter().any(|w| {
                    *w == alt.as_str()
                        || (alt_len >= 3
                            && w.starts_with(alt.as_str())
                            && w.chars().count() - alt_len <= 3)
                }) || words.windows(2).any(|w| {
                    // Joined spelling (ZWNJ vs space): the token
                    // must span the pair, not merely prefix it.
                    let joined = format!("{}{}", w[0], w[1]);
                    alt_len > w[0].chars().count()
                        && joined.starts_with(alt.as_str())
                        && joined.chars().count() - alt_len <= 3
                })
            })
        };
        let matches_search = |a: &Article| -> Option<f64> {
            if tokens.is_empty() && parsed.phrases.is_empty()
                && parsed.excluded.is_empty() && parsed.fuzzy.is_empty()
            {
                return Some(0.0);
            }
            let title = search_fold(&a.title);
            let summary = search_fold(&a.summary);
            let full = a.full_text.as_deref().map(search_fold).unwrap_or_default();
            // Cross-script facets: province/category names in en/fa/ps
            // (internal search aliases, never displayed) + author, so a
            // Persian province/category query finds an English story.
            let mut facets = format!("{} {}", search_fold(&a.source_name), a.primary_category());
            if let Some(author) = &a.author {
                facets.push(' ');
                facets.push_str(&search_fold(author));
            }
            for cat in &a.category_ids {
                if let Some((en, fa, ps)) = category_ref(cat) {
                    facets.push_str(&format!(" {} {} {}", search_fold(en), search_fold(fa), search_fold(ps)));
                }
            }
            if let Some(prov) = a.province_id.as_deref().and_then(province_ref) {
                facets.push_str(&format!(" {} {} {}", search_fold(prov.0), search_fold(prov.1), search_fold(prov.2)));
            }
            let mut score = 0.0;
            for tok in tokens {
                let alternatives = search_alternatives(tok);
                if field_hit(&title, &alternatives) {
                    score += 3.0;
                } else if field_hit(&summary, &alternatives) {
                    score += 1.0;
                } else if field_hit(&full, &alternatives) {
                    score += 0.75;
                } else if field_hit(&facets, &alternatives) {
                    score += 0.5;
                } else {
                    return None;
                }
            }
            // Typo-tolerant `~token`s (wave 16): one edit away from
            // a word in the field; scored below exact hits.
            for tok in &parsed.fuzzy {
                let fuzzy_hit = |field: &str| -> bool {
                    field
                        .split(|c: char| !c.is_alphanumeric())
                        .filter(|w| !w.is_empty())
                        .any(|w| within_one_edit(tok, w))
                };
                if fuzzy_hit(&title) {
                    score += 2.0;
                } else if fuzzy_hit(&summary) || fuzzy_hit(&full) {
                    score += 0.75;
                } else if fuzzy_hit(&facets) {
                    score += 0.5;
                } else {
                    return None;
                }
            }
            // Exact quoted phrases are required, not just boosted.
            for phrase in &parsed.phrases {
                if title.contains(phrase.as_str()) {
                    score += 5.0;
                } else if summary.contains(phrase.as_str())
                    || full.contains(phrase.as_str())
                {
                    score += 2.0;
                } else {
                    return None;
                }
            }
            // Excluded tokens veto the article — in the full text
            // and facets too, not only title/summary (wave 12: an
            // excluded term in the body previously still returned).
            for excluded in &parsed.excluded {
                let alternatives = search_alternatives(excluded);
                if field_hit(&title, &alternatives)
                    || field_hit(&summary, &alternatives)
                    || field_hit(&full, &alternatives)
                    || field_hit(&facets, &alternatives)
                {
                    return None;
                }
            }
            if a.is_breaking {
                score += 0.25;
            }
            Some(score)
        };
        let mut scored: Vec<(f64, &Article)> = self
            .articles
            .iter()
            .filter(|a| {
                // Scheduled (embargoed) articles stay out of public
                // results until their publish time.
                (query.include_unpublished
                    || query.review_state.is_some()
                    || (a.publish_at_ms
                        .map(|at| unified_core::now_ms() >= at)
                        .unwrap_or(true)
                        && a.expire_at_ms
                            .map(|at| unified_core::now_ms() < at)
                            .unwrap_or(true)))
                    && (query.include_hidden || !a.hidden)
                    && (query.include_unpublished
                        || query.review_state.is_some()
                        || a.review_state == ReviewState::Published)
                    && query.review_state.map(|r| a.review_state == r).unwrap_or(true)
                    && query.category_id.as_ref().map(|c| a.category_ids.contains(c)).unwrap_or(true)
                    && query.province_id.as_ref().map(|p| a.province_id.as_deref() == Some(p)).unwrap_or(true)
                    && query.source_id.as_ref().map(|s| &a.source_id == s).unwrap_or(true)
                    && query.language.as_ref().map(|l| &a.language == l).unwrap_or(true)
                    && query.cluster_id.as_ref().map(|c| &a.cluster_id == c).unwrap_or(true)
                    && (!query.breaking_only || a.is_breaking)
                    && (!query.featured_only || a.featured)
                    && (!query.has_image_only || a.image_url.is_some())
                    && query.since_ms.map(|s| a.discovered_ms >= s).unwrap_or(true)
                    && query.until_ms.map(|u| a.discovered_ms <= u).unwrap_or(true)
                    // Search operators (wave 16) narrow like the
                    // explicit query fields; both may combine.
                    && parsed.source.as_ref()
                        .map(|s| search_fold(&a.source_name).contains(s.as_str()))
                        .unwrap_or(true)
                    && parsed.language.as_ref().map(|l| &a.language == l).unwrap_or(true)
                    && parsed.category.as_ref()
                        .map(|c| a.category_ids.iter().any(|x| x == c))
                        .unwrap_or(true)
                    && parsed.province.as_ref()
                        .map(|p| a.province_id.as_deref() == Some(p.as_str()))
                        .unwrap_or(true)
                    && parsed.after_ms
                        .map(|ms| a.discovered_ms >= ms.max(0) as u128)
                        .unwrap_or(true)
                    && parsed.before_ms
                        .map(|ms| (a.discovered_ms as i128) < ms as i128)
                        .unwrap_or(true)
                    && (!parsed.has_image || a.image_url.is_some())
                    && (!parsed.has_full_text || a.full_text.is_some())
                    && (!parsed.breaking_only || a.is_breaking)
                    && (!parsed.featured_only || a.featured)
            })
            .filter_map(|a| matches_search(a).map(|score| (score, a)))
            .collect();
        match query.sort {
            QuerySort::Newest => scored.sort_by(|x, y| {
                y.1.discovered_ms.cmp(&x.1.discovered_ms).then_with(|| y.1.id.cmp(&x.1.id))
            }),
            QuerySort::Oldest => scored.sort_by(|x, y| {
                x.1.discovered_ms.cmp(&y.1.discovered_ms).then_with(|| x.1.id.cmp(&y.1.id))
            }),
            QuerySort::Relevance => scored.sort_by(|x, y| {
                y.0.partial_cmp(&x.0).unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| y.1.discovered_ms.cmp(&x.1.discovered_ms))
            }),
        }
        let mut items: Vec<&Article> = scored.into_iter().map(|(_, a)| a).collect();
        if let Some(cursor) = &query.cursor {
            let (ms, id) = decode_cursor(cursor)?;
            match query.sort {
                QuerySort::Oldest => items.retain(|a| {
                    a.discovered_ms > ms || (a.discovered_ms == ms && a.id.as_str() > id.as_str())
                }),
                _ => items.retain(|a| {
                    a.discovered_ms < ms || (a.discovered_ms == ms && a.id.as_str() < id.as_str())
                }),
            }
        }
        let limit = query.clamped_limit();
        let next_cursor = if items.len() > limit && query.sort != QuerySort::Relevance {
            Some(encode_cursor(items[limit - 1]))
        } else {
            None
        };
        items.truncate(limit);
        Ok(ArticlePage { items, next_cursor })
    }


    /// Distinct sources present in the store, for `/v1/sources`.
    pub fn sources(&self) -> Vec<(String, String, usize)> {
        let mut seen: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for a in &self.articles {
            if seen.insert(a.source_id.clone()) {
                let count = self.articles.iter().filter(|x| x.source_id == a.source_id).count();
                out.push((a.source_id.clone(), a.source_name.clone(), count));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(title: &str, link: &str, source: &str, fetched_ms: u128) -> NewsItem {
        NewsItem {
            title: title.into(),
            link: link.into(),
            summary: String::new(),
            source: source.into(),
            category: "general".into(),
            fetched_ms,
            guid: None,
            published_ms: None,
            author: None,
            image_url: None,
            full_text: None,
            extraction_method: None,
        }
    }

    fn meta(source: &str) -> FeedMeta {
        FeedMeta { source_name: source.into(), ..Default::default() }
    }

    #[test]
    fn dedup_canonical_and_title_and_cluster_coverage() {
        let mut db = NewsDb::new();
        let r = db.ingest_items(
            vec![
                item("Floods hit Herat city center", "https://www.a.af/story/1?utm_source=x", "A", 1000),
                // Same canonical URL (www/tracking differ) -> duplicate.
                item("Floods hit Herat city center", "https://a.af/story/1", "A", 2000),
                // Same title, same source, different URL -> title duplicate.
                item("Floods hit Herat city center", "https://a.af/story/2", "A", 3000),
                // Same title, other source -> coverage, joins cluster.
                item("Floods hit Herat city center", "https://b.af/news/9", "B", 4000),
                // Near-duplicate rewording, other source -> same cluster.
                item("Floods hit Herat city center today", "https://c.af/n/3", "C", 5000),
                // Unrelated.
                item("Cricket team wins in Kabul", "https://b.af/news/10", "B", 6000),
                // Rejected: title too short / bad URL.
                item("Hi", "https://b.af/news/11", "B", 7000),
                item("A perfectly fine title", "ftp://b.af/x", "B", 8000),
            ],
            &meta(""),
        );
        assert_eq!(r.seen, 8);
        assert_eq!(r.inserted, 4, "{r:?}");
        assert_eq!(r.duplicates_url, 1);
        assert_eq!(r.duplicates_title, 1);
        assert_eq!(r.rejected, 2);
        assert_eq!(r.clustered, 2);
        let first = &db.articles[0];
        assert_eq!(db.cluster_coverage(&first.cluster_id), 3);
        assert_eq!(first.province_id.as_deref(), Some("herat"));
    }

    #[test]
    fn jsonl_roundtrip_upsert_and_compact() {
        let path = std::env::temp_dir().join(format!(
            "unified-news-db-test-{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut db = NewsDb::open(&path).unwrap();
        assert!(db.is_empty());
        db.ingest_items(
            vec![item("Story one from Kabul today", "https://a.af/1", "A", 1000)],
            &meta("A"),
        );
        db.ingest_items(
            vec![item("Story two from Herat today", "https://a.af/2", "A", 2000)],
            &meta("A"),
        );
        assert_eq!(db.len(), 2);

        let loaded = NewsDb::open(&path).unwrap();
        assert_eq!(loaded.len(), 2);
        assert_eq!(loaded.articles[0].title, "Story one from Kabul today");

        // Dedup survives reload.
        let mut loaded = loaded;
        let r = loaded.ingest_items(
            vec![item("Story one from Kabul today", "https://a.af/1", "A", 3000)],
            &meta("A"),
        );
        assert_eq!(r.duplicates_url, 1);

        loaded.compact().unwrap();
        assert_eq!(NewsDb::open(&path).unwrap().len(), 2);

        std::fs::write(&path, "{corrupt\n").unwrap();
        let err = NewsDb::open(&path).unwrap_err();
        assert!(err.contains("line 1"), "{err}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn cursor_pagination_walks_all() {
        let mut db = NewsDb::new();
        let items: Vec<NewsItem> = (0..7)
            .map(|i| {
                item(
                    &format!("Story number {i} from Kabul"),
                    &format!("https://a.af/{i}"),
                    "A",
                    1000 + i as u128,
                )
            })
            .collect();
        db.ingest_items(items, &meta("A"));

        let mut seen_ids = Vec::new();
        let mut cursor = None;
        loop {
            let page = db
                .query(&ArticleQuery { limit: 3, cursor: cursor.clone(), ..Default::default() })
                .unwrap();
            seen_ids.extend(page.items.iter().map(|a| a.id.clone()));
            match page.next_cursor {
                Some(c) => cursor = Some(c),
                None => break,
            }
        }
        assert_eq!(seen_ids.len(), 7);
        let unique: HashSet<_> = seen_ids.iter().collect();
        assert_eq!(unique.len(), 7);
        // Newest first.
        let page = db.query(&ArticleQuery::default()).unwrap();
        assert_eq!(page.items[0].title, "Story number 6 from Kabul");
        assert!(db.query(&ArticleQuery { cursor: Some("zz".into()), ..Default::default() }).is_err());
    }

    #[test]
    fn query_filters() {
        let mut db = NewsDb::new();
        db.ingest_items(
            vec![
                item("Cricket match in Kabul stadium", "https://a.af/1", "A", 1000),
                item("سیلاب در هرات خسارت زد", "https://a.af/2", "A", 2000),
            ],
            &meta("A"),
        );
        let q = ArticleQuery { province_id: Some("herat".into()), ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 1);
        let q = ArticleQuery { category_id: Some("cricket".into()), ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 1);
        let q = ArticleQuery { language: Some("fa".into()), ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 1);
        let q = ArticleQuery { search: Some("kabul".into()), ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 1);
    }
    #[test]
    fn guid_dedup_best_match_cluster_and_editorial() {
        let mut db = NewsDb::new();
        let mut a = item("Floods hit Herat city center today", "https://a.af/1", "A", 1000);
        a.guid = Some("g-1".into());
        let mut repost = item("Completely rewritten headline here", "https://a.af/rewritten", "A", 2000);
        repost.guid = Some("g-1".into());
        let mut other = item("Floods hit Herat city center today", "https://b.af/1", "B", 3000);
        other.guid = Some("g-1".into()); // same GUID string, other source: kept
        let r = db.ingest_items(vec![a, repost, other], &meta(""));
        assert_eq!(r.inserted, 2, "{r:?}");
        assert_eq!(r.duplicates_guid, 1);
        assert_eq!(db.cluster_source_count(&db.articles[0].cluster_id), 2);

        // Editorial hide/feature + stats + prune.
        let id = db.articles[0].id.clone();
        assert!(db.set_hidden(&id, true));
        assert_eq!(db.query(&ArticleQuery::default()).unwrap().items.len(), 1);
        let q = ArticleQuery { include_hidden: true, ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 2);
        assert!(db.set_hidden(&id, false));
        assert!(db.set_featured(&id, true));
        assert!(!db.set_hidden("art_nope", true));
        let stats = db.stats();
        assert_eq!(stats.total, 2);
        assert_eq!(stats.featured, 1);
        assert_eq!(stats.sources, 2);
        assert_eq!(db.prune_before(2500, true), 0, "featured kept");
        assert_eq!(db.prune_before(2500, false), 1);
    }

    #[test]
    fn search_tokens_relevance_and_filters() {
        let mut db = NewsDb::new();
        db.ingest_items(vec![
            item("سیلاب در هرات خسارت زد", "https://a.af/1", "A", 1000),
            item("باران و سیلاب در کابل", "https://a.af/2", "A", 2000),
            item("Herat floods displace families", "https://b.af/3", "B", 3000),
        ], &meta(""));
        // Token-AND, order-free, Arabic-spelling variant (ي/ك).
        let q = ArticleQuery { search: Some("هرات سيلاب".into()), ..Default::default() };
        let page = db.query(&q).unwrap();
        // fa query also matches the English Herat-floods story
        // (cross-script alternatives), both are Herat province.
        assert_eq!(page.items.len(), 2);
        assert!(page.items.iter().all(|a| a.province_id.as_deref() == Some("herat")));
        // Relevance: title phrase beats newer partial matches; no cursor.
        let q = ArticleQuery {
            search: Some("herat floods".into()), sort: QuerySort::Relevance, ..Default::default()
        };
        let page = db.query(&q).unwrap();
        // English query cross-matches the fa Herat story too;
        // the exact title phrase still ranks first.
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0].title, "Herat floods displace families");
        assert!(page.next_cursor.is_none());
        let q = ArticleQuery { sort: QuerySort::Relevance, cursor: Some("00".into()), ..Default::default() };
        assert!(db.query(&q).is_err());
        // until + oldest cursor walk.
        let q = ArticleQuery { until_ms: Some(2000), sort: QuerySort::Oldest, limit: 1, ..Default::default() };
        let page = db.query(&q).unwrap();
        assert_eq!(page.items[0].discovered_ms, 1000);
        let q = ArticleQuery { until_ms: Some(2000), sort: QuerySort::Oldest, limit: 1, cursor: page.next_cursor, ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items[0].discovered_ms, 2000);
    }

    #[test]
    fn breaking_needs_corroboration_not_just_urgency_word() {
        let mut db = NewsDb::new();
        // Single source, urgency word only: not breaking (Go §164).
        let r = db.ingest_items(
            vec![item("Breaking: Floods hit Herat city center", "https://a.af/1", "A", 1000)],
            &FeedMeta { scope: Some("afghanistan".into()), ..meta("") },
        );
        assert_eq!(r.breaking_flagged, 0);
        assert!(!db.articles[0].is_breaking);
        // Official realtime priority-5 source: flagged, score kept.
        let r = db.ingest_items(
            vec![item("Earthquake strikes Badakhshan province", "https://gov.af/1", "Gov", 2000)],
            &FeedMeta {
                scope: Some("afghanistan".into()), priority: 5, official_realtime: true,
                ..meta("")
            },
        );
        assert_eq!(r.breaking_flagged, 1, "{r:?}");
        assert!(db.articles[1].breaking_score >= 0.6);
    }

    const FA_BODY: &str = "سیلاب شدید در ولایت هرات خسارات گسترده به بار آورد و دست کم دوازده نفر جان باختند. مقام های محلی گفتند که تیم های نجات به مناطق آسیب دیده اعزام شده اند و راه های مواصلاتی چندین ولسوالی قطع شده است. باشندگان محل از کمبود آب آشامیدنی و مواد غذایی شکایت دارند و خواهان کمک فوری نهادهای امدادرسان شدند. اداره هواشناسی هشدار داده است که بارندگی در دو روز آینده ادامه خواهد یافت.";
    const FA_BODY_WIRE: &str = "باشندگان محل از کمبود آب آشاميدني و مواد غذايي شكايت دارند و خواهان كمك فوري نهادهاي امدادرسان شدند. سيلاب شديد در ولايت هرات خسارات گسترده به بار آورد و دست كم ۱۲ نفر جان باختند. مقام هاي محلي گفتند كه تيم هاي نجات به مناطق آسيب ديده اعزام شده اند و راه هاي مواصلاتي چندين ولسوالي قطع شده است.";

    #[test]
    fn body_simhash_clusters_wire_copy_under_new_headline() {
        let mut db = NewsDb::new();
        let mut a = item("سیلاب در هرات دوازده کشته برجا گذاشت", "https://a.af/1", "A", 1_000_000);
        a.full_text = Some(FA_BODY.into());
        a.extraction_method = Some("feed-content".into());
        // Completely rewritten headline: title gate cannot match.
        let mut b = item("تلفات رویداد طبیعی غرب کشور افزایش یافت", "https://b.af/2", "B", 2_000_000);
        b.full_text = Some(FA_BODY_WIRE.into());
        b.extraction_method = Some("feed-content".into());
        // Same province, different story, full body: must not merge.
        let mut c = item("نرخ دالر در بازار هرات افزایش یافت امروز", "https://c.af/3", "C", 3_000_000);
        c.full_text = Some("بازار ارز هرات امروز شاهد افزایش نرخ دالر در برابر افغانی بود و صرافان دلیل آن را کاهش عرضه ارز در بازار دانستند. بانک مرکزی اعلام کرد که برای ثبات نرخ ارز مقدار بیشتری دالر به بازار عرضه میکند. تاجران از افزایش قیمت مواد وارداتی نگران هستند و خواهان نظارت بیشتر حکومت بر بازار شدند.".into());
        let r = db.ingest_items(vec![a, b, c], &meta(""));
        assert_eq!(r.inserted, 3, "{r:?}");
        assert_eq!(r.clustered_body, 1, "{r:?}");
        assert_eq!(db.articles[0].cluster_id, db.articles[1].cluster_id);
        assert_ne!(db.articles[0].cluster_id, db.articles[2].cluster_id);
        assert!(db.articles[0].simhash.is_some());
        assert_eq!(db.stats().with_full_text, 3);
        // Full-text search finds body-only words.
        let q = ArticleQuery { search: Some("هواشناسی بارندگی".into()), ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 1);
    }

    #[test]
    fn attach_full_text_reclusters_singleton_and_persists() {
        let path = std::env::temp_dir().join(format!(
            "unified-news-fulltext-test-{}.jsonl",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let mut db = NewsDb::open(&path).unwrap();
        let mut a = item("سیلاب در هرات دوازده کشته برجا گذاشت", "https://a.af/1", "A", 1_000_000);
        a.full_text = Some(FA_BODY.into());
        let b = item("تلفات رویداد طبیعی غرب کشور افزایش یافت", "https://b.af/2", "B", 2_000_000);
        db.ingest_items(vec![a, b], &meta(""));
        assert_ne!(db.articles[0].cluster_id, db.articles[1].cluster_id);
        let extracted = crate::extract::ExtractedArticle {
            title: None,
            text: FA_BODY_WIRE.into(),
            paragraphs: vec![FA_BODY_WIRE.into()],
            word_count: crate::extract::word_count(FA_BODY_WIRE),
            method: crate::extract::ExtractionMethod::DomScoring,
            author: Some("خبرنگار".into()),
            published_raw: None,
            image_url: None,
            description: None,
            language: "fa".into(),
        };
        let id = db.articles[1].id.clone();
        let outcome = db.attach_full_text(&id, &extracted, 3_000_000).unwrap();
        assert_eq!(outcome.reclustered_to.as_deref(), Some(db.articles[0].cluster_id.as_str()));
        assert_eq!(db.articles[0].cluster_id, db.articles[1].cluster_id);
        assert_eq!(db.articles[1].extraction_method.as_deref(), Some("dom-scoring"));
        assert!(db.attach_full_text("art_nope", &extracted, 0).is_none());
        // JSONL roundtrip keeps body + fingerprint; old rows without
        // the new fields still decode (serde defaults).
        let loaded = NewsDb::open(&path).unwrap();
        assert_eq!(loaded.articles[1].full_text.as_deref(), Some(FA_BODY_WIRE));
        assert!(loaded.articles[1].simhash.is_some());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn editorial_crud_review_lifecycle_and_persistence() {
        let path = std::env::temp_dir().join(format!(
            "unified-news-editorial-test-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let mut db = NewsDb::open(&path).unwrap();
        let created = db.create_article(&ArticleInput {
            title: "سیلاب تازه در هرات گزارش شد".into(),
            summary: Some("خلاصه".into()),
            original_url: "https://editorial.af/1".into(),
            category_id: Some("disasters".into()),
            province_id: Some("herat".into()),
            language: Some("fa".into()),
            ..Default::default()
        }, 10_000).unwrap();
        assert_eq!(created.review_state, ReviewState::Pending);
        // Pending is invisible publicly, visible in the queue query.
        assert_eq!(db.query(&ArticleQuery::default()).unwrap().items.len(), 0);
        let q = ArticleQuery { review_state: Some(ReviewState::Pending), ..Default::default() };
        assert_eq!(db.query(&q).unwrap().items.len(), 1);
        // Duplicate URL + bad category rejected.
        assert!(db.create_article(&ArticleInput {
            title: "Another fine title here".into(),
            original_url: "https://www.editorial.af/1?utm_source=x".into(),
            ..Default::default()
        }, 11_000).is_err());
        // Patch with version guard.
        let patched = db.update_article(&created.id, &ArticlePatch {
            title: Some("سیلاب شدید در هرات گزارش شد".into()),
            featured: Some(true),
            ..Default::default()
        }, Some(created.version), 12_000).unwrap();
        assert_eq!(patched.version, created.version + 1);
        assert!(db.update_article(&created.id, &ArticlePatch::default(),
            Some(created.version), 13_000).unwrap_err().contains("version conflict"));
        // Review transitions: pending->published ok, published->archived
        // ok, archived->published illegal, archived->pending ok.
        db.set_review_state(&created.id, ReviewState::Published, Some("ok".into()), 14_000).unwrap();
        assert_eq!(db.query(&ArticleQuery::default()).unwrap().items.len(), 1);
        db.set_review_state(&created.id, ReviewState::Archived, None, 15_000).unwrap();
        assert!(db.set_review_state(&created.id, ReviewState::Published, None, 16_000).is_err());
        db.set_review_state(&created.id, ReviewState::Pending, None, 17_000).unwrap();
        assert_eq!(db.stats().pending_review, 1);
        // Persistence across reload, then delete persists too.
        let mut loaded = NewsDb::open(&path).unwrap();
        assert_eq!(loaded.get(&created.id).unwrap().review_state, ReviewState::Pending);
        assert!(loaded.get(&created.id).unwrap().featured);
        assert!(loaded.delete_article(&created.id));
        assert!(!loaded.delete_article(&created.id));
        assert_eq!(NewsDb::open(&path).unwrap().len(), 0);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wave21_ingest_persistence_failure_is_reported_not_swallowed() {
        // Path whose parent is a regular file: every append fails.
        let blocker = std::env::temp_dir().join(format!(
            "unified-news-blocker-{}-{}",
            std::process::id(),
            unified_core::now_ms()
        ));
        std::fs::write(&blocker, b"x").unwrap();
        let path = blocker.join("news.jsonl");
        let mut db = NewsDb { articles: Vec::new(), path: Some(path), last_persist_error: None };
        let report = db.ingest_items(
            vec![item("Floods hit Herat city center", "https://a.af/1", "A", 1000)],
            &meta("A"),
        );
        assert_eq!(report.inserted, 1);
        assert!(report.persist_error.is_some(), "failure must surface: {report:?}");
        assert!(db.persist_error().is_some());
        let _ = std::fs::remove_file(&blocker);
    }

    #[test]
    fn wave21_torn_final_line_and_concurrent_ingest_survive_reload() {
        let dir = std::env::temp_dir().join(format!(
            "unified-news-store-{}-{}",
            std::process::id(),
            unified_core::now_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("news.jsonl");
        // Simulate a crash mid-append: torn line, no newline.
        std::fs::write(&path, "{\"id\":\"art_torn\",\"title\":\"half").unwrap();
        let mut db = NewsDb::open(&path).unwrap();
        assert_eq!(db.len(), 0, "torn line recovered, not fatal");
        let report = db.ingest_items(
            vec![item("Floods hit Herat city center", "https://a.af/1", "A", 1000)],
            &meta("A"),
        );
        assert_eq!(report.persist_error, None);
        // The new row must not merge into the torn line.
        assert_eq!(NewsDb::open(&path).unwrap().len(), 1);

        // Concurrent writers (separate NewsDb handles = separate
        // processes for locking purposes) lose no rows and never
        // interleave bytes mid-line.
        let mut handles = Vec::new();
        for w in 0..4 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                let mut db = NewsDb::open(&p).unwrap();
                for i in 0..10 {
                    let report = db.ingest_items(
                        vec![item(
                            &format!("Story {w} number {i} from Kabul province"),
                            &format!("https://a.af/w{w}-{i}"),
                            "A",
                            2000 + (w * 100 + i) as u128,
                        )],
                        &meta("A"),
                    );
                    assert_eq!(report.persist_error, None, "{report:?}");
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let loaded = NewsDb::open(&path).unwrap();
        assert_eq!(loaded.len(), 41, "1 + 4x10 rows, none lost or torn");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_fa_ps_joining_numerals_facets() {
        let mut db = NewsDb::new();
        db.ingest_items(vec![
            item("کتاب ها به مکتب رسید و ۱۲ نفر حاضر شدند", "https://a.af/1", "A", 1000),
            item("Cricket team wins match in Kabul", "https://b.af/2", "B", 2000),
            item("په کندهار کې چاودنه شوې ده", "https://c.af/3", "C", 3000),
        ], &meta(""));
        let find = |db: &NewsDb, q: &str| db.query(&ArticleQuery {
            search: Some(q.into()), ..Default::default() }).unwrap().items.len();
        assert_eq!(find(&db, "کتابها"), 1);          // joined query, spaced title
        assert_eq!(find(&db, "12 نفر"), 1);          // ASCII digits, fa numerals
        assert_eq!(find(&db, "کرکت کابل"), 1);       // fa query, en title+category/province
        assert_eq!(find(&db, "قندهار چاودنه"), 1);   // ق/ک place variant
        assert_eq!(find(&db, "کتاب در هرات"), 0);    // stopword dropped, هرات absent
    }

    #[test]
    fn cluster_merge_split() {
        let mut db = NewsDb::new();
        db.ingest_items(vec![
            item("Floods hit Herat city center", "https://a.af/1", "A", 1000),
            item("Floods hit Herat city center", "https://b.af/2", "B", 2000),
            item("Cricket match in Kabul stadium", "https://c.af/3", "C", 3000),
        ], &meta(""));
        let flood_cluster = db.articles[0].cluster_id.clone();
        let cricket_cluster = db.articles[2].cluster_id.clone();
        assert_eq!(db.merge_clusters(&cricket_cluster, &flood_cluster), 1);
        assert_eq!(db.cluster_coverage(&flood_cluster), 3);
        assert_eq!(db.merge_clusters("cluster_nope", &flood_cluster), 0);
        let split = db.split_from_cluster(&db.articles[2].id.clone()).unwrap();
        assert_ne!(split, flood_cluster);
        assert_eq!(db.cluster_coverage(&flood_cluster), 2);
        assert!(db.split_from_cluster(&db.articles[2].id.clone()).is_none());
    }

    #[test]
    fn cross_language_clustering_fa_ps_en_and_negatives() {
        let mut db = NewsDb::new();
        let mut fa = item("سیلاب در هرات ۱۲ کشته برجا گذاشت", "https://a.af/1", "A", 1_000_000);
        fa.summary = "۳۴۰ خانه در ولسوالی انجیل ویران شد".into();
        fa.published_ms = Some(1_000_000);
        let r = db.ingest_items(vec![fa], &meta("A"));
        assert_eq!(r.inserted, 1);
        // English coverage of the same flood joins via anchors.
        let mut en = item("Herat floods kill 12 people", "https://b.af/2", "B", 1_100_000);
        en.summary = "340 homes destroyed in Injil district".into();
        en.published_ms = Some(1_100_000);
        let r = db.ingest_items(vec![en], &meta("B"));
        assert_eq!(r.clustered, 1, "{r:?}");
        assert_eq!(r.clustered_cross_language, 1, "{r:?}");
        let cluster = db.articles[0].cluster_id.clone();
        assert_eq!(db.cluster_coverage(&cluster), 2);
        // Pashto explosion in Kandahar + English coverage.
        let mut ps = item("په کندهار کې چاودنه ۵ تنه ووژل", "https://c.af/3", "C", 1_200_000);
        ps.summary = "۲۳ تنه ټپیان شول".into();
        db.ingest_items(vec![ps], &meta("C"));
        let mut en2 = item("Kandahar blast kills 5 people", "https://d.af/4", "D", 1_300_000);
        en2.summary = "23 people wounded".into();
        let r = db.ingest_items(vec![en2], &meta("D"));
        assert_eq!(r.clustered_cross_language, 1, "{r:?}");
        // Negative: same province/event, different numbers = new story.
        let mut en3 = item("Three dead as water rises in Herat province", "https://e.af/5", "E", 1_400_000);
        en3.summary = "40 homes damaged, 9 villages cut off".into();
        let r = db.ingest_items(vec![en3], &meta("E"));
        assert_eq!(r.clustered_cross_language, 0, "{r:?}");
        assert_ne!(db.articles.last().unwrap().cluster_id, cluster);
        // Negative: published a week apart never bridges.
        let mut fa2 = item("سیلاب در هرات ۱۲ کشته برجا گذاشت امروز", "https://f.af/6", "F", 1_500_000);
        fa2.summary = "۳۴۰ خانه ویران شد".into();
        fa2.published_ms = Some(1_500_000);
        db.ingest_items(vec![fa2], &meta("F"));
        // Discovered a week later too (realistic times; a publish
        // time far ahead of discovery is clamped as a broken clock).
        let mut en4 = item(
            "Herat flood deaths reach 12",
            "https://g.af/7",
            "G",
            1_600_000 + 7 * 24 * 3600 * 1000,
        );
        en4.summary = "340 homes destroyed".into();
        en4.published_ms = Some(1_500_000 + 7 * 24 * 3600 * 1000);
        let r = db.ingest_items(vec![en4], &meta("G"));
        assert_eq!(r.clustered_cross_language, 0, "{r:?}");
    }

    #[test]
    fn editorial_bulk_dedupe_and_same_state_noop() {
        let mut db = NewsDb::new();
        db.ingest_items(vec![item("Story from Kabul today", "https://a.af/1", "A", 1000)], &meta("A"));
        let id = db.articles[0].id.clone();
        // Published -> Pending (real transition, version bumps).
        let a = db.set_review_state(&id, ReviewState::Pending, None, 2000).unwrap();
        assert_eq!(a.version, 2);
        // Same state, no note: true no-op.
        let a = db.set_review_state(&id, ReviewState::Pending, None, 3000).unwrap();
        assert_eq!(a.version, 2);
        assert_eq!(a.reviewed_ms, Some(2000));
        // Same state with a new note records the note.
        let a = db.set_review_state(&id, ReviewState::Pending, Some("waiting".into()), 4000).unwrap();
        assert_eq!(a.version, 3);
        assert_eq!(a.review_note.as_deref(), Some("waiting"));
        // Bulk with duplicate ids applies/counts once.
        let outcomes = db.bulk_review(
            &[id.clone(), id.clone(), id.clone()], ReviewState::Published, None, 5000);
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].1.is_ok());
        assert_eq!(db.stats().published, 1);
        assert_eq!(db.stats().pending_review, 0);
    }

    #[test]
    fn scheduled_publish_and_audit_history() {
        let mut db = NewsDb::new();
        let future = unified_core::now_ms() + 3600_000;
        let created = db.create_article(&ArticleInput {
            title: "Embargoed Herat flood report here".into(),
            original_url: "https://editorial.af/embargo".into(),
            review_state: Some(ReviewState::Published),
            publish_at_ms: Some(future),
            ..Default::default()
        }, unified_core::now_ms()).unwrap();
        assert!(!created.is_public(), "embargoed article must be invisible");
        assert!(created.is_public_at(future + 1));
        assert_eq!(db.query(&ArticleQuery::default()).unwrap().items.len(), 0);
        let editorial = ArticleQuery { include_unpublished: true, ..Default::default() };
        assert_eq!(db.query(&editorial).unwrap().items.len(), 1);
        // Audit trail records creation + schedule, then the review.
        assert!(created.edit_history.iter().any(|e| e.action == "created"));
        assert!(created.edit_history.iter().any(|e| e.action == "scheduled"));
        let cleared = db.update_article(&created.id, &ArticlePatch {
            publish_at_ms: Some(None),
            ..Default::default()
        }, None, unified_core::now_ms()).unwrap();
        assert!(cleared.is_public());
        assert!(cleared.edit_history.len() > created.edit_history.len());
        // Validation: javascript image and short full text refused.
        assert!(db.create_article(&ArticleInput {
            title: "Another embargoed report here".into(),
            original_url: "https://editorial.af/embargo2".into(),
            image_url: Some("javascript:alert(1)".into()),
            ..Default::default()
        }, unified_core::now_ms()).is_err());
    }

    #[test]
    fn search_phrase_exclusion_and_word_boundary() {
        let mut db = NewsDb::new();
        db.ingest_items(vec![
            item("Floods hit Herat city center", "https://a.af/1", "A", 1000),
            item("Cricket category results from Kabul", "https://a.af/2", "A", 2000),
            item("Herat floods and cricket both reported", "https://a.af/3", "A", 3000),
        ], &meta("A"));
        let q = |s: &str| db.query(&ArticleQuery {
            search: Some(s.into()),
            ..Default::default()
        }).unwrap().items.len();
        assert_eq!(q("\"floods hit Herat\""), 1, "exact phrase only");
        assert_eq!(q("herat -cricket"), 1, "exclusion vetoes");
        assert_eq!(q("cat"), 0, "mid-word substring is not a match");
        assert_eq!(q("flood"), 2, "prefix matches floods");
    }

    #[test]
    fn torn_final_line_recovers_store() {
        let path = std::env::temp_dir().join(format!(
            "unified-news-torn-test-{}.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        {
            let mut db = NewsDb::open(&path).unwrap();
            db.ingest_items(vec![
                item("Floods hit Herat city center", "https://a.af/1", "A", 1000),
            ], &meta("A"));
        }
        // Simulate a crash mid-append: partial JSON, no newline.
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        file.write_all(b"{\"id\":\"art_partial\",\"tit").unwrap();
        drop(file);
        let db = NewsDb::open(&path).unwrap();
        assert_eq!(db.len(), 1, "intact rows survive a torn tail");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn wave12_exclusion_vetoes_full_text_and_cursor_bounded() {
        let mut db = NewsDb::new();
        let mut it = item("Floods hit Herat city center", "https://a.af/1", "A", 1000);
        it.full_text = Some(format!("{} cricket {}", "rescue teams worked through the night ".repeat(4), "details ".repeat(10)));
        db.ingest_items(vec![it], &meta("A"));
        let q = |s: &str| db.query(&ArticleQuery {
            search: Some(s.into()),
            ..Default::default()
        }).unwrap().items.len();
        assert_eq!(q("herat"), 1);
        assert_eq!(q("herat -cricket"), 0, "excluded term in body vetoes");
        assert!(decode_cursor(&"ab".repeat(600)).is_err());
        assert!(decode_cursor("").is_err());
    }

    #[test]
    fn wave13_generic_title_neither_drops_nor_clusters() {
        let mut db = NewsDb::new();
        let summary = "Officials described road repairs, school reopenings and \
            market prices in a long briefing for residents of the province today.";
        let mut a = item("Daily briefing", "https://a.af/brief/1", "A", 1000);
        a.summary = summary.into();
        // Same generic title + same source, different story/URL and
        // different summary: must insert, in its own cluster.
        let mut b = item("Daily briefing", "https://a.af/brief/2", "A", 2000);
        b.summary = "Farmers discussed wheat prices, irrigation water and seed \
            distribution for the coming planting season across the district.".into();
        // Same generic title, other source: coverage clustering by
        // title alone would be a false merge.
        let mut c = item("Daily briefing", "https://b.af/brief/9", "B", 3000);
        c.summary = "Cricket training, football fixtures and stadium repairs \
            dominated the sports segment of the morning programme for listeners.".into();
        // Exact repost of the first (generic title, fresh URL, same
        // substantial summary): content identity still dedups it.
        let mut repost = item("Daily briefing", "https://a.af/brief/1-repost", "A", 4000);
        repost.summary = summary.into();
        let r = db.ingest_items(vec![a, b, c, repost], &meta(""));
        assert_eq!(r.inserted, 3, "{r:?}");
        assert_eq!(r.duplicates_title, 1, "{r:?}");
        assert_eq!(r.clustered, 0, "{r:?}");
        let clusters: std::collections::HashSet<&str> =
            db.articles.iter().map(|x| x.cluster_id.as_str()).collect();
        assert_eq!(clusters.len(), 3, "generic titles share no cluster");
        // Padded GUID identity: whitespace variants are one guid.
        let mut db = NewsDb::new();
        let mut g1 = item("Floods hit Herat city center", "https://a.af/1", "A", 1000);
        g1.guid = Some("  story-7  ".into());
        let mut g2 = item("Floods hit Herat city center update", "https://a.af/2", "A", 2000);
        g2.guid = Some("story-7".into());
        let r = db.ingest_items(vec![g1, g2], &meta("A"));
        assert_eq!(r.duplicates_guid, 1, "{r:?}");
        assert_eq!(r.inserted, 1, "{r:?}");
    }

    #[test]
    fn wave16_search_operators_fuzzy_stemming_expiry_duplicates() {
        let mut db = NewsDb::new();
        let day = 86_400_000u128;
        let base = 1_800_000_000_000u128; // 2027-01-15-ish UTC
        let mut flood = item("Flooding spreads across Herat city", "https://a.af/1", "Wire A", base);
        flood.image_url = Some("https://a.af/img.jpg".into());
        let cricket = item("Cricket final ends in Kabul stadium", "https://b.af/2", "Wire B", base + day);
        let election = item("Elections announced for spring season", "https://a.af/3", "Wire A", base + 2 * day);
        db.ingest_items(vec![flood, cricket], &meta(""));
        db.ingest_items(vec![election], &meta(""));
        let q = |s: &str| db.query(&ArticleQuery {
            search: Some(s.into()),
            ..Default::default()
        }).unwrap().items.len();
        // Stemming: query inflection finds the other inflection.
        assert_eq!(q("flood"), 1);
        assert_eq!(q("election"), 1);
        assert_eq!(q("cities"), 1, "ies->y stem finds 'city'");
        // Fuzzy typo tolerance.
        assert_eq!(q("~floding"), 1);
        assert_eq!(q("~crickt"), 1);
        assert_eq!(q("~zzzzzz"), 0);
        // Operators.
        assert_eq!(q("source:wire"), 3);
        assert_eq!(q("lang:en"), 3);
        assert_eq!(q("lang:fa"), 0);
        assert_eq!(q("has:image"), 1);
        assert_eq!(q("has:fulltext"), 0);
        assert_eq!(q("province:herat"), 1);
        assert_eq!(q("category:cricket"), 1);
        assert_eq!(q("after:2027-01-16"), 2, "base+1d and base+2d");
        assert_eq!(q("before:2027-01-16"), 1);
        assert_eq!(q("+flood source:wire"), 1);
        // Unknown operator key stays a token (matches nothing here).
        assert_eq!(q("bogus:flood"), 0);

        // Editorial expiry: public before, invisible at/after.
        let now = unified_core::now_ms();
        let created = db.create_article(&ArticleInput {
            title: "Time boxed road closure notice".into(),
            original_url: "https://editorial.af/notice".into(),
            review_state: Some(ReviewState::Published),
            expire_at_ms: Some(now + 3600_000),
            ..Default::default()
        }, now).unwrap();
        assert!(created.is_public());
        assert!(!created.is_public_at(now + 3600_000));
        assert!(created.edit_history.iter().any(|e| e.action == "expiry-scheduled"));
        // Expiry at/before publish time is refused, create + patch.
        assert!(db.create_article(&ArticleInput {
            title: "Broken schedule notice here".into(),
            original_url: "https://editorial.af/broken".into(),
            publish_at_ms: Some(now + 7200_000),
            expire_at_ms: Some(now + 3600_000),
            ..Default::default()
        }, now).is_err());
        assert!(db.update_article(&created.id, &ArticlePatch {
            publish_at_ms: Some(Some(now + 7200_000)),
            ..Default::default()
        }, None, now).is_err());
        // Clearing expiry keeps it public indefinitely.
        let cleared = db.update_article(&created.id, &ArticlePatch {
            expire_at_ms: Some(None),
            ..Default::default()
        }, None, now).unwrap();
        assert!(cleared.is_public_at(now + 86_400_000));

        // Duplicate warning: same URL, same title, near title.
        let dups = db.editorial_duplicates(
            "Flooding spreads across Herat city",
            Some("https://www.a.af/1?utm_source=x"),
            None,
        );
        assert_eq!(dups[0].reason, "same_url", "{dups:?}");
        let dups = db.editorial_duplicates(
            "Flooding spreads across Herat city today", None, None);
        assert!(dups.iter().any(|d| d.reason == "near_title"), "{dups:?}");
        let dups = db.editorial_duplicates(
            "Completely different museum story", None, None);
        assert!(dups.is_empty(), "{dups:?}");
        // Excluding the article itself suppresses its own hit.
        let own = db.articles[0].id.clone();
        let dups = db.editorial_duplicates(
            "Flooding spreads across Herat city", None, Some(&own));
        assert!(!dups.iter().any(|d| d.article_id == own), "{dups:?}");
    }
}
