//! Wave-19 platform data operations (traceability 6.6 / 6.7):
//! checksummed backup/restore bundle, deterministic seed fixtures,
//! and legacy-export migration into the unified store.
//!
//! Backup deliberately excludes admin users (password hashes never
//! leave in a backup file) and push device tokens (the registry
//! stores hashes only, and even those stay out — registrations are
//! re-created by devices). Restore validates version, size caps
//! and the SHA-256 checksum before touching anything, and returns
//! the parts for the caller to swap in atomically.

use crate::admin::{AuditLog, ImportHistory, PushLedger};
use crate::normalize::sha256_hex;
use crate::opml::FeedPack;
use crate::pipeline::FeedState;
use crate::store::{Article, FeedMeta, NewsDb};
use crate::NewsItem;
use serde_json::{json, Value};

pub const BACKUP_FORMAT: &str = "unified-news-backup";
pub const BACKUP_VERSION: u64 = 1;
const MAX_BACKUP_BYTES: usize = 256 * 1024 * 1024;
const MAX_BACKUP_ARTICLES: usize = 1_000_000;

#[derive(Debug, Default)]
pub struct RestoredBackup {
    pub db: NewsDb,
    pub pack: FeedPack,
    pub states: Vec<FeedState>,
    pub audit: AuditLog,
    pub imports: ImportHistory,
    pub push_ledger: PushLedger,
    pub exported_at_ms: u128,
}

/// Export one checksummed backup bundle as JSON text.
#[allow(clippy::too_many_arguments)]
pub fn export_backup(
    db: &NewsDb,
    pack: &FeedPack,
    states: &[FeedState],
    audit: &AuditLog,
    imports: &ImportHistory,
    push_ledger: &PushLedger,
    now_ms: u128,
) -> Result<String, String> {
    let payload = json!({
        "articles": db.articles,
        "pack": pack,
        "states": states,
        "audit": audit,
        "imports": imports,
        "pushLedger": push_ledger,
    });
    let payload_text =
        serde_json::to_string(&payload).map_err(|e| format!("backup encode: {e}"))?;
    let bundle = json!({
        "format": BACKUP_FORMAT,
        "version": BACKUP_VERSION,
        "exportedAtMs": now_ms,
        "counts": {
            "articles": db.len(),
            "feeds": pack.feeds.len(),
            "states": states.len(),
            "auditEntries": audit.entries.len(),
            "imports": imports.records.len(),
            "pushEvents": push_ledger.events.len(),
        },
        "excludes": ["admin users (password hashes)", "push registrations (device tokens)"],
        "checksumSha256": sha256_hex(payload_text.as_bytes()),
        "payload": payload,
    });
    serde_json::to_string(&bundle).map_err(|e| format!("backup encode: {e}"))
}

/// Restore a bundle produced by [`export_backup`]. Any mismatch —
/// format, version, checksum, caps, duplicate article ids — is a
/// refusal with nothing partially restored.
pub fn restore_backup(text: &str) -> Result<RestoredBackup, String> {
    if text.len() > MAX_BACKUP_BYTES {
        return Err("backup is too large".into());
    }
    let bundle: Value = serde_json::from_str(text).map_err(|e| format!("backup decode: {e}"))?;
    if bundle["format"].as_str() != Some(BACKUP_FORMAT) {
        return Err("not a unified-news backup bundle".into());
    }
    if bundle["version"].as_u64() != Some(BACKUP_VERSION) {
        return Err(format!(
            "unsupported backup version {:?} (expected {BACKUP_VERSION})",
            bundle["version"]
        ));
    }
    let payload = &bundle["payload"];
    let payload_text =
        serde_json::to_string(payload).map_err(|e| format!("backup encode: {e}"))?;
    let expected = bundle["checksumSha256"].as_str().unwrap_or_default();
    if expected.is_empty() || sha256_hex(payload_text.as_bytes()) != expected {
        return Err("backup checksum mismatch; refusing to restore".into());
    }
    let articles: Vec<Article> = serde_json::from_value(payload["articles"].clone())
        .map_err(|e| format!("backup articles: {e}"))?;
    if articles.len() > MAX_BACKUP_ARTICLES {
        return Err("backup has too many articles".into());
    }
    let mut seen = std::collections::HashSet::new();
    for article in &articles {
        if article.id.is_empty() || !seen.insert(article.id.clone()) {
            return Err("backup has an empty or duplicate article id".into());
        }
    }
    let pack: FeedPack =
        serde_json::from_value(payload["pack"].clone()).map_err(|e| format!("backup pack: {e}"))?;
    let states: Vec<FeedState> = serde_json::from_value(payload["states"].clone())
        .map_err(|e| format!("backup states: {e}"))?;
    let audit: AuditLog = serde_json::from_value(payload["audit"].clone())
        .map_err(|e| format!("backup audit: {e}"))?;
    let imports: ImportHistory = serde_json::from_value(payload["imports"].clone())
        .map_err(|e| format!("backup imports: {e}"))?;
    let push_ledger: PushLedger = serde_json::from_value(payload["pushLedger"].clone())
        .map_err(|e| format!("backup push ledger: {e}"))?;
    let mut db = NewsDb::new();
    db.articles = articles;
    Ok(RestoredBackup {
        db,
        pack,
        states,
        audit,
        imports,
        push_ledger,
        exported_at_ms: bundle["exportedAtMs"].as_u64().unwrap_or(0) as u128,
    })
}

/// Verify a bundle without restoring (drill check): format,
/// version, checksum and counts.
pub fn verify_backup(text: &str) -> Result<Value, String> {
    let restored = restore_backup(text)?;
    Ok(json!({
        "ok": true,
        "format": BACKUP_FORMAT,
        "version": BACKUP_VERSION,
        "exportedAtMs": restored.exported_at_ms,
        "articles": restored.db.len(),
        "feeds": restored.pack.feeds.len(),
        "states": restored.states.len(),
    }))
}

// ---------------------------------------------------------------------------
// Seed fixtures + legacy migration
// ---------------------------------------------------------------------------

/// Deterministic seed fixtures (Go `cmd/seed-fixtures` equivalent):
/// a small English fixture feed ingested through the production
/// pipeline, so a fresh install/demo has real-shaped data. Safe to
/// run twice (dedup makes the second run insert nothing).
pub fn seed_fixtures(db: &mut NewsDb, now_ms: u128) -> Value {
    let rss = format!(
        r#"<?xml version="1.0"?><rss version="2.0"><channel>
        <title>Seed fixtures</title>
        <item><title>Kabul road repairs finish ahead of schedule</title>
          <link>https://seed.example/kabul-road</link>
          <description>Crews finished the Kabul road repairs and traffic reopened.</description>
          <guid>seed-1</guid></item>
        <item><title>Herat farmers expect a strong wheat harvest</title>
          <link>https://seed.example/herat-wheat</link>
          <description>Herat province farmers report healthy wheat fields this season.</description>
          <guid>seed-2</guid></item>
        <item><title>National cricket team announces training camp</title>
          <link>https://seed.example/cricket-camp</link>
          <description>The national cricket team will hold a training camp next month.</description>
          <guid>seed-3</guid></item>
        </channel></rss>"#
    );
    let _ = now_ms;
    let meta = FeedMeta {
        source_name: "Seed fixtures".into(),
        category_key: Some("afghanistan-direct-news".into()),
        language: Some("en".into()),
        scope: Some("afghanistan".into()),
        feed_url: "https://seed.example/feed.xml".into(),
        ..Default::default()
    };
    let report = crate::pipeline::ingest_xml(db, &rss, &meta);
    json!({
        "seeded": report.inserted,
        "duplicates": report.duplicates_url + report.duplicates_guid + report.duplicates_title,
        "articlesTotal": db.len(),
    })
}

/// Migrate a legacy export (Go/SQLite dump summarized as JSON): an
/// array of `{title, link|url, summary, source, category, language,
/// publishedMs}` rows. Rows ingest through the normal dedup path;
/// invalid rows are counted, never abort the migration. This is
/// the in-crate equivalent of `cmd/migrate-data` for a JSON export;
/// a raw SQLite file still needs exporting to JSON first (no
/// SQLite dependency is carried for a one-time migration).
pub fn migrate_legacy_json(db: &mut NewsDb, text: &str, now_ms: u128) -> Result<Value, String> {
    if text.len() > MAX_BACKUP_BYTES {
        return Err("legacy export is too large".into());
    }
    let rows: Vec<Value> =
        serde_json::from_str(text).map_err(|e| format!("legacy export decode: {e}"))?;
    if rows.len() > MAX_BACKUP_ARTICLES {
        return Err("legacy export has too many rows".into());
    }
    let mut items: Vec<NewsItem> = Vec::new();
    let mut invalid = 0usize;
    for row in &rows {
        let title = row["title"].as_str().unwrap_or_default().trim().to_string();
        let link = row["link"]
            .as_str()
            .or_else(|| row["url"].as_str())
            .unwrap_or_default()
            .trim()
            .to_string();
        if title.chars().count() < 8 || !(link.starts_with("https://") || link.starts_with("http://")) {
            invalid += 1;
            continue;
        }
        items.push(NewsItem {
            title,
            link,
            summary: row["summary"].as_str().unwrap_or_default().chars().take(4000).collect(),
            source: row["source"].as_str().unwrap_or("Legacy import").to_string(),
            category: row["category"].as_str().unwrap_or_default().to_string(),
            fetched_ms: now_ms,
            guid: row["guid"].as_str().map(str::to_string),
            published_ms: row["publishedMs"].as_i64(),
            author: row["author"].as_str().map(str::to_string),
            image_url: row["imageUrl"].as_str().map(str::to_string),
            full_text: None,
            extraction_method: None,
        });
    }
    let meta = FeedMeta {
        source_name: "Legacy import".into(),
        language: Some("en".into()),
        feed_url: "https://legacy.example/import".into(),
        ..Default::default()
    };
    let report = db.ingest_items(items, &meta);
    Ok(json!({
        "rows": rows.len(),
        "invalid": invalid,
        "inserted": report.inserted,
        "duplicates": report.duplicates_url + report.duplicates_guid + report.duplicates_title,
        "rejected": report.rejected,
        "articlesTotal": db.len(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bundled::bundled_pack;

    #[test]
    fn backup_round_trip_checksum_and_exclusions() {
        let mut db = NewsDb::new();
        let seeded = seed_fixtures(&mut db, 1_700_000_000_000);
        assert_eq!(seeded["seeded"], 3);
        // Idempotent seed.
        assert_eq!(seed_fixtures(&mut db, 1_700_000_000_000)["seeded"], 0);
        let pack = bundled_pack();
        let bundle = export_backup(
            &db,
            &pack,
            &[],
            &AuditLog::default(),
            &ImportHistory::default(),
            &PushLedger::default(),
            1_700_000_100_000,
        )
        .unwrap();
        assert!(bundle.contains("admin users (password hashes)"));
        let verified = verify_backup(&bundle).unwrap();
        assert_eq!(verified["articles"], 3);
        assert_eq!(verified["feeds"], 7);
        let restored = restore_backup(&bundle).unwrap();
        assert_eq!(restored.db.len(), 3);
        assert_eq!(restored.pack.feeds.len(), 7);
        assert_eq!(restored.exported_at_ms, 1_700_000_100_000);
        // Tampering breaks the checksum; wrong format/version refuse.
        let tampered = bundle.replacen("Kabul road", "Kabul toad", 1);
        assert!(restore_backup(&tampered).is_err());
        assert!(restore_backup("{}").is_err());
        assert!(restore_backup("not json").is_err());
    }

    #[test]
    fn legacy_migration_counts_invalid_and_dedups() {
        let mut db = NewsDb::new();
        let export = r#"[
            {"title":"Kabul market prices steady this week","link":"https://old.example/1","summary":"Prices steady.","source":"Old News","language":"en"},
            {"title":"Kabul market prices steady this week","link":"https://old.example/1","summary":"Duplicate row.","source":"Old News"},
            {"title":"short","link":"https://old.example/2"},
            {"title":"A perfectly long enough headline here","link":"javascript:alert(1)"}
        ]"#;
        let report = migrate_legacy_json(&mut db, export, 1_700_000_000_000).unwrap();
        assert_eq!(report["rows"], 4);
        assert_eq!(report["invalid"], 2);
        assert_eq!(report["inserted"], 1);
        assert_eq!(db.len(), 1);
        assert!(migrate_legacy_json(&mut db, "not json", 0).is_err());
    }
}
