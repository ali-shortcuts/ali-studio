//! Wave-19 news scenario (local only, v0.1): worker scheduler tick
//! over a loopback fixture feed, FCM delivery mock + credential
//! fail-closed, console/reader data APIs, PWA asset table, APK
//! plan, backup verify. No real FCM, no external host.
//!
//! Run: cargo run -j2 -p unified-news --example wave19_worker_fcm_pwa

use std::io::{Read, Write};
use unified_news::admin::SessionClaims;
use unified_news::bundled::bundled_pack;
use unified_news::console::{reader_action, reader_data, ConsoleState, ReaderRoute, ReaderState};
use unified_news::fcm::{AccessToken, FcmCredentials, FcmDelivery, MockFcmTransport};
use unified_news::fetch::{FetchOptions, RetryPolicy};
use unified_news::opml::parse_opml;
use unified_news::platform::{export_backup, seed_fixtures, verify_backup};
use unified_news::pwa::{apk_packaging_plan, pwa_assets};
use unified_news::store::NewsDb;
use unified_news::worker::{WorkerConfig, WorkerScheduler};

fn main() {
    // Loopback fixture feed server (two accepts: tick + spare).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else { break };
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let body = r#"<?xml version="1.0"?><rss version="2.0"><channel>
              <title>Fixture</title>
              <item><title>Kabul road reopened after repairs</title>
                <link>https://a.example/story/1</link>
                <description>Road summary</description><guid>s-1</guid></item>
              </channel></rss>"#;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/rss+xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    let feed_url = format!("http://127.0.0.1:{port}/feed.xml");
    let pack = parse_opml(&format!(
        r#"<opml><body><outline text="F" categoryKey="afghanistan-direct-news">
          <outline text="Fixture" xmlUrl="{feed_url}" language="en" scope="afghanistan" sourceType="validated-direct"/>
        </outline></body></opml>"#
    ));
    let config = WorkerConfig::from_env_map([("NEWS_WORKER_WAVE", "1")]).unwrap();
    let mut scheduler = WorkerScheduler::new(config).unwrap();
    let mut db = NewsDb::new();
    let opts = FetchOptions { allow_private: true, env_proxy: false, ..Default::default() };
    let retry = RetryPolicy { max_attempts: 1, ..Default::default() };
    let now = 1_700_000_000_000u128;
    let tick = scheduler.tick(&mut db, &pack, &opts, &retry, "wave19", now);
    let tick2 = scheduler.tick(&mut db, &pack, &opts, &retry, "wave19", now);
    let worker_ok = tick.pipeline.feeds_ok == 1
        && tick.pipeline.totals.inserted == 1
        && tick2.plan.skipped_not_due == 1;

    // FCM: dry-run without credentials; mock sent with credentials.
    let dry = FcmDelivery::new(None, MockFcmTransport::new());
    let dry_outcome = dry.deliver("breaking", "Title", "Body", "art_1", None, 1_700_000_000);
    let credentials = FcmCredentials::from_service_account_json(
        r#"{"type":"service_account","project_id":"afghanistan-news-test",
            "client_email":"fcm@afghanistan-news-test.iam.gserviceaccount.com",
            "private_key":"-----BEGIN PRIVATE KEY-----\nMOCK\n-----END PRIVATE KEY-----\n"}"#,
    )
    .unwrap();
    let delivery = FcmDelivery::new(Some(credentials), MockFcmTransport::new());
    delivery.transport().expect_sent("projects/afghanistan-news-test/messages/1");
    let token = AccessToken::new("ya29.mock-access-token-value-123456", 2_000_000_000).unwrap();
    let sent = delivery.deliver("breaking", "Title", "Body", "art_1", Some(&token), 1_700_000_000);
    let fcm_ok = dry_outcome.status_label() == "DRY_RUN"
        && dry.transport().call_count() == 0
        && sent.status_label() == "SENT";

    // Console + reader data APIs over a seeded store.
    let mut console = ConsoleState::new(NewsDb::new(), bundled_pack());
    seed_fixtures(&mut console.db, now);
    let editor = SessionClaims {
        username: "wave19".into(),
        role: "EDITOR".into(),
        expires_unix: i64::MAX,
    };
    let console_data = console.data_api(&editor, "dashboard", &serde_json::json!({}), now);
    let mut reader = ReaderState::new();
    reader.settings.language = "en".into();
    let reader_home = reader_data(&console.db, &console.pack, &reader, &ReaderRoute::Home, now);
    let first_id = console.db.articles.first().map(|a| a.id.clone()).unwrap_or_default();
    let saved = reader_action(
        &mut reader,
        "reader.toggle_saved",
        &serde_json::json!({ "id": first_id }),
        now,
    );
    let data_ok = console_data.is_ok() && reader_home.is_ok() && saved.is_ok();

    // PWA assets + APK plan + backup verify.
    let assets = pwa_assets(&reader.saved_ids);
    let plan = apk_packaging_plan();
    let bundle = export_backup(
        &console.db,
        &console.pack,
        &console.states,
        &console.audit,
        &console.imports,
        &console.push_ledger,
        now,
    )
    .unwrap();
    let verified = verify_backup(&bundle).unwrap();
    let pwa_ok = assets.len() == 5
        && plan["route"].as_str().unwrap_or_default().contains("Trusted Web Activity")
        && verified["ok"] == true;

    let all_ok = worker_ok && fcm_ok && data_ok && pwa_ok;
    println!(
        "{}",
        serde_json::json!({
            "workerTick": tick.to_json(),
            "workerSecondTickSkippedNotDue": tick2.plan.skipped_not_due,
            "fcmDryRun": dry_outcome.to_json(),
            "fcmMockSent": sent.to_json(),
            "consoleDataOk": console_data.is_ok(),
            "readerDataOk": reader_home.is_ok(),
            "pwaAssets": assets.iter().map(|a| a.path).collect::<Vec<_>>(),
            "apkRoute": plan["route"],
            "backupVerified": verified,
            "all_ok": all_ok,
        })
    );
    if !all_ok {
        std::process::exit(1);
    }
}
