//! End-to-end: scan -> gate eval -> policy -> trajectory, all offline.
use agent_ext_ops::{eval_score::*, inventory::*, sandbox_policy::*, secret_scan::*, trajectory::*};

#[test]
fn full_ops_flow() {
    // 1) Secret in a trajectory payload is redacted and gates the eval.
    let fake = format!("ghp_{}", "A1b2C3d4E5f6G7h8I9j0K1l2M3n4O5p6Q7r8");
    let findings = scan_text(&format!("leaked {fake}"), &ScanConfig::default());
    assert_eq!(findings.len(), 1);
    let gates = Gates { secret_leaked: !findings.is_empty(), ..Default::default() };
    let r = score(default_axes(1.0, 1.0, 1.0, 1.0, 1.0), &gates, 0.6).unwrap();
    assert_eq!(r.terminal_reward, 0.0);

    // 2) Inventory + licence gate.
    let cs = parse_cargo_toml("[dependencies]\nserde = \"1\"\n");
    assert!(licence_violations(&cs, &[LicenceClass::Unknown]).is_empty());

    // 3) Policy denies traversal; trajectory chain verifies.
    let pol = Policy { read_roots: vec!["/work".into()], ..Default::default() };
    assert_eq!(check(&pol, &Action::ReadFile { path: "/etc/passwd".into() }).decision, Decision::Deny);
    let mut rec = Recorder::new();
    rec.record("tool_call", "ops.secret_scan", "text");
    assert!(verify_chain(rec.steps()).is_ok());
}
