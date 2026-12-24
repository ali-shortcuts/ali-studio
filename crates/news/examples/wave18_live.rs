//! Wave-18 live news scenario (local only, v0.1).
//!
//! Bundled-sources health through the production tracked pipeline,
//! then the wave-18 console + reader over the live store: every
//! console view renders, a role-checked mutation round-trips
//! (duplicate check + push preview), the reader home/article/saved
//! routes render over real fa/ps/en stories, and deep links parse.
//! Persian/Pashto text is external data only; labels are English.
//!
//! Run: cargo run -j2 -p unified-news --example wave18_live
//! Exit 0 only if fa+ps sources are healthy and console/reader
//! checks hold. Prints one JSON object.

use unified_news::admin::SessionClaims;
use unified_news::bundled::{bundled_pack, probe_bundled_health};
use unified_news::console::{
    parse_reader_route, reader_manifest, render_console_html, render_reader_html, ConsoleState,
    ReaderRoute, ReaderState, CONSOLE_VIEWS,
};
use unified_news::fetch::FetchOptions;
use unified_news::pipeline::FeedState;
use unified_news::store::NewsDb;

fn main() {
    let opts = FetchOptions {
        timeout: std::time::Duration::from_secs(15),
        ..Default::default()
    };
    let now_ms = unified_core::now_ms();
    let mut db = NewsDb::new();
    let mut states: Vec<FeedState> = Vec::new();
    let rows = probe_bundled_health(&mut db, &mut states, &opts, now_ms);
    let healthy = rows.iter().filter(|r| r.ok && r.items_seen > 0).count();
    let fa_ps_ok = rows
        .iter()
        .filter(|r| r.language == "fa" || r.language == "ps")
        .all(|r| r.ok && r.items_seen > 0);
    let articles = db.len();
    let languages: Vec<String> = {
        let mut langs: Vec<String> = db.articles.iter().map(|a| a.language.clone()).collect();
        langs.sort();
        langs.dedup();
        langs
    };

    let mut console = ConsoleState::new(db, bundled_pack());
    console.states = states;
    let admin = SessionClaims {
        username: "wave18-live".into(),
        role: "SUPER_ADMIN".into(),
        expires_unix: i64::MAX,
    };
    let views_ok = CONSOLE_VIEWS.iter().all(|view| {
        render_console_html(&console, &admin, view, now_ms)
            .map(|html| html.contains("News editorial console"))
            .unwrap_or(false)
    });
    let first_title = console
        .db
        .articles
        .first()
        .map(|a| a.title.clone())
        .unwrap_or_default();
    let duplicate_check = console.mutate(
        &admin,
        "article.duplicate_check",
        &serde_json::json!({ "title": first_title }),
        now_ms,
    );
    let push_preview = console.mutate(
        &admin,
        "push.preview",
        &serde_json::json!({ "topic": "breaking", "title": "Wave 18 live check" }),
        now_ms,
    );
    let viewer_denied = console
        .mutate(
            &SessionClaims { username: "viewer".into(), role: "VIEWER".into(), expires_unix: i64::MAX },
            "push.send",
            &serde_json::json!({ "topic": "breaking", "title": "x", "confirm": true }),
            now_ms,
        )
        .is_err();

    let mut reader = ReaderState::new();
    reader.settings.language = "fa".into();
    let first_id = console.db.articles.first().map(|a| a.id.clone()).unwrap_or_default();
    reader.toggle_saved(&first_id);
    let reader_routes = [
        ReaderRoute::Home,
        ReaderRoute::Saved,
        ReaderRoute::Notifications,
        ReaderRoute::Sources,
        ReaderRoute::Settings,
        ReaderRoute::Article(first_id.clone()),
    ];
    let reader_ok = reader_routes.iter().all(|route| {
        render_reader_html(&console.db, &console.pack, &reader, route, now_ms)
            .map(|html| html.contains("Afghanistan News"))
            .unwrap_or(false)
    });
    let deep_link_ok = parse_reader_route(&format!("app://article/{first_id}"))
        .map(|route| route == ReaderRoute::Article(first_id.clone()))
        .unwrap_or(false);

    let checks_ok = fa_ps_ok
        && articles > 0
        && views_ok
        && duplicate_check.is_ok()
        && push_preview.is_ok()
        && viewer_denied
        && reader_ok
        && deep_link_ok
        && reader_manifest()["display"] == "standalone";
    println!(
        "{}",
        serde_json::json!({
            "bundled": rows,
            "bundledHealthy": healthy,
            "bundledTotal": rows.len(),
            "articlesStored": articles,
            "languages": languages,
            "consoleViewsRendered": CONSOLE_VIEWS.len(),
            "consoleViewsOk": views_ok,
            "duplicateCheckOk": duplicate_check.is_ok(),
            "pushPreviewAudience": push_preview.map(|v| v["audience"].clone()).unwrap_or(serde_json::Value::Null),
            "viewerPushDenied": viewer_denied,
            "readerRoutesOk": reader_ok,
            "deepLinkOk": deep_link_ok,
            "auditEntries": console.audit.entries.len(),
            "all_ok": checks_ok,
        })
    );
    if !checks_ok {
        std::process::exit(1);
    }
}
