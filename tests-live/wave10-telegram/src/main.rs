//! Wave-10 lane-16 mock harness: Bot API update ingestion -> anti-scam
//! flag -> human review -> evidence bundle -> duplicate check -> status
//! flow -> JSON/Markdown export. No real Telegram, no token anywhere.
#[path = "../../../crates/telegram/src/evidence.rs"]
mod evidence;
#[path = "../../../crates/telegram/src/reporting.rs"]
mod reporting;

use evidence::*;
use reporting::*;

fn main() {
    // 1) Mock Bot API update (shape of a real `message` update).
    let update: serde_json::Value = serde_json::from_str(r#"{
      "update_id": 9001,
      "message": {"message_id": 77, "date": 1760000000,
        "chat": {"id": -100123, "type": "supergroup", "title": "Own group"},
        "from": {"id": 4242, "username": "suspect"},
        "text": "سود تضمینی! پولت دو برابر می‌شود، رمز یکبار مصرف را بفرست https://bit.ly/login-now"}
    }"#).unwrap();
    let m = &update["message"];
    let msg = MessageRef::new(
        m["chat"]["id"].as_i64().unwrap(), m["message_id"].as_i64().unwrap(),
        m["from"]["id"].as_i64(), m["from"]["username"].as_str().map(String::from),
        m["date"].as_i64().unwrap(), m["text"].as_str().unwrap(), None).unwrap();
    println!("PASS update ingestion chat={} message={}", msg.chat_id, msg.message_id);

    // 2) Flag -> human-review queue (never auto-report, no text stored).
    let mut queue = ReviewQueue::default();
    let ev = queue.ingest(&msg).expect("scam message must flag");
    println!("PASS flag raised: {}", serde_json::to_string(&ev).unwrap());
    assert_eq!(queue.pending().len(), 1);
    assert!(!serde_json::to_string(&queue.items[0]).unwrap().contains("سود"));

    // 3) Human confirms -> draft case with evidence bundle.
    assert!(queue.decide(msg.chat_id, msg.message_id, true, "ali"));
    let mut case = draft_from_review(&queue.items[0], "case-wave10-1", 1760000100,
        TargetType::Username, "https://t.me/Suspect", "Guaranteed-profit scam",
        m["text"].as_str().unwrap(), "Seen in my own group").unwrap();
    assert_eq!(case.status, CaseStatus::Draft);
    assert!(case.bundle.verify());
    println!("PASS draft case bundle_hash={}", case.bundle.bundle_hash);

    // 4) Duplicate detection warns on same normalized target.
    let dup = draft_from_review(&queue.items[0], "case-wave10-2", 1760000200,
        TargetType::Username, "@SUSPECT", "dup", "x", "").unwrap();
    let dups = find_duplicates(std::slice::from_ref(&case), &dup.bundle);
    assert_eq!(dups, vec!["case-wave10-1"]);
    println!("PASS duplicate warned: {dups:?} (human decides, nothing auto-submitted)");

    // 5) Status flow incl. illegal-transition rejection.
    assert!(case.transition(CaseStatus::Submitted, 1, "ali", "", Some("in-app")).is_err());
    for (to, route) in [(CaseStatus::Ready, None),
                        (CaseStatus::Submitted, Some("official in-app Report")),
                        (CaseStatus::UnderReview, None),
                        (CaseStatus::ActionTaken, None)] {
        let ev = case.transition(to, 1760000300, "ali", "", route).unwrap();
        println!("PASS transition {}", serde_json::to_string(&ev).unwrap());
    }

    // 6) Exports for the official route.
    std::fs::create_dir_all("out").unwrap();
    std::fs::write("out/evidence-bundle.json", case.bundle.export_json().unwrap()).unwrap();
    std::fs::write("out/evidence-bundle.md", case.bundle.export_markdown()).unwrap();
    let back = EvidenceBundle::import_json(&std::fs::read_to_string("out/evidence-bundle.json").unwrap()).unwrap();
    assert_eq!(back, case.bundle);
    println!("PASS export JSON+Markdown round-trip; guidance: {}", &OFFICIAL_ROUTE_GUIDANCE[..60]);
    println!("ALL PASS wave10-telegram harness");
}
