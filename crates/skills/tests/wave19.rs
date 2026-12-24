//! Wave 19 proof: behavior blocks (planner / actor / validator /
//! browser / computer / tool-router) are native tested registry
//! skills aligned to the real tool registry, with honest
//! not-performed flags. No step is dispatched, no browser is
//! launched, and no live input is claimed.

use serde_json::json;
use unified_skills::behavior::{
    behavior_skills, canonical_behavior_tool, role_for_tool, validate_behavior_blocks,
    BEHAVIOR_BLOCKS, BEHAVIOR_TOOL_ALIASES, BEHAVIOR_TOOL_IDS,
};
use unified_skills::seed::default_registry;
use unified_skills::SearchFilter;

#[test]
fn behavior_blocks_partition_real_registry() {
    assert_eq!(validate_behavior_blocks(), Vec::<String>::new());
    assert_eq!(BEHAVIOR_TOOL_IDS.len(), 37);
    assert_eq!(BEHAVIOR_BLOCKS.len(), 6);
    let roles: Vec<&str> = BEHAVIOR_BLOCKS.iter().map(|b| b.role).collect();
    assert_eq!(roles, ["planner", "actor", "validator", "browser", "computer", "tool"]);
    // Every real tool has exactly one primary role; stale names
    // resolve only through the alias table.
    for tool in BEHAVIOR_TOOL_IDS {
        assert!(role_for_tool(tool).is_some(), "{tool} has a role");
    }
    assert_eq!(role_for_tool("browser_use_probe"), Some("browser"));
    assert_eq!(role_for_tool("computer_use_probe"), Some("computer"));
    assert_eq!(role_for_tool("orchestration_verify"), Some("validator"));
    assert_eq!(role_for_tool("brain_predict"), Some("planner"));
    for (old, new) in BEHAVIOR_TOOL_ALIASES {
        assert!(!BEHAVIOR_TOOL_IDS.contains(old), "{old} must stay dead");
        assert_eq!(canonical_behavior_tool(old), Some(*new));
    }
    assert_eq!(canonical_behavior_tool("invented_tool"), None);

    // Supporting skill ids named by the blocks are real registry ids.
    let registry = default_registry();
    for block in BEHAVIOR_BLOCKS {
        assert!(registry.get(block.skill_id).is_some(), "{} registered", block.skill_id);
        for supporting in block.supporting_skill_ids {
            assert!(registry.get(supporting).is_some(),
                    "{} supporting {supporting} exists", block.role);
        }
    }
    // Search finds the behavior blocks by role.
    let hits = registry.search("agent behavior planner", &SearchFilter::default());
    assert!(hits.iter().any(|d| d.id == "agent.behavior.planner"), "{hits:?}");
}

#[test]
fn behavior_skills_native_tested_and_honest() {
    let registry = default_registry();
    let report = registry.count_report();
    assert_eq!(report.total, 12_227 + 6);
    assert_eq!(report.native, report.total);
    assert_eq!(report.descriptor_only, 0);
    assert_eq!(behavior_skills().len(), 6);
    for block in BEHAVIOR_BLOCKS {
        let skill = registry.get(block.skill_id).unwrap();
        let d = skill.descriptor();
        assert!(d.execution.is_native() && d.tested && skill.executable(), "{}", block.skill_id);
        assert_eq!(d.category, "agent/behavior");
        assert!(d.description.is_ascii(), "{} English/ASCII", block.skill_id);
        let output = skill.execute(&d.example_input.clone().unwrap()).unwrap();
        let result = &output["result"];
        assert_eq!(result["native_core"], json!(true), "{}", block.skill_id);
        for flag in ["dispatched", "launched", "tab_created", "page_text_stored",
                     "screenshot_captured", "live_input_performed", "called",
                     "verified_live"] {
            if let Some(value) = result.get(flag) {
                assert_eq!(*value, json!(false), "{} flag {flag}", block.skill_id);
            }
        }
    }
}

#[test]
fn behavior_known_answers_and_refusals() {
    let registry = default_registry();

    // Planner appends a validator and flags ask-first steps.
    let plan = registry.call("agent.behavior.planner", &json!({"args": {
        "goal": "Publish the summary",
        "steps": [
            {"id": "route", "tool_id": "brain_predict", "action_class": "read"},
            {"id": "send", "tool_id": "website_chat", "action_class": "send",
             "depends_on": ["route"]}
        ]}})).unwrap();
    let steps = plan["result"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 3);
    assert_eq!(steps[0]["role"], json!("planner"));
    assert_eq!(steps[1]["ask_first"], json!(true));
    assert_eq!(steps[1]["max_retries"], json!(0));
    assert_eq!(steps[2]["role"], json!("validator"));
    assert_eq!(plan["result"]["dispatched"], json!(false));
    // Stale and unknown tool ids are refused, with the canonical
    // name named for stale ones.
    let stale = registry.call("agent.behavior.planner", &json!({"args": {
        "goal": "x", "steps": [{"id": "a", "tool_id": "news_classify"}]}}));
    assert!(stale.unwrap_err().message.contains("news_parse"));
    assert!(registry.call("agent.behavior.planner", &json!({"args": {
        "goal": "x", "steps": [{"id": "a", "tool_id": "invented"}]}})).is_err());
    // Forward dependencies are refused.
    assert!(registry.call("agent.behavior.planner", &json!({"args": {
        "goal": "x", "steps": [
            {"id": "a", "tool_id": "brain_predict", "depends_on": ["b"]},
            {"id": "b", "tool_id": "brain_predict"}]}})).is_err());

    // Actor: ask-first classes block without approval; approved
    // intents carry a stable exactly-once call id.
    let blocked = registry.call("agent.behavior.actor", &json!({"args": {
        "tool_id": "website_chat", "step_id": "send-1", "action_class": "send"}})).unwrap();
    assert_eq!(blocked["result"]["status"], json!("ask_first"));
    assert_eq!(blocked["result"]["intent_created"], json!(false));
    let intent = registry.call("agent.behavior.actor", &json!({"args": {
        "tool_id": "unified_tool_call", "step_id": "act-1"}})).unwrap();
    let again = registry.call("agent.behavior.actor", &json!({"args": {
        "tool_id": "unified_tool_call", "step_id": "act-1"}})).unwrap();
    assert_eq!(intent["result"]["call_id"], again["result"]["call_id"]);
    assert_eq!(intent["result"]["dispatched"], json!(false));

    // Validator: missing evidence never passes; empty criteria refuse.
    let verdict = registry.call("agent.behavior.validator", &json!({"args": {
        "criteria": [{"id": "tests", "evidence_count": 0}]}})).unwrap();
    assert_eq!(verdict["result"]["passed"], json!(false));
    assert_eq!(verdict["result"]["missing"], json!(["tests"]));
    assert!(registry.call("agent.behavior.validator",
        &json!({"args": {"criteria": []}})).is_err());

    // Browser: second browser refused, unreachable fails closed.
    let second = registry.call("agent.behavior.browser", &json!({"args": {
        "reachable": true, "tab_count": 1, "second_browser_requested": true}})).unwrap();
    assert_eq!(second["result"]["status"], json!("refused"));
    assert_eq!(second["result"]["cause_code"], json!("ONE_BROWSER_RULE"));
    let down = registry.call("agent.behavior.browser",
        &json!({"args": {"reachable": false}})).unwrap();
    assert_eq!(down["result"]["status"], json!("fail_closed"));
    assert!(registry.call("agent.behavior.browser", &json!({"args": {
        "reachable": true, "site_id": "invented-site"}})).is_err());

    // Computer: unproven capability is dry-run only.
    let gate = registry.call("agent.behavior.computer", &json!({"args": {
        "screenshot": "proven", "input": "unproven"}})).unwrap();
    assert_eq!(gate["result"]["status"], json!("dry_run_only"));
    assert_eq!(gate["result"]["live_input_performed"], json!(false));

    // Tool router: stale aliases map with a warning, unknown fails closed.
    let routed = registry.call("agent.behavior.tool-router", &json!({"args": {
        "candidate_tool_ids": ["scanner_catalog", "computer_use_probe"]}})).unwrap();
    assert_eq!(routed["result"]["status"], json!("ok"));
    assert_eq!(routed["result"]["routed"][0]["tool_id"], json!("unified_tool_search"));
    assert_eq!(routed["result"]["routed"][1]["role"], json!("computer"));
    assert_eq!(routed["result"]["warnings"].as_array().unwrap().len(), 1);
    let unknown = registry.call("agent.behavior.tool-router", &json!({"args": {
        "candidate_tool_ids": ["invented_tool"]}})).unwrap();
    assert_eq!(unknown["result"]["status"], json!("fail_closed"));

    // Appended validate step depends on the last planned step, and
    // a plan filling its bound without a validator is refused
    // instead of silently exceeding the bound.
    assert_eq!(steps[2]["depends_on"], json!(["send"]));
    assert!(registry.call("agent.behavior.planner", &json!({"args": {
        "goal": "x", "max_steps": 1,
        "steps": [{"id": "a", "tool_id": "brain_predict"}]}})).is_err());
    // A free-text / secret-shaped call id is refused, not echoed.
    assert!(registry.call("agent.behavior.actor", &json!({"args": {
        "tool_id": "unified_tool_call", "step_id": "act-1",
        "call_id": "my secret value"}})).is_err());
}
