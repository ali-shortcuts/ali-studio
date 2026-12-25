//! Wave-20 deeper mock end-to-end: webhook lifecycle (validated
//! registration, sanitized info/health, secret-checked receiver
//! ingestion with exactly-once dedup, explicit-drop delete), media
//! album + sanitized `getFile`, and the dashboard equivalent with
//! webhook/schedule/reporting sections. Mock-proven only — real
//! Telegram stays unproven until the owner's bot/test-group proof.

use crate::automation::{AutomationEngine, Rule, RuleAction, Trigger};
use crate::bot_api::{BotApi, MockTransport, SetWebhookOptions};
use crate::dashboard::{dashboard_snapshot, render_dashboard_html, DashboardInputs};
use crate::evidence::EvidenceBundle;
use crate::ingestion::{
    IngestConfig, Ingestor, MemoryStore, VecMonitorSink, WebhookReceiver, WebhookSecret,
};
use crate::media::{MediaGroupItem, MediaKind, MediaSource};
use crate::model::{BotPermissions, BotToken, ChatType, ManagedChat};
use crate::reporting::ReportCase;
use crate::schedule::{Recurrence, Schedule, ScheduleRule, ScheduledAction};
use serde_json::{json, Value};

/// Deterministic wave-20 scenario. Returns the report JSON; every
/// invariant is checked inside and any failure is an `Err`.
/// The token sentinel, webhook secret, caption marker, webhook URL
/// path and `getFile` path are all scanned for leaks across every
/// rendered surface.
pub fn run_mock_wave20() -> Result<Value, String> {
    const SENTINEL: &str = "999000111:AAFakeSentinelWave20TokenValueXYZabc";
    const SECRET: &str = "wave20_secret-1";
    const CAPTION_MARKER: &str = "WAVE20CAPTIONMARKER";
    const HOOK_PATH: &str = "secret-hook-path-segment";
    const FILE_PATH: &str = "photos/file_20-secret-path.jpg";
    let now: i64 = 20_370 * 86_400;
    let chat_id: i64 = -1001;

    let mock = MockTransport::new();
    let message = |id: i64| {
        json!({
            "message_id": id, "date": now,
            "chat": { "id": chat_id, "type": "supergroup", "title": "Own group" }
        })
    };
    mock.expect_ok("setWebhook", json!(true));
    mock.expect_ok(
        "getWebhookInfo",
        json!({
            "url": format!("https://example.invalid/{HOOK_PATH}"),
            "has_custom_certificate": false,
            "pending_update_count": 150,
            "last_error_date": now - 600,
            "last_error_message": "Wrong response from the webhook: 502",
            "max_connections": 40,
            "ip_address": "203.0.113.7",
            "allowed_updates": ["message", "chat_member"]
        }),
    );
    mock.expect_ok("sendMediaGroup", json!([message(51), message(52), message(53)]));
    mock.expect_ok(
        "getFile",
        json!({
            "file_id": "AgACAgIAAxkBAAIxyz_123",
            "file_unique_id": "AQADxyz",
            "file_size": 12345,
            "file_path": FILE_PATH
        }),
    );
    mock.expect_ok("deleteWebhook", json!(true));

    let api = BotApi::new(BotToken::new(SENTINEL).map_err(|e| e)?, mock);

    // 1. Local webhook guards refuse and send nothing.
    let bad = [
        api.set_webhook("http://example.invalid/hook", SECRET).is_err(),
        api.set_webhook("https://example.invalid:9999/hook", SECRET).is_err(),
        api.set_webhook("https://user:pass@example.invalid/hook", SECRET).is_err(),
        api.set_webhook("https://example.invalid/hook", "bad secret!").is_err(),
        api.set_webhook_with_options(
            "https://example.invalid/hook",
            SECRET,
            &SetWebhookOptions { max_connections: Some(101), ..Default::default() },
        )
        .is_err(),
        api.set_webhook_with_options(
            "https://example.invalid/hook",
            SECRET,
            &SetWebhookOptions {
                allowed_updates: Some(vec!["message".into(), "not_a_kind".into()]),
                ..Default::default()
            },
        )
        .is_err(),
    ];
    let guards_ok = bad.iter().all(|b| *b) && api.transport().call_count() == 0;

    // 2. Valid registration with options, then sanitized info/health.
    api.set_webhook_with_options(
        &format!("https://example.invalid:8443/{HOOK_PATH}"),
        SECRET,
        &SetWebhookOptions {
            max_connections: Some(40),
            drop_pending_updates: false,
            allowed_updates: Some(vec!["message".into(), "chat_member".into(), "message".into()]),
        },
    )
    .map_err(|e| e.to_string())?;
    let info = api.get_webhook_info().map_err(|e| e.to_string())?;
    let health = info.health(now);
    let webhook_ok = info.webhook_active
        && info.pending_update_count == 150
        && info.ip_address_present
        && health.polling_conflict
        && health.backlog_level == "severe"
        && health.last_error_age_secs == Some(600);

    // 3. Receiver ingestion: wrong secret rejected, right secret
    //    processed exactly once across a Telegram retry.
    let sink = VecMonitorSink::new();
    let engine = AutomationEngine::new(
        vec![Rule {
            id: "spam-review".into(),
            chat_id,
            trigger: Trigger::SpamScoreAtLeast(40),
            action: RuleAction::QueueReview,
            enabled: true,
        }],
        true,
    );
    let mut ing = Ingestor::open(
        MemoryStore::new(),
        engine,
        IngestConfig::default(),
        Box::new(sink.clone()),
    )
    .map_err(|e| e.to_string())?;
    let receiver = WebhookReceiver::new(WebhookSecret::new(SECRET).map_err(|e| e)?);
    let body = serde_json::to_vec(&json!({
        "update_id": 7001,
        "message": {
            "message_id": 61, "date": now,
            "chat": { "id": chat_id, "type": "supergroup", "title": "Own group" },
            "from": { "id": 42, "is_bot": false, "first_name": "Member" },
            "text": "hello"
        }
    }))
    .map_err(|e| e.to_string())?;
    let rejected = ing.handle_webhook(&receiver, Some("wrong-secret"), &body, now).is_err();
    let first = ing
        .handle_webhook(&receiver, Some(SECRET), &body, now)
        .map_err(|e| e.to_string())?;
    let retry = ing
        .handle_webhook(&receiver, Some(SECRET), &body, now)
        .map_err(|e| e.to_string())?;
    let ingest_ok = rejected && !first.duplicate && retry.duplicate;

    // 4. Media album + guards + sanitized getFile.
    let album = api
        .send_media_group(
            chat_id,
            &[
                MediaGroupItem {
                    kind: MediaKind::Photo,
                    source: MediaSource::FileId("AgACAgIAAxkBAAIxyz_123".into()),
                    caption: Some(CAPTION_MARKER.into()),
                    has_spoiler: false,
                },
                MediaGroupItem {
                    kind: MediaKind::Video,
                    source: MediaSource::Url("https://example.com/clip.mp4".into()),
                    caption: None,
                    has_spoiler: true,
                },
                MediaGroupItem {
                    kind: MediaKind::Photo,
                    source: MediaSource::FileId("AgACAgIAAxkBAAIxyz_456".into()),
                    caption: None,
                    has_spoiler: false,
                },
            ],
            false,
            None,
        )
        .map_err(|e| e.to_string())?;
    let calls_before = api.transport().call_count();
    let album_guards = [
        // Too few, mixed families, ungroupable kind.
        api.send_media_group(
            chat_id,
            &[MediaGroupItem {
                kind: MediaKind::Photo,
                source: MediaSource::FileId("AgACAgIAAxkBAAIxyz_123".into()),
                caption: None,
                has_spoiler: false,
            }],
            false,
            None,
        )
        .is_err(),
        api.send_media_group(
            chat_id,
            &[
                MediaGroupItem {
                    kind: MediaKind::Photo,
                    source: MediaSource::FileId("AgACAgIAAxkBAAIxyz_123".into()),
                    caption: None,
                    has_spoiler: false,
                },
                MediaGroupItem {
                    kind: MediaKind::Document,
                    source: MediaSource::FileId("BQACAgIAAxkBAAIxyz_123".into()),
                    caption: None,
                    has_spoiler: false,
                },
            ],
            false,
            None,
        )
        .is_err(),
        api.send_media_group(
            chat_id,
            &[
                MediaGroupItem {
                    kind: MediaKind::Voice,
                    source: MediaSource::FileId("AwACAgIAAxkBAAIxyz_123".into()),
                    caption: None,
                    has_spoiler: false,
                },
                MediaGroupItem {
                    kind: MediaKind::Voice,
                    source: MediaSource::FileId("AwACAgIAAxkBAAIxyz_456".into()),
                    caption: None,
                    has_spoiler: false,
                },
            ],
            false,
            None,
        )
        .is_err(),
    ];
    let album_ok = album.len() == 3
        && album_guards.iter().all(|b| *b)
        && api.transport().call_count() == calls_before;
    let file = api.get_file("AgACAgIAAxkBAAIxyz_123").map_err(|e| e.to_string())?;
    let file_ok = file.has_file_path && file.file_size == Some(12345);

    // 5. Dashboard equivalent with webhook/schedule/reporting.
    let chats = vec![ManagedChat {
        chat_id,
        chat_type: ChatType::Supergroup,
        title: "Own group".into(),
        username: Some("own_group".into()),
        member_count: 128,
        permissions: BotPermissions {
            can_delete_messages: true,
            can_restrict_members: true,
            can_invite_users: true,
            can_pin_messages: true,
            can_manage_chat: false,
        },
        automation_enabled: true,
        dry_run: true,
        registered_at: now - 86_400,
    }];
    let mut schedule = Schedule::new();
    schedule
        .add_rule(ScheduleRule {
            id: "daily-digest".into(),
            chat_id,
            action: ScheduledAction::AnalyticsDigest,
            recurrence: Recurrence::Daily {
                start_unix: now - 86_400,
                minute_of_day_utc: 540,
            },
            enabled: true,
            expires_at_unix: 0,
            max_occurrences: 0,
            catch_up_once: true,
            created_at_unix: now - 86_400,
        })
        .map_err(|e| e)?;
    let proposed = schedule.propose_due(now);
    let bundle = EvidenceBundle::new(
        "wave20-case-1",
        crate::evidence::ReportCategory::ScamFraud,
        now,
        "mock case",
        crate::evidence::TargetType::Username,
        "suspect_example",
        "Mock scam case",
        "Deterministic mock evidence bundle.",
        None,
        Vec::new(),
    )
    .map_err(|e| e.to_string())?;
    let cases = vec![ReportCase::new(bundle)];
    let inputs = DashboardInputs {
        chats: &chats,
        analytics: None,
        review: None,
        ingestion: None,
        readiness: None,
        webhook: Some(&info),
        schedule: Some(&schedule),
        report_cases: Some(&cases),
        mock: true,
        now_unix: now,
    };
    let snapshot = dashboard_snapshot(&inputs);
    let html = render_dashboard_html(&inputs);
    let dashboard_ok = snapshot["webhook"]["backlogLevel"] == json!("severe")
        && snapshot["schedule"]["rules"] == json!(1)
        && snapshot["reporting"]["cases"] == json!(1)
        && snapshot["completeness"]["webhook"] == json!(true)
        && html.contains("Webhook")
        && html.contains("Scheduled automation")
        && html.contains("Reporting Center")
        && html.contains("Mock data");

    // 6. Explicit-drop delete returns to polling.
    api.delete_webhook_with(true).map_err(|e| e.to_string())?;

    let methods: Vec<String> = api
        .transport()
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(method, _)| method.clone())
        .collect();
    // Leak scan: rendered surfaces must never carry the token, the
    // webhook secret/path, the caption marker or the file path.
    // (Mock call params legitimately carry url/secret/caption — that
    // is the API call itself, so they are not a rendered surface.)
    let surfaces = format!(
        "{}{}{:?}{:?}",
        serde_json::to_string(&snapshot).unwrap_or_default(),
        html,
        info,
        file,
    );
    let leak_free = !surfaces.contains(SENTINEL)
        && !surfaces.contains(SECRET)
        && !surfaces.contains(HOOK_PATH)
        && !surfaces.contains(CAPTION_MARKER)
        && !surfaces.contains(FILE_PATH)
        && !surfaces.contains("203.0.113.7");
    let all_ok = guards_ok && webhook_ok && ingest_ok && album_ok && file_ok && dashboard_ok && leak_free;
    let report = json!({
        "mock": true,
        "realTelegramProven": false,
        "webhookGuardsRefusedLocally": guards_ok,
        "webhookHealth": health,
        "receiverExactlyOnce": ingest_ok,
        "albumMessages": album.len(),
        "albumGuardsRefusedLocally": album_ok,
        "fileInfoSanitized": file_ok,
        "scheduleProposed": proposed.len(),
        "dashboardSections": {
            "webhook": snapshot["webhook"]["backlogLevel"],
            "scheduleRules": snapshot["schedule"]["rules"],
            "reportingCases": snapshot["reporting"]["cases"],
        },
        "methods": methods,
        "leakFree": leak_free,
        "allOk": all_ok,
    });
    if !all_ok {
        return Err(format!("mock wave20 invariant failed: {report}"));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wave20_mock_end_to_end() {
        let report = run_mock_wave20().unwrap();
        assert_eq!(report["allOk"], json!(true));
        assert_eq!(report["realTelegramProven"], json!(false));
        assert_eq!(report["albumMessages"], json!(3));
        let methods = report["methods"].as_array().unwrap();
        for expected in ["setWebhook", "getWebhookInfo", "sendMediaGroup", "getFile", "deleteWebhook"] {
            assert!(
                methods.iter().any(|m| m.as_str() == Some(expected)),
                "missing {expected}: {methods:?}"
            );
        }
    }
}
