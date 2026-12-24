//! Wave 17 harness: prints traceability coverage and the offline
//! doctor report. Opens no browser, makes no network request.
use unified_website::ops::doctor_report;
use unified_website::traceability::coverage;

fn main() {
    let c = coverage();
    println!(
        "rows={} implemented={} equivalent_better={} partial={} missing_code={} manual_ali={} host_lane={} rejected={}",
        c.rows, c.implemented, c.equivalent_better, c.partial, c.missing_code, c.manual_ali,
        c.host_lane, c.rejected
    );
    println!("code_parity_percent={:.1}", c.code_parity_percent);
    println!(
        "guest_live_pending={} login_manual_pending={}",
        c.guest_live_pending, c.login_manual_pending
    );
    let report = doctor_report(None, None, None);
    for site in report["sites"].as_array().expect("sites array") {
        println!(
            "{} dispatchable={} live_verified={} next={}",
            site["site"].as_str().unwrap_or("?"),
            site["dispatchable"],
            site["live_verified"],
            site["next_step"].as_str().unwrap_or("")
        );
    }
}
