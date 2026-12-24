//! Wave 17 live proof: planner command adapter + control-plane
//! catalog, run as a real binary (no model call, no file writes
//! except the monitor sink is disabled).
//!
//! Run: `cargo run -p unified-orchestration --example wave17_live`

use unified_orchestration::control_plane::run_control_command;
use unified_orchestration::monitor::MonitorSink;
use unified_orchestration::planner::run_plan_command;

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|a| a.to_string()).collect()
}

fn main() {
    let plan = run_plan_command(
        &owned(&[
            "--json",
            "Research the depot figures; in parallel compute the checksum; \
             then verify the totals; finally write the summary",
        ]),
        MonitorSink::disabled(),
    );
    assert_eq!(plan.exit_code, 0, "{}", plan.stderr);
    println!("{}", plan.stdout);
    let value: serde_json::Value = serde_json::from_str(&plan.stdout).unwrap();
    assert_eq!(value["expanded_steps"], 4);

    let bad = run_plan_command(&owned(&["--bogus", "Research figures"]), MonitorSink::disabled());
    assert_eq!(bad.exit_code, 2);
    println!("usage error correctly rejected: {}", bad.stderr.lines().next().unwrap());

    let control = run_control_command(&owned(&[]));
    assert_eq!(control.exit_code, 0, "{}", control.stderr);
    println!("{}", control.stdout);

    let control_json = run_control_command(&owned(&["--json", "--area", "memory"]));
    assert_eq!(control_json.exit_code, 0, "{}", control_json.stderr);
    let value: serde_json::Value = serde_json::from_str(&control_json.stdout).unwrap();
    assert!(value["capabilities"].as_array().unwrap().len() >= 5);
    println!(
        "wave17_live: plan + control-plane proof passed ({} capabilities catalogued)",
        value["summary"]["capabilities"]
    );
}
