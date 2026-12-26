//! Wave-18 dashboard surface (the coordinator-wiring gap, closed
//! in-crate): one snapshot value + one self-contained English HTML
//! page over the library surfaces that already existed — managed
//! chats, analytics rollup/trend, human-review queues, ingestion
//! health and readiness. The unified binary only has to serve the
//! HTML / JSON; no telegram logic lives in the transport layer.
//!
//! Privacy by construction: ids, counts, English summaries and chat
//! titles (escaped data) only. Never the bot token, never message
//! text, never member lists. `real_telegram_proven` is carried
//! through from readiness and stays false until the owner's bot
//! proof; the mock scenario is labelled mock in every output.

use crate::analytics::Analytics;
use crate::automation::ReviewQueueStats;
use crate::bot_api::WebhookInfo;
use crate::ingestion::IngestHealth;
use crate::model::{redact_token_like, ManagedChat};
use crate::readiness::ReadinessReport;
use crate::reporting::{CaseStatus, ReportCase};
use crate::schedule::{OccurrenceStatus, Schedule};
use serde_json::{json, Value};

/// Everything the dashboard renders, supplied by the caller from the
/// live (or mock) library state. All fields optional except chats so
/// a fresh install renders an honest empty dashboard.
#[derive(Default)]
pub struct DashboardInputs<'a> {
    pub chats: &'a [ManagedChat],
    pub analytics: Option<&'a Analytics>,
    pub review: Option<ReviewQueueStats>,
    pub ingestion: Option<&'a IngestHealth>,
    pub readiness: Option<&'a ReadinessReport>,
    /// Wave 20: sanitized webhook state (never the URL/secret).
    pub webhook: Option<&'a WebhookInfo>,
    /// Wave 20: scheduled-automation rules/occurrences (counts).
    pub schedule: Option<&'a Schedule>,
    /// Wave 20: Reporting Center cases (status counts only; no
    /// evidence text or target details on the dashboard).
    pub report_cases: Option<&'a [ReportCase]>,
    /// True for the deterministic mock scenario; labelled everywhere.
    pub mock: bool,
    pub now_unix: i64,
}

fn chat_type_label(chat: &ManagedChat) -> &'static str {
    use crate::model::ChatType;
    match chat.chat_type {
        ChatType::Private => "private",
        ChatType::Group => "group",
        ChatType::Supergroup => "supergroup",
        ChatType::Channel => "channel",
    }
}

/// JSON snapshot for the console/API (`GET /api/telegram/dashboard`
/// shape): rollup, per-chat trend/insights summaries, review queue,
/// ingestion health, readiness verdict. Counts/ids/English only.
pub fn dashboard_snapshot(inputs: &DashboardInputs) -> Value {
    let rollup = inputs.analytics.map(|a| a.rollup(inputs.now_unix));
    let chats: Vec<Value> = inputs
        .chats
        .iter()
        .map(|chat| {
            let trend = inputs.analytics.map(|a| a.trend(chat.chat_id, inputs.now_unix));
            let snapshot = inputs.analytics.map(|a| a.snapshot(chat.chat_id));
            json!({
                "chatId": chat.chat_id,
                // A chat title/username is attacker-controlled data:
                // a token pasted into it must never reach the
                // dashboard JSON or HTML.
                "title": redact_token_like(&chat.title),
                "username": chat.username.as_deref().map(redact_token_like),
                "type": chat_type_label(chat),
                "memberCount": chat.member_count,
                "automationEnabled": chat.automation_enabled,
                "dryRun": chat.dry_run,
                "registeredAtUnix": chat.registered_at,
                "permissions": {
                    "canDeleteMessages": chat.permissions.can_delete_messages,
                    "canRestrictMembers": chat.permissions.can_restrict_members,
                    "canInviteUsers": chat.permissions.can_invite_users,
                    "canPinMessages": chat.permissions.can_pin_messages,
                    "canManageChat": chat.permissions.can_manage_chat,
                },
                "capabilityNotes": chat.capability_notes(),
                "summary": snapshot.as_ref().map(|s| s.summary_en()),
                "trend": trend.as_ref().map(|t| json!({
                    "direction": format!("{:?}", t.direction).to_lowercase(),
                    "messagesCurrent7d": t.messages_current_7d,
                    "messagesPrior7d": t.messages_prior_7d,
                    "netCurrent7d": t.net_current_7d,
                    "anomalies": t.anomalies_en,
                    "summary": t.summary_en,
                })),
            })
        })
        .collect();
    json!({
        "mock": inputs.mock,
        "realTelegramProven": inputs.readiness.map(|r| r.real_telegram_proven).unwrap_or(false),
        "generatedAtUnix": inputs.now_unix,
        "rollup": rollup.as_ref().map(|r| json!({
            "chats": r.chats,
            "totalMembers": r.total_members,
            "messages7d": r.messages_7d,
            "joins7d": r.joins_7d,
            "leaves7d": r.leaves_7d,
            "net7d": r.net_7d,
            "busiestChatId": r.busiest_chat_id,
            "attention": r.attention.iter().map(|a| json!({
                "chatId": a.chat_id, "reasons": a.reasons_en,
            })).collect::<Vec<_>>(),
            "summary": r.summary_en,
        })),
        "chats": chats,
        "reviewQueue": inputs.review.as_ref().map(|r| json!({
            "pending": r.pending,
            "approved": r.approved,
            "rejected": r.rejected,
            "pendingProposeBan": r.pending_propose_ban,
            "pendingProposeRestrict": r.pending_propose_restrict,
            "pendingReviewOnly": r.pending_review_only,
            "oldestPendingAgeSecs": r.oldest_pending_age_secs,
            "pendingOver24h": r.pending_over_24h,
        })),
        "ingestion": inputs.ingestion.map(|h| json!({
            "nextOffset": h.next_offset,
            "processed": h.stats.processed,
            "duplicates": h.stats.duplicates,
            "scamFlags": h.stats.scam_flags,
            "automationQueued": h.stats.automation_queued,
            "pending": {
                "automation": h.pending.automation_pending,
                "scam": h.pending.scam_pending,
                "joinRequests": h.pending.join_requests_pending,
                "over24h": h.pending.pending_over_24h,
            },
            "warnings": h.warnings_en,
            "summary": h.summary_en,
        })),
        "readiness": inputs.readiness.map(|r| json!({
            "verdict": r.verdict.as_str(),
            "mock": r.mock,
            "botUsername": r.bot_username.as_deref().map(redact_token_like),
            "pendingScamReviews": r.pending_scam_reviews,
            "pendingAutomationReviews": r.pending_automation_reviews,
            "pendingJoinRequests": r.pending_join_requests,
            "checks": r.checks.iter().map(|c| json!({
                "id": redact_token_like(&c.id), "label": redact_token_like(&c.label),
                "status": c.status.as_str(), "detail": redact_token_like(&c.detail),
                "nextStep": c.next_step.as_deref().map(redact_token_like),
            })).collect::<Vec<_>>(),
        })),
        // Wave 20 sections: webhook health, schedule, reporting.
        "webhook": inputs.webhook.map(|w| {
            let health = w.health(inputs.now_unix);
            json!({
                "active": w.webhook_active,
                "pollingConflict": health.polling_conflict,
                "pendingUpdateCount": w.pending_update_count,
                "backlogLevel": health.backlog_level,
                "lastErrorAgeSecs": health.last_error_age_secs,
                "hasCustomCertificate": w.has_custom_certificate,
                "maxConnections": w.max_connections,
                "allowedUpdates": w.allowed_updates,
                "summary": health.summary_en,
            })
        }),
        "schedule": inputs.schedule.map(|s| {
            let count = |status: OccurrenceStatus| {
                s.occurrences().iter().filter(|o| o.status == status).count()
            };
            json!({
                "rules": s.rules().len(),
                "pendingApproval": count(OccurrenceStatus::PendingApproval),
                "approved": count(OccurrenceStatus::Approved),
                "executed": count(OccurrenceStatus::Executed),
                "rejected": count(OccurrenceStatus::Rejected),
                "expired": count(OccurrenceStatus::Expired),
                "failed": count(OccurrenceStatus::Failed),
            })
        }),
        "reporting": inputs.report_cases.map(|cases| {
            let count = |status: CaseStatus| {
                cases.iter().filter(|c| c.status == status).count()
            };
            json!({
                "cases": cases.len(),
                "draft": count(CaseStatus::Draft),
                "ready": count(CaseStatus::Ready),
                "submitted": count(CaseStatus::Submitted),
                "underReview": count(CaseStatus::UnderReview),
                "actionTaken": count(CaseStatus::ActionTaken),
                "rejected": count(CaseStatus::Rejected),
                "note": "Evidence bundles for Telegram's official report flow; \
                         a ban is Telegram's decision, never guaranteed.",
            })
        }),
        "totals": {
            "chats": inputs.chats.len(),
            "members": inputs.chats.iter()
                .fold(0i64, |acc, c| acc.saturating_add(c.member_count.max(0))),
            "automationOn": inputs.chats.iter().filter(|c| c.automation_enabled).count(),
            "dryRun": inputs.chats.iter().filter(|c| c.dry_run).count(),
            "channels": inputs.chats.iter()
                .filter(|c| matches!(c.chat_type, crate::model::ChatType::Channel)).count(),
            "groups": inputs.chats.iter()
                .filter(|c| !matches!(c.chat_type, crate::model::ChatType::Channel)).count(),
        },
        // Wave-19 completeness: which dashboard sections have data
        // and which are honestly absent, so a frontend never has
        // to guess whether null means empty or unwired.
        "completeness": {
            "chats": !inputs.chats.is_empty(),
            "analytics": inputs.analytics.is_some(),
            "reviewQueue": inputs.review.is_some(),
            "ingestion": inputs.ingestion.is_some(),
            "readiness": inputs.readiness.is_some(),
            "webhook": inputs.webhook.is_some(),
            "schedule": inputs.schedule.is_some(),
            "reporting": inputs.report_cases.is_some(),
            "realTelegramProven": inputs.readiness
                .map(|r| r.real_telegram_proven).unwrap_or(false),
        },
        "nextSteps": next_steps(inputs),
        "boundaries": [
            "Lawful Bot API only: the owner's own chats where the bot is administrator.",
            "No spam, forced member adding, mass/fake reporting, or artificial engagement.",
            "Destructive actions only after human approval; a ban is Telegram's decision.",
        ],
    })
}

/// Concrete next steps derived from what is missing/pending —
/// English, actionable, never claiming real Telegram proof.
fn next_steps(inputs: &DashboardInputs) -> Vec<String> {
    let mut steps: Vec<String> = Vec::new();
    if inputs.chats.is_empty() {
        steps.push(
            "Add the bot as administrator in your own group or channel, then register it by id or @username."
                .into(),
        );
    }
    if let Some(review) = &inputs.review {
        if review.pending > 0 {
            steps.push(format!(
                "Review {} pending item(s); nothing destructive runs without your approval.",
                review.pending
            ));
        }
        if review.pending_over_24h > 0 {
            steps.push(format!(
                "{} review item(s) have waited over 24 hours.",
                review.pending_over_24h
            ));
        }
    }
    if inputs.ingestion.is_none() && !inputs.chats.is_empty() {
        steps.push("Start ingestion (polling or webhook) to observe new messages.".into());
    }
    if inputs.analytics.is_none() && !inputs.chats.is_empty() {
        steps.push("Analytics appear after ingestion observes events.".into());
    }
    match inputs.readiness {
        None => steps.push("Run the readiness self-check before relying on this section.".into()),
        Some(report) if !report.real_telegram_proven => steps.push(
            "Real Telegram is not proven yet: connect your bot through the secure token route and run the readiness checklist in your test group."
                .into(),
        ),
        _ => {}
    }
    if let Some(webhook) = inputs.webhook {
        if webhook.webhook_active && webhook.pending_update_count > 100 {
            steps.push(format!(
                "Webhook backlog is severe ({} pending updates): check the receiver \
                 is reachable over HTTPS and answering 200.",
                webhook.pending_update_count
            ));
        } else if webhook.webhook_active && webhook.last_error_message.is_some() {
            steps.push(
                "The webhook recorded a delivery error; check the receiver, or delete \
                 the webhook to return to polling."
                    .into(),
            );
        }
    }
    if let Some(schedule) = inputs.schedule {
        let pending = schedule.pending().len();
        if pending > 0 {
            steps.push(format!(
                "{pending} scheduled occurrence(s) wait for your approval; \
                 nothing sends without it."
            ));
        }
    }
    if let Some(cases) = inputs.report_cases {
        let ready = cases.iter().filter(|c| c.status == CaseStatus::Ready).count();
        if ready > 0 {
            steps.push(format!(
                "{ready} evidence case(s) are ready to submit through Telegram's \
                 official report flow."
            ));
        }
    }
    if inputs.mock {
        steps.push("This is mock data; connect a real bot for live numbers.".into());
    }
    steps
}

pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => escape_html(s),
        Value::Null => "-".into(),
        other => escape_html(&other.to_string()),
    }
}

/// Self-contained dashboard HTML (English UI; chat titles are escaped
/// data). No scripts, no external assets, no secrets — the transport
/// layer can serve it as-is behind its own auth.
pub fn render_dashboard_html(inputs: &DashboardInputs) -> String {
    let snap = dashboard_snapshot(inputs);
    let mut html = String::new();
    html.push_str(
        "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>Telegram dashboard</title><style>\
         body{font-family:system-ui,sans-serif;margin:1rem;max-width:60rem}\
         .card{border:1px solid #8884;border-radius:.5rem;padding:.75rem;margin:.5rem 0}\
         .warn{background:#f59e0b22}.badge{font-weight:700}\
         table{border-collapse:collapse}td,th{border:1px solid #8884;padding:.3rem .6rem;text-align:left}\
         </style></head><body><h1>Telegram dashboard</h1>",
    );
    if inputs.mock {
        html.push_str(
            "<p class=\"card warn\"><span class=\"badge\">Mock data.</span> \
             This is the deterministic mock scenario; real Telegram is not proven yet.</p>",
        );
    }
    if let Some(rollup) = snap.get("rollup").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Overview</h2><p>{}</p>\
             <p>Chats: {} · Members: {} · Messages (7d): {} · Net members (7d): {}</p></section>",
            text(&rollup["summary"]),
            text(&rollup["chats"]),
            text(&rollup["totalMembers"]),
            text(&rollup["messages7d"]),
            text(&rollup["net7d"]),
        ));
        if let Some(attention) = rollup["attention"].as_array() {
            if !attention.is_empty() {
                html.push_str("<section class=\"card warn\"><h2>Needs a human look</h2><ul>");
                for item in attention {
                    html.push_str(&format!("<li>Chat {}: ", text(&item["chatId"])));
                    if let Some(reasons) = item["reasons"].as_array() {
                        let joined: Vec<String> = reasons.iter().map(text).collect();
                        html.push_str(&joined.join(" "));
                    }
                    html.push_str("</li>");
                }
                html.push_str("</ul></section>");
            }
        }
    }
    html.push_str("<section class=\"card\"><h2>Managed chats</h2>");
    if inputs.chats.is_empty() {
        html.push_str(
            "<p>No chats registered yet. Add the bot as administrator in your own \
             group or channel, then register it by id or @username.</p>",
        );
    } else {
        html.push_str(
            "<table><tr><th>Chat</th><th>Type</th><th>Members</th>\
             <th>Automation</th><th>Trend</th></tr>",
        );
        if let Some(chats) = snap["chats"].as_array() {
            for chat in chats {
                let automation = if chat["automationEnabled"].as_bool().unwrap_or(false) {
                    if chat["dryRun"].as_bool().unwrap_or(false) {
                        "on (dry-run)"
                    } else {
                        "on"
                    }
                } else {
                    "off"
                };
                html.push_str(&format!(
                    "<tr><td>{}</td><td>{}</td><td>{}</td><td>{}</td><td>{}</td></tr>",
                    text(&chat["title"]),
                    text(&chat["type"]),
                    text(&chat["memberCount"]),
                    automation,
                    text(&chat["trend"]["summary"]),
                ));
            }
        }
        html.push_str("</table>");
    }
    html.push_str("</section>");
    if let Some(review) = snap.get("reviewQueue").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Human review queue</h2>\
             <p>Pending: {} (propose ban: {}, propose restrict: {}, review only: {}) · \
             Over 24h: {}</p><p>Nothing destructive runs without human approval.</p></section>",
            text(&review["pending"]),
            text(&review["pendingProposeBan"]),
            text(&review["pendingProposeRestrict"]),
            text(&review["pendingReviewOnly"]),
            text(&review["pendingOver24h"]),
        ));
    }
    if let Some(ingestion) = snap.get("ingestion").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Ingestion</h2><p>{}</p>",
            text(&ingestion["summary"]),
        ));
        if let Some(warnings) = ingestion["warnings"].as_array() {
            if !warnings.is_empty() {
                html.push_str("<ul>");
                for warning in warnings {
                    html.push_str(&format!("<li>{}</li>", text(warning)));
                }
                html.push_str("</ul>");
            }
        }
        html.push_str("</section>");
    }
    if let Some(webhook) = snap.get("webhook").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Webhook</h2><p>{}</p>\
             <p>Pending updates: {} (backlog: {})</p></section>",
            text(&webhook["summary"]),
            text(&webhook["pendingUpdateCount"]),
            text(&webhook["backlogLevel"]),
        ));
    }
    if let Some(schedule) = snap.get("schedule").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Scheduled automation</h2>\
             <p>Rules: {} · Waiting for approval: {} · Executed: {} · Failed: {}</p>\
             <p>Occurrences only ever propose; nothing sends without human approval.</p></section>",
            text(&schedule["rules"]),
            text(&schedule["pendingApproval"]),
            text(&schedule["executed"]),
            text(&schedule["failed"]),
        ));
    }
    if let Some(reporting) = snap.get("reporting").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Reporting Center</h2>\
             <p>Cases: {} · Draft: {} · Ready: {} · Submitted: {} · Under review: {} · \
             Action taken: {}</p><p>{}</p></section>",
            text(&reporting["cases"]),
            text(&reporting["draft"]),
            text(&reporting["ready"]),
            text(&reporting["submitted"]),
            text(&reporting["underReview"]),
            text(&reporting["actionTaken"]),
            text(&reporting["note"]),
        ));
    }
    if let Some(readiness) = snap.get("readiness").filter(|v| !v.is_null()) {
        html.push_str(&format!(
            "<section class=\"card\"><h2>Readiness</h2><p>Verdict: <span class=\"badge\">{}</span></p><ul>",
            text(&readiness["verdict"]),
        ));
        if let Some(checks) = readiness["checks"].as_array() {
            for check in checks {
                html.push_str(&format!(
                    "<li>[{}] {} — {}</li>",
                    text(&check["status"]),
                    text(&check["label"]),
                    text(&check["detail"]),
                ));
            }
        }
        html.push_str("</ul></section>");
    }
    if let Some(steps) = snap["nextSteps"].as_array() {
        if !steps.is_empty() {
            html.push_str("<section class=\"card\"><h2>Next steps</h2><ul>");
            for step in steps {
                html.push_str(&format!("<li>{}</li>", text(step)));
            }
            html.push_str("</ul></section>");
        }
    }
    html.push_str(
        "<section class=\"card\"><h2>Boundaries</h2><ul>\
         <li>Lawful Bot API only: your own chats where the bot is administrator.</li>\
         <li>No spam, forced member adding, mass/fake reporting, or artificial engagement.</li>\
         <li>A ban is Telegram's decision; this tool prepares human-approved proposals \
         and genuine evidence for the official report flow.</li></ul></section>\
         </body></html>",
    );
    html
}

/// Deterministic mock dashboard + media-send scenario (wave 18):
/// two managed chats, observed analytics, a review queue, readiness
/// mock, and one mock photo upload + one mock document-by-URL send.
/// Returns `(snapshot_json, dashboard_html, report_json)`. The fake
/// token sentinel and caption marker are scanned for leaks; mock
/// only, `real_telegram_proven` stays false.
pub fn mock_dashboard() -> Result<(Value, String, Value), String> {
    use crate::bot_api::{BotApi, MockTransport};
    use crate::media::{MediaKind, MediaSource, SendMediaOptions};
    use crate::model::{BotPermissions, BotToken, ChatType, Update};

    const SENTINEL: &str = "999000111:AAFakeSentinelWave18TokenValueXYZabc";
    const CAPTION_MARKER: &str = "WAVE18CAPTIONMARKER";
    let now: i64 = 20_370 * 86_400;

    let chats = vec![
        ManagedChat {
            chat_id: -1001,
            chat_type: ChatType::Supergroup,
            // Markup in a title is data; the HTML must escape it.
            title: "Own <script>alert(1)</script> group".into(),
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
        },
        ManagedChat {
            chat_id: -1002,
            chat_type: ChatType::Channel,
            title: "Own channel".into(),
            username: None,
            member_count: 55,
            permissions: BotPermissions::default(),
            automation_enabled: false,
            dry_run: true,
            registered_at: now - 86_400,
        },
    ];

    let mut analytics = Analytics::new();
    analytics.set_member_count_at(-1001, 128, now - 3600);
    analytics.set_member_count_at(-1002, 55, now - 3600);
    for i in 0..12i64 {
        let update: Update = serde_json::from_value(json!({
            "update_id": 100 + i,
            "message": {
                "message_id": 100 + i, "date": now - 3600 + i * 60,
                "chat": {"id": -1001, "type": "supergroup", "title": "Own group"},
                "from": {"id": 500 + (i % 4), "is_bot": false, "first_name": "Member"},
                "text": "hello"
            }
        }))
        .map_err(|e| e.to_string())?;
        analytics.ingest(&update);
    }

    let review = ReviewQueueStats {
        pending: 2,
        approved: 1,
        rejected: 0,
        pending_propose_ban: 0,
        pending_propose_restrict: 1,
        pending_review_only: 1,
        oldest_pending_age_secs: 3600,
        pending_over_24h: 0,
    };
    let readiness = crate::readiness::mock_readiness_report();
    let inputs = DashboardInputs {
        chats: &chats,
        analytics: Some(&analytics),
        review: Some(review),
        ingestion: None,
        readiness: Some(&readiness),
        webhook: None,
        schedule: None,
        report_cases: None,
        mock: true,
        now_unix: now,
    };
    let snapshot = dashboard_snapshot(&inputs);
    let html = render_dashboard_html(&inputs);

    // Media sends over the mock transport.
    let mock = MockTransport::new();
    let message = |id: i64| {
        json!({
            "message_id": id, "date": now,
            "chat": {"id": -1001, "type": "supergroup", "title": "Own group"}
        })
    };
    mock.expect_ok("sendPhoto", message(41));
    mock.expect_ok("sendDocument", message(42));
    let api = BotApi::new(BotToken::new(SENTINEL).map_err(|e| e)?, mock);
    api.send_media_upload(
        MediaKind::Photo,
        -1001,
        "announcement.jpg",
        "image/jpeg",
        b"\xff\xd8\xff\xe0mock-jpeg",
        &SendMediaOptions { caption: Some(CAPTION_MARKER.into()), ..Default::default() },
    )
    .map_err(|e| e.to_string())?;
    api.send_document(
        -1001,
        &MediaSource::Url("https://example.com/report.pdf".into()),
        None,
    )
    .map_err(|e| e.to_string())?;
    let multipart = api.transport().multipart_calls.lock().unwrap().clone();

    let surfaces = format!(
        "{}{}{:?}",
        serde_json::to_string(&snapshot).unwrap_or_default(),
        html,
        multipart
    );
    let leak_free = !surfaces.contains(SENTINEL) && !surfaces.contains(CAPTION_MARKER);
    let escaped = html.contains("&lt;script&gt;") && !html.contains("<script>alert");
    let report = json!({
        "mock": true,
        "realTelegramProven": false,
        "chats": chats.len(),
        "mediaUploads": multipart.len(),
        "mediaByUrl": 1,
        "dashboardMockLabelled": html.contains("Mock data"),
        "titleEscaped": escaped,
        "leakFree": leak_free,
        "allOk": leak_free && escaped && multipart.len() == 1,
    });
    if report["allOk"] != json!(true) {
        return Err(format!("mock dashboard invariant failed: {report}"));
    }
    Ok((snapshot, html, report))
}

/// Wave-19 completeness scenario: every media kind by `file_id`,
/// one upload, one URL send, chat title/description setters,
/// forward/copy/edit-caption/chat-action — all over the mock
/// transport, with local-guard refusals sending nothing and a
/// token/caption leak scan. Mock only; real Telegram unproven.
pub fn mock_media_completeness() -> Result<Value, String> {
    use crate::bot_api::{BotApi, MockTransport};
    use crate::media::{MediaKind, MediaSource, SendMediaOptions};
    use crate::model::BotToken;

    const SENTINEL: &str = "999000111:AAFakeSentinelWave19TokenValueXYZabc";
    const CAPTION_MARKER: &str = "WAVE19CAPTIONMARKER";
    let now: i64 = 20_370 * 86_400;
    let mock = MockTransport::new();
    let message = |id: i64| {
        json!({
            "message_id": id, "date": now,
            "chat": { "id": -1001, "type": "supergroup", "title": "Own group" }
        })
    };
    // One scripted success per call, in call order.
    for (index, kind) in MediaKind::ALL.iter().enumerate() {
        mock.expect_ok(kind.method(), message(100 + index as i64));
    }
    mock.expect_ok("sendPhoto", message(200)); // upload
    mock.expect_ok("sendDocument", message(201)); // by URL
    mock.expect_ok("setChatTitle", json!(true));
    mock.expect_ok("setChatDescription", json!(true));
    mock.expect_ok("forwardMessage", message(202));
    mock.expect_ok("copyMessage", json!({ "message_id": 203 }));
    mock.expect_ok("editMessageCaption", message(204));
    mock.expect_ok("sendChatAction", json!(true));

    let api = BotApi::new(BotToken::new(SENTINEL).map_err(|e| e)?, mock);
    let options = SendMediaOptions {
        caption: Some(CAPTION_MARKER.into()),
        ..Default::default()
    };
    let mut kinds_sent: Vec<&str> = Vec::new();
    for kind in MediaKind::ALL {
        api.send_media(
            kind,
            -1001,
            &MediaSource::FileId("AgACAgIAAxkBAAIxyz_123".into()),
            &options,
        )
        .map_err(|e| e.to_string())?;
        kinds_sent.push(kind.label());
    }
    api.send_media_upload(
        MediaKind::Photo,
        -1001,
        "announcement.jpg",
        "image/jpeg",
        b"\xff\xd8\xff\xe0mock-jpeg",
        &options,
    )
    .map_err(|e| e.to_string())?;
    api.send_document(
        -1001,
        &MediaSource::Url("https://example.com/report.pdf".into()),
        None,
    )
    .map_err(|e| e.to_string())?;
    api.set_chat_title(-1001, "Own group (renamed)").map_err(|e| e.to_string())?;
    api.set_chat_description(-1001, Some("Owner announcements only."))
        .map_err(|e| e.to_string())?;
    api.forward_message(-1002, -1001, 100).map_err(|e| e.to_string())?;
    let copied = api
        .copy_message(-1002, -1001, 100, Some(CAPTION_MARKER))
        .map_err(|e| e.to_string())?;
    api.edit_message_caption(-1001, 100, Some("Corrected caption"))
        .map_err(|e| e.to_string())?;
    api.send_chat_action(-1001, "typing").map_err(|e| e.to_string())?;

    // Guards refuse locally and send nothing.
    let calls_before = api.transport().call_count();
    let multipart_before = api.transport().multipart_calls.lock().unwrap().len();
    let refusals = [
        api.set_chat_title(-1001, "").is_err(),
        api.set_chat_title(-1001, &"x".repeat(129)).is_err(),
        api.set_chat_description(-1001, Some(&"x".repeat(256))).is_err(),
        api.set_chat_title(-1001, SENTINEL).is_err(),
        api.forward_message(0, -1001, 100).is_err(),
        api.copy_message(-1002, -1001, 0, None).is_err(),
        api.send_chat_action(-1001, "explode").is_err(),
        api.edit_message_caption(-1001, 100, Some(SENTINEL)).is_err(),
    ];
    let guards_ok = refusals.iter().all(|r| *r)
        && api.transport().call_count() == calls_before
        && api.transport().multipart_calls.lock().unwrap().len() == multipart_before;

    let methods: Vec<String> = api
        .transport()
        .calls
        .lock()
        .unwrap()
        .iter()
        .map(|(method, _)| method.clone())
        .collect();
    let surfaces = format!(
        "{:?}{:?}",
        api.transport().calls.lock().unwrap(),
        api.transport().multipart_calls.lock().unwrap()
    );
    // Captions are call parameters for JSON sends (the mock records
    // them by design); the leak rule is: token never, and upload
    // caption/bytes never in the multipart record.
    let multipart_record = format!("{:?}", api.transport().multipart_calls.lock().unwrap());
    let leak_free = !surfaces.contains(SENTINEL)
        && !multipart_record.contains(CAPTION_MARKER)
        && !multipart_record.contains("mock-jpeg");
    let report = json!({
        "mock": true,
        "realTelegramProven": false,
        "mediaKindsSent": kinds_sent,
        "mediaKindCount": kinds_sent.len(),
        "uploads": multipart_before,
        "methods": methods,
        "copiedMessageId": copied,
        "guardsRefusedLocally": guards_ok,
        "leakFree": leak_free,
        "allOk": leak_free && guards_ok && kinds_sent.len() == 6 && copied == 203,
    });
    if report["allOk"] != json!(true) {
        return Err(format!("mock media completeness invariant failed: {report}"));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_dashboard_snapshot_html_and_media() {
        let (snapshot, html, report) = mock_dashboard().unwrap();
        assert_eq!(report["allOk"], json!(true));
        assert_eq!(snapshot["mock"], json!(true));
        assert_eq!(snapshot["realTelegramProven"], json!(false));
        assert_eq!(snapshot["chats"].as_array().unwrap().len(), 2);
        assert_eq!(snapshot["reviewQueue"]["pending"], json!(2));
        assert!(snapshot["rollup"]["summary"].as_str().unwrap().contains("2 chats"));
        assert!(html.contains("Telegram dashboard"));
        assert!(html.contains("Human review queue"));
        assert!(html.contains("Mock data"));
        assert!(!html.contains("<script>alert"), "title must be escaped");
    }

    #[test]
    fn dashboard_redacts_token_shaped_title_and_bounds_totals() {
        use crate::model::{BotPermissions, ChatType};
        let chats = vec![ManagedChat {
            chat_id: -1,
            chat_type: ChatType::Supergroup,
            title: "leak 123456789:AAEexampleTokenValue_1234567890abc".into(),
            username: None,
            member_count: i64::MAX,
            permissions: BotPermissions::default(),
            automation_enabled: false,
            dry_run: true,
            registered_at: 1,
        }, ManagedChat {
            chat_id: -2,
            chat_type: ChatType::Supergroup,
            title: "second".into(),
            username: None,
            member_count: i64::MAX,
            permissions: BotPermissions::default(),
            automation_enabled: false,
            dry_run: true,
            registered_at: 1,
        }];
        let inputs = DashboardInputs { chats: &chats, now_unix: 1_700_000_000, ..Default::default() };
        let snapshot = dashboard_snapshot(&inputs);
        assert!(!snapshot.to_string().contains("AAEexample"));
        assert!(!render_dashboard_html(&inputs).contains("AAEexample"));
        assert_eq!(snapshot["totals"]["members"], json!(i64::MAX));
    }

    #[test]
    fn empty_dashboard_is_honest() {
        let inputs = DashboardInputs { now_unix: 1_700_000_000, ..Default::default() };
        let snapshot = dashboard_snapshot(&inputs);
        assert_eq!(snapshot["chats"].as_array().unwrap().len(), 0);
        assert_eq!(snapshot["realTelegramProven"], json!(false));
        let html = render_dashboard_html(&inputs);
        assert!(html.contains("No chats registered yet"));
        assert!(!html.contains("Mock data"));
        // Wave-19 completeness/next-steps are explicit, not guessed.
        assert_eq!(snapshot["completeness"]["chats"], json!(false));
        assert_eq!(snapshot["completeness"]["analytics"], json!(false));
        assert_eq!(snapshot["totals"]["chats"], json!(0));
        let steps = snapshot["nextSteps"].as_array().unwrap();
        assert!(steps.iter().any(|s| s.as_str().unwrap().contains("administrator")));
        assert!(html.contains("Next steps"));
    }

    #[test]
    fn dashboard_completeness_totals_and_next_steps() {
        let (snapshot, html, _report) = mock_dashboard().unwrap();
        assert_eq!(snapshot["completeness"]["chats"], json!(true));
        assert_eq!(snapshot["completeness"]["analytics"], json!(true));
        assert_eq!(snapshot["completeness"]["ingestion"], json!(false));
        assert_eq!(snapshot["totals"]["chats"], json!(2));
        assert_eq!(snapshot["totals"]["members"], json!(183));
        assert_eq!(snapshot["totals"]["channels"], json!(1));
        assert_eq!(snapshot["chats"][0]["permissions"]["canDeleteMessages"], json!(true));
        let steps = snapshot["nextSteps"].as_array().unwrap();
        assert!(steps.iter().any(|s| s.as_str().unwrap().contains("pending")));
        assert!(steps.iter().any(|s| s.as_str().unwrap().contains("not proven")));
        assert!(html.contains("Next steps"));
    }

    #[test]
    fn media_completeness_mock_all_kinds_and_guards() {
        let report = mock_media_completeness().unwrap();
        assert_eq!(report["allOk"], json!(true));
        assert_eq!(report["mediaKindCount"], json!(6));
        assert_eq!(report["realTelegramProven"], json!(false));
        let methods = report["methods"].as_array().unwrap();
        for expected in [
            "sendPhoto", "sendDocument", "sendVideo", "sendAudio", "sendAnimation",
            "sendVoice", "setChatTitle", "setChatDescription", "forwardMessage",
            "copyMessage", "editMessageCaption", "sendChatAction",
        ] {
            assert!(
                methods.iter().any(|m| m.as_str() == Some(expected)),
                "missing {expected}: {methods:?}"
            );
        }
    }
}
