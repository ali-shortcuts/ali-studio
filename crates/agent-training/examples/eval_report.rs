//! Before/after evaluation report (wave 19 labels; fixture
//! planners only, never live-model proof -- see `scope` in each
//! report). Wave 19 canonicalised routing tools to the real
//! 37-id registry, so tool_validity no longer certifies dead names.
//! - eval_wave11: frozen wave-11 held-out (40) with the expanded set.
//! - eval_v2_*: wave-12 held-out v2 (60), wave-11 subset vs wave-12+.
//! - eval_v3_*: wave-13 held-out v3 (70 en/fa, new topics, round-3
//!   modes), wave-12 subset vs the full wave-13 set, same tasks.
fn main() {
    let examples = agent_training::routing_examples();
    let report = serde_json::json!({
        "pack": agent_training::pack_summary(),
        "eval_wave11": agent_training::run_eval(
            &agent_training::eval_tasks(), &examples),
        "eval_v2_wave11_subset": agent_training::run_eval(
            &agent_training::eval_tasks_v2(),
            &agent_training::routing_examples_wave11()),
        "eval_v2_full_wave13": agent_training::run_eval(
            &agent_training::eval_tasks_v2(), &examples),
        "eval_v3_wave12_subset": agent_training::run_eval(
            &agent_training::eval_tasks_v3(),
            &agent_training::routing_examples_wave12()),
        "eval_v3_wave13": agent_training::run_eval(
            &agent_training::eval_tasks_v3(), &examples),
        "eval_v4_wave13_subset": agent_training::run_eval(
            &agent_training::eval_tasks_v4(),
            &agent_training::routing_examples_wave13()),
        "eval_v4_full": agent_training::run_eval(
            &agent_training::eval_tasks_v4(), &examples),
        "eval_v5_wave15_subset": agent_training::run_eval(
            &agent_training::eval_tasks_v5(),
            &agent_training::routing_examples_wave15()),
        "eval_v5_full_wave19": agent_training::run_eval(
            &agent_training::eval_tasks_v5(), &examples),
        "eval_v6_pre_wide": agent_training::run_eval(
            &agent_training::eval_tasks_v6(),
            &agent_training::routing_examples_pre_wide()),
        "eval_v6_wide": agent_training::run_eval(
            &agent_training::eval_tasks_v6(), &examples),
    });
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
}
