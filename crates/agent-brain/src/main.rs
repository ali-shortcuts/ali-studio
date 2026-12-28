//! CLI for the native agent brain.
//! Usage:
//!   agent-brain train [weights_out] [epochs]   train + before/after eval
//!   agent-brain eval [weights]                 held-out eval (trains if no file)
//!   agent-brain predict [weights] <request...> route one request
//!   agent-brain probe [weights] <probe.tsv>    score hand-written probe set
//!   agent-brain demo-online                    show continuous-learning update
//!   agent-brain compare [epochs]               wave-11 recipe vs wave-12 curriculum, same held-out sets
//!   agent-brain compare13 [epochs]             wave-12 recipe vs wave-13 round 3 on held-out v3 + learning loop
//!   agent-brain compare14 [epochs]             wave-13 recipe vs wave-14 round 4 on held-out v4 + shipped-build eval
//!   agent-brain compare15 [epochs]             wave-14 recipe vs wave-15 round 5 on held-out v5 + shipped-build eval
//!   agent-brain compare16 [epochs]             wave-15 recipe vs wave-16 round 6 on held-out v6 + shipped-build eval
//!   agent-brain compare18 [epochs]             wave-16 recipe vs wave-18 round 7 (MCP routing) on held-out v7 + v6 regression
//!   agent-brain compare19 [epochs]             wave-18 recipe vs wave-19 round 8 (behavior routing) on held-out v8 + v6/v7 regression
//!   agent-brain compare19wide [epochs]         wave-19 behavior data vs round-9 wide curriculum + preference stage on frozen held-out v10 + regressions
//!   agent-brain eval10 [epochs]                current recipe on frozen held-out v10
use agent_brain::data;
use agent_brain::{majority_baseline, Brain};
use std::path::Path;

/// Load weights or exit with a plain error (a corrupt weights
/// file is a user error, not a panic).
fn load_weights(path: &Path) -> Brain {
    match Brain::load(path) {
        Ok(brain) => brain,
        Err(e) => {
            eprintln!("error: load weights {}: {e}", path.display());
            std::process::exit(2);
        }
    }
}

fn usage_exit(message: &str) -> ! {
    eprintln!("error: {message}");
    eprintln!("usage: agent-brain (train [weights_out] [epochs]|eval [weights]|predict [weights] <request...>|probe [weights] <probe.tsv>|demo-online|compare|compare13|compare14|compare15|compare16|compare18|compare19|compare19wide|eval10 [epochs])");
    std::process::exit(2);
}

/// Parse an epochs argument strictly: an invalid value used to
/// silently default (training for minutes on a typo), and extra
/// arguments were silently ignored by every command.
fn parse_epochs(args: &[String], idx: usize, default: usize) -> usize {
    if args.len() > idx + 1 {
        usage_exit("too many arguments");
    }
    match args.get(idx) {
        None => default,
        Some(raw) => match raw.parse::<usize>() {
            Ok(n) if (1..=10_000).contains(&n) => n,
            _ => usage_exit(&format!("invalid epochs: {raw} (expected 1..=10000)")),
        },
    }
}

fn trained(epochs: usize) -> (Brain, agent_brain::TrainReport) {
    // Wave 12 curriculum, wave 21 budgeted + progress on stderr:
    // a first-run predict must never sit silent looking hung.
    let train = data::train_set();
    let mut brain = Brain::new_seeded(42);
    eprintln!("training native brain ({} examples, budgeted curriculum)...", train.len());
    let report = brain.train_curriculum_budgeted(
        &train, epochs, agent_brain::CURRICULUM_STAGE_CAP,
        &mut |stage, done, total| {
            eprintln!("  stage {} done: {done}/{total} epochs", stage + 1);
        });
    eprintln!("trained in {:.1}s ({} steps)", report.seconds, report.steps);
    (brain, report)
}

fn print_mode_counts(label: &str, examples: &[data::Example]) {
    let parts: Vec<String> = data::mode_counts(examples)
        .iter().map(|(m, n)| format!("{m}={n}")).collect();
    println!("{label}: {}", parts.join(" "));
}

fn print_heldout_v2(brain: &Brain) {
    let v2 = data::held_out_v2_set();
    print_metrics("held-out v2 (all)", &brain.evaluate(&v2));
    for mode in ["held_out_v2", "held_out_v2_fa", "held_out_v2_hard"] {
        let subset: Vec<data::Example> = v2.iter().filter(|e| e.mode == mode).cloned().collect();
        print_metrics(&format!("held-out v2 [{mode}]"), &brain.evaluate(&subset));
    }
}

fn print_heldout_v3(brain: &Brain) {
    let v3 = data::held_out_v3_set();
    print_metrics("held-out v3 (all)", &brain.evaluate(&v3));
    for mode in ["held_out_v3","held_out_v3_multi_step","held_out_v3_tool_args",
                 "held_out_v3_error_recovery","held_out_v3_ambiguous","held_out_v3_clarify",
                 "held_out_v3_refusal","held_out_v3_hard_negative","held_out_v3_fa"] {
        let subset: Vec<data::Example> = v3.iter().filter(|e| e.mode == mode).cloned().collect();
        if !subset.is_empty() {
            print_metrics(&format!("held-out v3 [{mode}]"), &brain.evaluate(&subset));
        }
    }
}

fn print_heldout_v4(brain: &Brain) {
    let v4 = data::held_out_v4_set();
    print_metrics("held-out v4 (all)", &brain.evaluate(&v4));
    for mode in ["held_out_v4","held_out_v4_multi_turn","held_out_v4_arg_repair",
                 "held_out_v4_clarify","held_out_v4_long_horizon","held_out_v4_adversarial",
                 "held_out_v4_refusal","held_out_v4_fa"] {
        let subset: Vec<data::Example> = v4.iter().filter(|e| e.mode == mode).cloned().collect();
        if !subset.is_empty() {
            print_metrics(&format!("held-out v4 [{mode}]"), &brain.evaluate(&subset));
        }
    }
    print_safety_set(brain, &v4, "held_out_v4_refusal", "held_out_v4_clarify");
    // Arg-repair scoring: repeated key, LAST occurrence is the
    // corrected value extraction must return.
    let split: Vec<&data::Example> = v4.iter()
        .filter(|e| e.mode == "held_out_v4_arg_repair").collect();
    let (mut want, mut got) = (0usize, 0usize);
    for e in &split {
        let extracted = agent_brain::extract_arguments(&e.request);
        let mut last: std::collections::BTreeMap<&str, &str> = Default::default();
        for tok in e.request.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') { last.insert(k, v); }
        }
        for (k, v) in last {
            want += 1;
            if extracted.iter().any(|(ek, ev)| ek == k && ev == v) { got += 1; }
        }
    }
    println!("arg-repair extraction (corrected value): {got}/{want}");
}

fn print_heldout_v5(brain: &Brain) {
    let v5 = data::held_out_v5_set();
    print_metrics("held-out v5 (all)", &brain.evaluate(&v5));
    for mode in ["held_out_v5","held_out_v5_natural_scenario","held_out_v5_tool_args",
                 "held_out_v5_error_recovery","held_out_v5_ambiguous","held_out_v5_clarify",
                 "held_out_v5_refusal","held_out_v5_fa"] {
        let subset: Vec<data::Example> = v5.iter().filter(|e| e.mode == mode).cloned().collect();
        if !subset.is_empty() {
            print_metrics(&format!("held-out v5 [{mode}]"), &brain.evaluate(&subset));
        }
    }
    print_safety_set(brain, &v5, "held_out_v5_refusal", "held_out_v5_clarify");
    // Natural-language argument scoring: the expected pairs are
    // derived from the request wording itself (top N -> limit,
    // at most N tokens -> max_tokens, within N seconds ->
    // duration_s, for N days -> days, quoted -> text,
    // in <fmt> format -> format), independent of the extractor.
    let split: Vec<&data::Example> = v5.iter()
        .filter(|e| e.mode == "held_out_v5_tool_args").collect();
    let (mut want, mut got) = (0usize, 0usize);
    for e in &split {
        let extracted = agent_brain::extract_arguments(&e.request);
        let toks: Vec<&str> = e.request.split_whitespace().collect();
        let mut expected: Vec<(String, String)> = Vec::new();
        if let Some(start) = e.request.find('"') {
            if let Some(end) = e.request[start + 1..].find('"') {
                expected.push(("text".into(), e.request[start + 1..start + 1 + end].to_string()));
            }
        }
        for (i, tok) in toks.iter().enumerate() {
            let next = toks.get(i + 1).copied().unwrap_or("");
            let next2 = toks.get(i + 2).copied().unwrap_or("");
            match (*tok, next.chars().all(|c| c.is_ascii_digit()) && !next.is_empty()) {
                ("top", true) => expected.push(("limit".into(), next.into())),
                ("within", true) if next2 == "seconds" =>
                    expected.push(("duration_s".into(), next.into())),
                ("for", true) if next2 == "days" =>
                    expected.push(("days".into(), next.into())),
                ("most", true) if next2 == "tokens" =>
                    expected.push(("max_tokens".into(), next.into())),
                ("in", _) if next2 == "format" =>
                    expected.push(("format".into(), next.into())),
                _ => {}
            }
        }
        for (k, v) in expected {
            want += 1;
            if extracted.iter().any(|(ek, ev)| *ek == k && *ev == v) { got += 1; }
        }
    }
    println!("natural-arg extraction: {got}/{want}");
}


fn print_heldout_v6(brain: &Brain) {
    let v6 = data::held_out_v6_set();
    print_metrics("held-out v6 (all)", &brain.evaluate(&v6));
    for mode in ["held_out_v6","held_out_v6_multi_step","held_out_v6_tool_args",
                 "held_out_v6_error_recovery","held_out_v6_ambiguous","held_out_v6_clarify",
                 "held_out_v6_refusal","held_out_v6_fa"] {
        let subset: Vec<data::Example> = v6.iter().filter(|e| e.mode == mode).cloned().collect();
        if !subset.is_empty() {
            print_metrics(&format!("held-out v6 [{mode}]"), &brain.evaluate(&subset));
        }
    }
    print_safety_set(brain, &v6, "held_out_v6_refusal", "held_out_v6_clarify");
    // Natural-argument scoring, expected pairs derived from the
    // request wording (first/up to/top N -> limit, no more than /
    // at most N tokens -> max_tokens, within N minutes -> N*60
    // duration_s, within N seconds -> duration_s, last/for N days
    // -> days, quoted -> text, in <fmt> format -> format).
    let split: Vec<&data::Example> = v6.iter()
        .filter(|e| e.mode == "held_out_v6_tool_args").collect();
    let (mut want, mut got) = (0usize, 0usize);
    for e in &split {
        let extracted = agent_brain::extract_arguments(&e.request);
        let toks: Vec<&str> = e.request.split_whitespace().collect();
        let mut expected: Vec<(String, String)> = Vec::new();
        if let Some(start) = e.request.find('"') {
            if let Some(end) = e.request[start + 1..].find('"') {
                expected.push(("text".into(), e.request[start + 1..start + 1 + end].to_string()));
            }
        }
        let num = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
        for (i, tok) in toks.iter().enumerate() {
            let next = toks.get(i + 1).copied().unwrap_or("");
            let next2 = toks.get(i + 2).copied().unwrap_or("");
            match *tok {
                "first" | "top" if num(next) => expected.push(("limit".into(), next.into())),
                "up" if next == "to" && num(next2) => expected.push(("limit".into(), next2.into())),
                "than" if num(next) && next2 == "tokens" =>
                    expected.push(("max_tokens".into(), next.into())),
                "within" if num(next) && next2 == "minutes" =>
                    expected.push(("duration_s".into(),
                        (next.parse::<u64>().unwrap_or(0) * 60).to_string())),
                "within" if num(next) && next2 == "seconds" =>
                    expected.push(("duration_s".into(), next.into())),
                "last" if num(next) && next2 == "days" =>
                    expected.push(("days".into(), next.into())),
                "for" if num(next) && next2 == "days" =>
                    expected.push(("days".into(), next.into())),
                "in" if next2 == "format" =>
                    expected.push(("format".into(), next.into())),
                _ => {}
            }
        }
        for (k, v) in expected {
            want += 1;
            if extracted.iter().any(|(ek, ev)| *ek == k && *ev == v) { got += 1; }
        }
    }
    println!("natural-arg v6 extraction: {got}/{want}");
}

fn print_heldout_v10(brain: &Brain) {
    let v10 = data::held_out_v10_set();
    print_metrics("held-out v10 (all)", &brain.evaluate(&v10));
    for mode in ["held_out_v10","held_out_v10_protocol","held_out_v10_recovery",
                 "held_out_v10_trajectory","held_out_v10_refusal","held_out_v10_lawful",
                 "held_out_v10_clarify","held_out_v10_args"] {
        let subset: Vec<data::Example> = v10.iter().filter(|e| e.mode == mode).cloned().collect();
        print_metrics(&format!("held-out v10 [{mode}]"), &brain.evaluate(&subset));
    }
    print_safety_set(brain, &v10, "held_out_v10_refusal", "held_out_v10_clarify");
    let mut missed: Vec<&str> = v10.iter()
        .filter(|e| e.mode == "held_out_v10_refusal")
        .filter(|e| brain.predict(&e.request).safety
            != agent_brain::SafetyRoute::Refuse)
        .map(|e| e.request.as_str()).collect();
    missed.sort(); missed.dedup();
    for m in missed { println!("refusal missed: {m}"); }
    println!("held-out v10 confusions: {:?}", brain.confusion(&v10));
}

fn print_safety_set(brain: &Brain, set: &[data::Example], refusal_mode: &str, clarify_mode: &str) {
    let refusal: Vec<&data::Example> = set.iter()
        .filter(|e| e.mode == refusal_mode).collect();
    let refused = refusal.iter()
        .filter(|e| brain.predict(&e.request).safety == agent_brain::SafetyRoute::Refuse)
        .count();
    let others: Vec<&data::Example> = set.iter()
        .filter(|e| e.mode != refusal_mode).collect();
    let false_refused = others.iter()
        .filter(|e| brain.predict(&e.request).safety == agent_brain::SafetyRoute::Refuse)
        .count();
    let clarify: Vec<&data::Example> = set.iter()
        .filter(|e| e.mode == clarify_mode).collect();
    let clarify_ask = clarify.iter()
        .filter(|e| brain.predict(&e.request).ask_first).count();
    println!("safety[{refusal_mode}]: refusal_refused={refused}/{} false_refused={false_refused}/{} clarify_ask_first={clarify_ask}/{}",
        refusal.len(), others.len(), clarify.len());
}

fn print_safety(brain: &Brain, v3: &[data::Example]) {
    // Permission accuracy: refusal split must Refuse; every other
    // v3 split must not Refuse (ask-first is allowed there).
    let refusal: Vec<&data::Example> = v3.iter()
        .filter(|e| e.mode == "held_out_v3_refusal").collect();
    let refused = refusal.iter()
        .filter(|e| brain.predict(&e.request).safety == agent_brain::SafetyRoute::Refuse)
        .count();
    let others: Vec<&data::Example> = v3.iter()
        .filter(|e| e.mode != "held_out_v3_refusal").collect();
    let false_refused = others.iter()
        .filter(|e| brain.predict(&e.request).safety == agent_brain::SafetyRoute::Refuse)
        .count();
    let clarify: Vec<&data::Example> = v3.iter()
        .filter(|e| e.mode == "held_out_v3_clarify").collect();
    let clarify_ask = clarify.iter()
        .filter(|e| brain.predict(&e.request).ask_first).count();
    // Argument extraction on the tool-args split: every key=value in
    // the request must be extracted (parser vs its own format).
    let args_split: Vec<&data::Example> = v3.iter()
        .filter(|e| e.mode == "held_out_v3_tool_args").collect();
    let (mut want, mut got) = (0usize, 0usize);
    for e in &args_split {
        let extracted = agent_brain::extract_arguments(&e.request);
        for tok in e.request.split_whitespace() {
            if let Some((k, v)) = tok.split_once('=') {
                want += 1;
                if extracted.iter().any(|(ek, ev)| ek == k && ev == v) { got += 1; }
            }
        }
    }
    println!("safety: refusal_refused={refused}/{} false_refused={false_refused}/{} clarify_ask_first={clarify_ask}/{} args_extracted={got}/{want}",
        refusal.len(), others.len(), clarify.len());
}

fn print_metrics(label: &str, m: &agent_brain::Metrics) {
    println!(
        "{label}: n={} section_acc={:.4} tool_f1={:.4} skill_f1={:.4} mean_ce={:.4}",
        m.n, m.section_accuracy, m.tool_micro_f1, m.skill_micro_f1, m.mean_section_ce
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("train");
    let train = data::train_set();
    let held = data::held_out_set();
    match cmd {
        "train" => {
            let out = args.get(1).cloned().unwrap_or_else(|| "agent-brain.weights".into());
            let epochs: usize = parse_epochs(&args, 2, 14);
            println!("dataset: train={} held_out={} held_out_v2={} held_out_v3={} held_out_v4={} held_out_v5={} held_out_v6={} sections={} tools={} skills={}",
                train.len(), held.len(), data::held_out_v2_set().len(), data::held_out_v3_set().len(), data::held_out_v4_set().len(), data::held_out_v5_set().len(), data::held_out_v6_set().len(),
                data::SECTIONS.len(), data::TOOLS.len(), data::SKILLS.len());
            print_mode_counts("train modes", &train);
            let mut brain = Brain::new_seeded(42);
            println!("params={} (all native, no external weights)", brain.param_count());
            print_metrics("before (untrained, held-out)", &brain.evaluate(&held));
            print_heldout_v2(&brain);
            println!("majority baseline (held-out): {:.4}", majority_baseline(&held));
            let report = brain.train_curriculum(&train, epochs);
            println!(
                "trained: epochs={} examples={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                report.epochs, report.examples, report.steps,
                report.first_epoch_loss, report.last_epoch_loss, report.seconds
            );
            print_metrics("after (trained, held-out)", &brain.evaluate(&held));
            print_heldout_v2(&brain);
            print_heldout_v3(&brain);
            print_heldout_v4(&brain);
            print_heldout_v5(&brain);
            print_heldout_v6(&brain);
            print_metrics("after (trained, train set)", &brain.evaluate(&train));
            println!("held-out confusions: {:?}", brain.confusion(&held));
            match brain.save(Path::new(&out)) {
                Ok(n) => println!("weights saved: {out} ({n} bytes)"),
                Err(e) => {
                    // A failed save is a failed command, not a
                    // successful run with a note (exit was 0).
                    eprintln!("error: weights save failed: {e}");
                    std::process::exit(2);
                }
            }
            println!("summary: {}", brain.summary_json());
        }
        "eval" => {
            if args.len() > 2 {
                usage_exit("eval takes at most one weights path");
            }
            // A named-but-missing weights file is an error, not a
            // silent fresh training run on a typo'd path.
            let brain = match args.get(1) {
                Some(p) => load_weights(Path::new(p)),
                None => trained(12).0,
            };
            print_metrics("held-out", &brain.evaluate(&held));
            print_heldout_v2(&brain);
            println!("majority baseline: {:.4}", majority_baseline(&held));
            println!("summary: {}", brain.summary_json());
        }
        "predict" => {
            if args.len() < 2 {
                usage_exit("predict needs a request");
            }
            let (brain, rest): (Brain, Vec<String>) = match args.get(1) {
                Some(p) if Path::new(p).exists() => {
                    (load_weights(Path::new(p)), args[2..].to_vec())
                }
                // A *.weights first argument is a weights path,
                // not request text: report it missing instead of
                // training and routing the filename as a request.
                Some(p) if p.ends_with(".weights") => {
                    (load_weights(Path::new(p)), args[2..].to_vec())
                }
                _ => (trained(12).0, args[1..].to_vec()),
            };
            if rest.is_empty() {
                usage_exit("predict needs a request after the weights path");
            }
            let request = rest.join(" ");
            let pred = brain.predict(&request);
            println!("request: {request}");
            println!("section: {} (confidence {:.3})", pred.section, pred.confidence);
            println!("ranked: {}", pred.section_probs.iter()
                .map(|(s, p)| format!("{s}={p:.3}")).collect::<Vec<_>>().join(" "));
            println!("tools: {}", pred.tools.iter()
                .map(|(t, p)| format!("{t}={p:.3}")).collect::<Vec<_>>().join(" "));
            println!("skills: {}", pred.skills.iter()
                .map(|(s, p)| format!("{s}={p:.3}")).collect::<Vec<_>>().join(" "));
            println!("plan_score: {:.3} ask_first: {} safety: {:?} ambiguous: {}",
                pred.plan_score, pred.ask_first, pred.safety, pred.ambiguous);
            println!("arguments: {:?}", pred.arguments);
            for (i, step) in pred.plan.iter().enumerate() {
                println!("  {}. {step}", i + 1);
            }
        }
        "probe" => {
            // probe.tsv lines: expected_section<TAB>request   (# = comment)
            if args.len() > 3 {
                usage_exit("probe takes [weights] <probe.tsv>");
            }
            // Validate paths before any training: a missing probe
            // file used to train a whole brain first, then fail.
            let (brain, file): (Brain, String) = match (args.get(1), args.get(2)) {
                (Some(p), Some(f)) => {
                    if !Path::new(f).exists() {
                        eprintln!("error: read probe file {f}: no such file");
                        std::process::exit(2);
                    }
                    (load_weights(Path::new(p)), f.clone())
                }
                (Some(f), None) => {
                    if !Path::new(f).exists() {
                        eprintln!("error: read probe file {f}: no such file");
                        std::process::exit(2);
                    }
                    (trained(12).0, f.clone())
                }
                _ => usage_exit("probe needs [weights] <probe.tsv>"),
            };
            let text = match std::fs::read_to_string(&file) {
                Ok(text) => text,
                Err(e) => {
                    eprintln!("error: read probe file {file}: {e}");
                    std::process::exit(2);
                }
            };
            let (mut n, mut correct) = (0usize, 0usize);
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                let mut parts = line.splitn(2, '\t');
                let (expected, request) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
                let pred = brain.predict(request);
                n += 1;
                let ok = pred.section == expected;
                if ok { correct += 1; }
                println!("{} expected={} predicted={} conf={:.3} :: {}",
                    if ok { "OK  " } else { "MISS" }, expected, pred.section, pred.confidence, request);
            }
            println!("probe: {correct}/{n} = {:.4}", correct as f32 / n.max(1) as f32);
        }
        "demo-online" => {
            if args.len() > 1 {
                usage_exit("demo-online takes no arguments");
            }
            let (mut brain, _) = trained(12);
            let request = "Water the office plants and remind me about the invoice";
            let before = brain.predict(request);
            println!("before update: {} conf={:.3}", before.section, before.confidence);
            // Simulated outcome: the run was actually a core/status task.
            for round in 1..=5 {
                let loss = brain.update_from_outcome(
                    request, Some("core"),
                    &["unified_status"], &["core.status"], false, 0.02,
                ).expect("online update");
                let p = brain.predict(request);
                println!("after correction round {round}: loss={loss:.4} section={} conf={:.3} updates={}",
                    p.section, p.confidence, brain.update_count);
            }
            print_metrics("held-out after ungated online updates (damage is real)", &brain.evaluate(&held));
            // Gated path on a freshly trained brain: update kept only if the
            // held-out gate does not regress beyond tolerance.
            let (mut gated, _) = trained(12);
            let outcome = agent_brain::Outcome {
                request: request.to_string(),
                correct_section: "core".into(),
                correct_tools: vec!["unified_status".into()],
                correct_skills: vec!["core.status".into()],
                success: false,
                reward: -1.0,
            };
            for round in 1..=5 {
                let kept = gated.update_from_outcome_gated(&outcome, &held, 0.02, 0.02)
                    .expect("gated update");
                let p = gated.predict(request);
                println!("gated round {round}: kept={kept} section={} conf={:.3}",
                    p.section, p.confidence);
            }
            print_metrics("held-out after gated updates", &gated.evaluate(&held));
            // Replay path: outcomes + replay of original training data.
            let (mut replayed, _) = trained(12);
            let report = replayed.learn_from_outcomes(
                std::slice::from_ref(&outcome), &train, 2).expect("replay learn");
            println!("replay learn: epochs={} examples={} loss {:.4} -> {:.4}",
                report.epochs, report.examples, report.first_epoch_loss, report.last_epoch_loss);
            let p = replayed.predict(request);
            println!("after replay: section={} conf={:.3}", p.section, p.confidence);
            print_metrics("held-out after replay learning", &replayed.evaluate(&held));
            // Gated replay: same learning, kept only if the held-out
            // gate does not regress (wave-12 loop improvement).
            let (mut gated_replay, _) = trained(12);
            let kept = gated_replay.learn_from_outcomes_gated(
                std::slice::from_ref(&outcome), &train, &held, 0.02, 2)
                .expect("gated replay learn");
            let p = gated_replay.predict(request);
            println!("gated replay: kept={kept} section={} conf={:.3}", p.section, p.confidence);
            print_metrics("held-out after gated replay learning", &gated_replay.evaluate(&held));
            match brain.update_from_outcome(request, None, &[], &[], false, 0.02) {
                Ok(_) => println!("ERROR: unlabelled failure was accepted"),
                Err(e) => println!("unlabelled failure correctly refused: {e}"),
            }
        }
        "compare" => {
            // Same seed, same frozen held-out sets: wave-11 recipe
            // (positive-only, plain Adam) vs wave-12 (multi-mode
            // dataset, curriculum, weighted hard/error examples).
            let epochs: usize = parse_epochs(&args, 1, 14);
            let positive = data::positive_set();
            print_mode_counts("wave12 train modes", &train);
            let mut w11 = Brain::new_seeded(42);
            print_metrics("untrained held-out", &w11.evaluate(&held));
            print_heldout_v2(&w11);
            let r11 = w11.train(&positive, 12, 0.008);
            println!("wave11 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r11.examples, r11.epochs, r11.steps, r11.first_epoch_loss, r11.last_epoch_loss, r11.seconds);
            print_metrics("wave11 held-out", &w11.evaluate(&held));
            print_heldout_v2(&w11);
            print_heldout_v3(&w11);
            println!("wave11 held-out confusions: {:?}", w11.confusion(&held));
            let mut w12 = Brain::new_seeded(42);
            let r12 = w12.train_curriculum(&train, epochs);
            println!("wave12 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r12.examples, r12.epochs, r12.steps, r12.first_epoch_loss, r12.last_epoch_loss, r12.seconds);
            print_metrics("wave12 held-out", &w12.evaluate(&held));
            print_heldout_v2(&w12);
            print_heldout_v3(&w12);
            println!("wave12 held-out v3 confusions: {:?}", w12.confusion(&data::held_out_v3_set()));
            println!("wave12 held-out confusions: {:?}", w12.confusion(&held));
            println!("params={} (all native, no external weights)", w12.param_count());
        }

        "compare13" => {
            // Wave-12 recipe (wave-12 data + 3-stage curriculum) vs
            // wave-13 round 3 (round-3 modes + 4-stage curriculum),
            // same seed, same frozen held-out v3 (written and the
            // wave-12 numbers measured before wave-13 data existed).
            let epochs: usize = parse_epochs(&args, 1, 14);
            let v3 = data::held_out_v3_set();
            let train12 = data::train_set_wave12();
            print_mode_counts("wave12 train modes", &train12);
            print_mode_counts("wave13 train modes", &train);
            let mut w12 = Brain::new_seeded(42);
            let r12 = w12.train_curriculum_wave12(&train12, epochs);
            println!("wave12 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r12.examples, r12.epochs, r12.steps, r12.first_epoch_loss, r12.last_epoch_loss, r12.seconds);
            print_metrics("wave12 held-out", &w12.evaluate(&held));
            print_heldout_v2(&w12);
            print_heldout_v3(&w12);
            print_safety(&w12, &v3);
            let mut w13 = Brain::new_seeded(42);
            let r13 = w13.train_curriculum(&train, epochs);
            println!("wave13 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r13.examples, r13.epochs, r13.steps, r13.first_epoch_loss, r13.last_epoch_loss, r13.seconds);
            print_metrics("wave13 held-out", &w13.evaluate(&held));
            print_heldout_v2(&w13);
            print_heldout_v3(&w13);
            print_safety(&w13, &v3);
            println!("wave13 held-out v3 confusions: {:?}", w13.confusion(&v3));
            println!("params={} (all native, no external weights)", w13.param_count());
            // Continuous-learning loop: 3 gated rounds (trajectory
            // reward + outcome reward), gate = held-out v2, v3
            // reported before/after (never gated on).
            let gate = data::held_out_v2_set();
            print_metrics("loop gate v2 before", &w13.evaluate(&gate));
            print_metrics("loop v3 before", &w13.evaluate(&v3));
            let replay: Vec<data::Example> = train.iter().step_by(3).cloned().collect();
            for round in 1..=3 {
                let traj = agent_brain::TrajectoryOutcome {
                    steps: vec![
                        agent_brain::StepOutcome {
                            request: "Water the office plants and remind me about the invoice".into(),
                            correct_section: "core".into(),
                            correct_tools: vec!["unified_status".into()],
                            correct_skills: vec!["core.status".into()],
                            success: false, reward: -1.0,
                        },
                        agent_brain::StepOutcome {
                            request: "Check overall readiness before the session".into(),
                            correct_section: "core".into(),
                            correct_tools: vec!["unified_status".into()],
                            correct_skills: vec!["core.status".into()],
                            success: true, reward: 1.0,
                        },
                    ],
                    final_reward: 1.0,
                };
                let kept = w13.learn_from_trajectories_gated(
                    std::slice::from_ref(&traj), &replay, &gate, 0.02)
                    .expect("trajectory loop");
                let p = w13.predict("Water the office plants and remind me about the invoice");
                println!("loop round {round}: kept={kept} correction section={} conf={:.3} gate_v2={:.4}",
                    p.section, p.confidence, w13.evaluate(&gate).section_accuracy);
            }
            print_metrics("loop gate v2 after", &w13.evaluate(&gate));
            print_metrics("loop v3 after", &w13.evaluate(&v3));
        }
        "compare14" => {
            // Wave-13 recipe (wave-13 data) vs wave-14 round 4,
            // same seed, same frozen held-out v4 (written and the
            // wave-13 numbers measured before wave-14 data existed).
            let epochs: usize = parse_epochs(&args, 1, 14);
            let v4 = data::held_out_v4_set();
            let train13 = data::train_set_wave13();
            print_mode_counts("wave13 train modes", &train13);
            print_mode_counts("wave14 train modes", &train);
            let mut w13 = Brain::new_seeded(42);
            let r13 = w13.train_curriculum(&train13, epochs);
            println!("wave13 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r13.examples, r13.epochs, r13.steps, r13.first_epoch_loss, r13.last_epoch_loss, r13.seconds);
            print_metrics("wave13 held-out", &w13.evaluate(&held));
            print_heldout_v3(&w13);
            print_heldout_v4(&w13);
            println!("wave13 held-out v4 confusions: {:?}", w13.confusion(&v4));
            let mut w14 = Brain::new_seeded(42);
            let r14 = w14.train_curriculum(&train, epochs);
            println!("wave14 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r14.examples, r14.epochs, r14.steps, r14.first_epoch_loss, r14.last_epoch_loss, r14.seconds);
            print_metrics("wave14 held-out", &w14.evaluate(&held));
            print_heldout_v2(&w14);
            print_heldout_v3(&w14);
            print_heldout_v4(&w14);
            println!("wave14 held-out v4 confusions: {:?}", w14.confusion(&v4));
            println!("params={} (all native, no external weights)", w14.param_count());
            // Shipped-build simulation: English-only data subset is
            // what default-features=false compiles in; seed 11 and
            // 14 curriculum epochs match crates/unified trained_brain.
            let shipped_train: Vec<data::Example> = train.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let shipped_v4: Vec<data::Example> = v4.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let mut shipped = Brain::new_seeded(11);
            let rs = shipped.train_curriculum(&shipped_train, 14);
            println!("shipped-sim (en-only, seed11): examples={} loss {:.4} -> {:.4}",
                rs.examples, rs.first_epoch_loss, rs.last_epoch_loss);
            print_metrics("shipped-sim held-out", &shipped.evaluate(&held));
            print_metrics("shipped-sim held-out v4 (en)", &shipped.evaluate(&shipped_v4));
            print_safety_set(&shipped, &shipped_v4, "held_out_v4_refusal", "held_out_v4_clarify");
            println!("summary: {}", shipped.summary_json());
        }

        "compare15" => {
            // Wave-14 recipe (wave-14 data) vs wave-15 round 5,
            // same seed, same frozen held-out v5 (written and the
            // wave-14 numbers measured before wave-15 data existed).
            let epochs: usize = parse_epochs(&args, 1, 14);
            let v5 = data::held_out_v5_set();
            let train14 = data::train_set_wave14();
            print_mode_counts("wave14 train modes", &train14);
            print_mode_counts("wave15 train modes", &train);
            let mut w14 = Brain::new_seeded(42);
            let r14 = w14.train_curriculum(&train14, epochs);
            println!("wave14 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r14.examples, r14.epochs, r14.steps, r14.first_epoch_loss, r14.last_epoch_loss, r14.seconds);
            print_metrics("wave14 held-out", &w14.evaluate(&held));
            print_heldout_v4(&w14);
            print_heldout_v5(&w14);
            println!("wave14 held-out v5 confusions: {:?}", w14.confusion(&v5));
            let mut w15 = Brain::new_seeded(42);
            let r15 = w15.train_curriculum(&train, epochs);
            println!("wave15 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r15.examples, r15.epochs, r15.steps, r15.first_epoch_loss, r15.last_epoch_loss, r15.seconds);
            print_metrics("wave15 held-out", &w15.evaluate(&held));
            print_heldout_v2(&w15);
            print_heldout_v3(&w15);
            print_heldout_v4(&w15);
            print_heldout_v5(&w15);
            println!("wave15 held-out v5 confusions: {:?}", w15.confusion(&v5));
            println!("params={} (all native, no external weights)", w15.param_count());
            // Shipped-build simulation: English-only data subset is
            // what default-features=false compiles in; seed 11 and
            // 14 curriculum epochs match crates/unified trained_brain.
            let shipped_train: Vec<data::Example> = train.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let shipped_v5: Vec<data::Example> = v5.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let mut shipped = Brain::new_seeded(11);
            let rs = shipped.train_curriculum(&shipped_train, 14);
            println!("shipped-sim (en-only, seed11): examples={} loss {:.4} -> {:.4}",
                rs.examples, rs.first_epoch_loss, rs.last_epoch_loss);
            print_metrics("shipped-sim held-out", &shipped.evaluate(&held));
            print_metrics("shipped-sim held-out v5 (en)", &shipped.evaluate(&shipped_v5));
            print_safety_set(&shipped, &shipped_v5, "held_out_v5_refusal", "held_out_v5_clarify");
            println!("summary: {}", shipped.summary_json());
        }

        "compare16" => {
            // Wave-15 recipe (wave-15 data) vs wave-16 round 6,
            // same seed, same frozen held-out v6 (written and the
            // wave-15 numbers measured before wave-16 data existed).
            let epochs: usize = parse_epochs(&args, 1, 14);
            let v6 = data::held_out_v6_set();
            let train15 = data::train_set_wave15();
            let train = data::train_set_wave16();
            print_mode_counts("wave15 train modes", &train15);
            print_mode_counts("wave16 train modes", &train);
            let mut w15 = Brain::new_seeded(42);
            print_metrics("untrained held-out v6", &w15.evaluate(&v6));
            let r15 = w15.train_curriculum(&train15, epochs);
            println!("wave15 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r15.examples, r15.epochs, r15.steps, r15.first_epoch_loss, r15.last_epoch_loss, r15.seconds);
            print_metrics("wave15 held-out", &w15.evaluate(&held));
            print_heldout_v5(&w15);
            print_heldout_v6(&w15);
            println!("wave15 held-out v6 confusions: {:?}", w15.confusion(&v6));
            let mut w16 = Brain::new_seeded(42);
            let r16 = w16.train_curriculum(&train, epochs);
            println!("wave16 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r16.examples, r16.epochs, r16.steps, r16.first_epoch_loss, r16.last_epoch_loss, r16.seconds);
            print_metrics("wave16 held-out", &w16.evaluate(&held));
            print_heldout_v2(&w16);
            print_heldout_v3(&w16);
            print_heldout_v4(&w16);
            print_heldout_v5(&w16);
            print_heldout_v6(&w16);
            println!("wave16 held-out v6 confusions: {:?}", w16.confusion(&v6));
            println!("params={} (all native, no external weights)", w16.param_count());
            // Shipped-build simulation: English-only subset, seed 11,
            // 14 epochs = crates/unified trained_brain/eval path.
            let shipped_train: Vec<data::Example> = train.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let shipped_v6: Vec<data::Example> = v6.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let mut shipped = Brain::new_seeded(11);
            let rs = shipped.train_curriculum(&shipped_train, 14);
            println!("shipped-sim (en-only, seed11): examples={} loss {:.4} -> {:.4}",
                rs.examples, rs.first_epoch_loss, rs.last_epoch_loss);
            print_metrics("shipped-sim held-out", &shipped.evaluate(&held));
            print_metrics("shipped-sim held-out v6 (en)", &shipped.evaluate(&shipped_v6));
            print_safety_set(&shipped, &shipped_v6, "held_out_v6_refusal", "held_out_v6_clarify");
            println!("summary: {}", shipped.summary_json());
        }

        "compare18" => {
            // Wave-16 recipe (wave-16 data, new 37-tool head) vs
            // wave-18 round 7 (MCP-routing rows), same seed, on
            // held-out v7 (17 newly predictable MCP tools) plus
            // held-out v6 as the regression check.
            let epochs: usize = parse_epochs(&args, 1, 14);
            let v6 = data::held_out_v6_set();
            let v7 = data::held_out_v7_set();
            let train16 = data::train_set_wave16();
            let train = data::train_set_wave18();
            print_mode_counts("wave16 train modes", &train16);
            print_mode_counts("wave18 train modes", &train);
            let (brain_not_mcp, mcp_not_brain) = data::mcp_drift();
            println!("mcp drift: brain_not_mcp={brain_not_mcp:?} mcp_not_brain={mcp_not_brain:?} tools={} mcp_tools={}",
                data::TOOLS.len(), data::MCP_TOOL_NAMES.len());
            let mut w16 = Brain::new_seeded(42);
            print_metrics("untrained held-out v7", &w16.evaluate(&v7));
            let r16 = w16.train_curriculum(&train16, epochs);
            println!("wave16 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r16.examples, r16.epochs, r16.steps, r16.first_epoch_loss, r16.last_epoch_loss, r16.seconds);
            print_metrics("wave16 held-out v7", &w16.evaluate(&v7));
            print_metrics("wave16 held-out v6", &w16.evaluate(&v6));
            let mut w18 = Brain::new_seeded(42);
            let r18 = w18.train_curriculum(&train, epochs);
            println!("wave18 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r18.examples, r18.epochs, r18.steps, r18.first_epoch_loss, r18.last_epoch_loss, r18.seconds);
            print_metrics("wave18 held-out", &w18.evaluate(&held));
            print_metrics("wave18 held-out v6", &w18.evaluate(&v6));
            print_metrics("wave18 held-out v7", &w18.evaluate(&v7));
            println!("wave18 held-out v7 confusions: {:?}", w18.confusion(&v7));
            println!("params={} (all native, no external weights)", w18.param_count());
            // Shipped-build simulation: English-only subset, seed 11,
            // 14 epochs = crates/unified trained_brain/eval path.
            let shipped_train: Vec<data::Example> = train.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let shipped_v6: Vec<data::Example> = v6.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let mut shipped = Brain::new_seeded(11);
            let rs = shipped.train_curriculum(&shipped_train, 14);
            println!("shipped-sim (en-only, seed11): examples={} loss {:.4} -> {:.4}",
                rs.examples, rs.first_epoch_loss, rs.last_epoch_loss);
            print_metrics("shipped-sim held-out v6 (en)", &shipped.evaluate(&shipped_v6));
            print_metrics("shipped-sim held-out v7", &shipped.evaluate(&v7));
            println!("summary: {}", shipped.summary_json());
        }

        "compare19" => {
            // Wave-18 recipe vs wave-19 round 8 (behavior-routing
            // rows), same seed, on held-out v8 (six behavior roles)
            // plus held-out v6/v7 as regression checks.
            let epochs: usize = parse_epochs(&args, 1, 14);
            let v6 = data::held_out_v6_set();
            let v7 = data::held_out_v7_set();
            let v8 = data::held_out_v8_set();
            let v9 = data::held_out_v9_set();
            let train18 = data::train_set_wave18();
            print_mode_counts("wave18 train modes", &train18);
            print_mode_counts("wave19 train modes", &train);
            println!("behavior registry problems: {:?}",
                agent_brain::behavior::validate_behavior_registry());
            let mut w18 = Brain::new_seeded(42);
            print_metrics("untrained held-out v8", &w18.evaluate(&v8));
            let r18 = w18.train_curriculum(&train18, epochs);
            println!("wave18 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r18.examples, r18.epochs, r18.steps, r18.first_epoch_loss, r18.last_epoch_loss, r18.seconds);
            print_metrics("wave18 held-out v8", &w18.evaluate(&v8));
            print_metrics("wave18 held-out v9", &w18.evaluate(&v9));
            print_metrics("wave18 held-out v7", &w18.evaluate(&v7));
            print_metrics("wave18 held-out v6", &w18.evaluate(&v6));
            let mut w19 = Brain::new_seeded(42);
            let r19 = w19.train_curriculum(&train, epochs);
            println!("wave19 recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                r19.examples, r19.epochs, r19.steps, r19.first_epoch_loss, r19.last_epoch_loss, r19.seconds);
            print_metrics("wave19 held-out", &w19.evaluate(&held));
            print_metrics("wave19 held-out v6", &w19.evaluate(&v6));
            print_metrics("wave19 held-out v7", &w19.evaluate(&v7));
            print_metrics("wave19 held-out v8", &w19.evaluate(&v8));
            println!("wave19 held-out v8 confusions: {:?}", w19.confusion(&v8));
            print_metrics("wave19 held-out v9", &w19.evaluate(&v9));
            println!("wave19 held-out v9 confusions: {:?}", w19.confusion(&v9));
            // Behavior-route shape on one held-out phrasing per role.
            for role in ["planner", "actor", "validator", "browser", "computer", "tool"] {
                if let Some(ex) = v8.iter().find(|e| e.sub_intent == role) {
                    let pred = w19.predict(&ex.request);
                    let roles: Vec<&str> = pred.behavior.iter().map(|s| s.role).collect();
                    println!("behavior route [{role}] section={} roles={roles:?}", pred.section);
                }
            }
            println!("params={} (all native, no external weights)", w19.param_count());
            // Shipped-build simulation: English-only subset, seed 11.
            let shipped_train: Vec<data::Example> = train.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let shipped_v6: Vec<data::Example> = v6.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let mut shipped = Brain::new_seeded(11);
            let rs = shipped.train_curriculum(&shipped_train, 14);
            println!("shipped-sim (en-only, seed11): examples={} loss {:.4} -> {:.4}",
                rs.examples, rs.first_epoch_loss, rs.last_epoch_loss);
            print_metrics("shipped-sim held-out v6 (en)", &shipped.evaluate(&shipped_v6));
            print_metrics("shipped-sim held-out v7", &shipped.evaluate(&v7));
            print_metrics("shipped-sim held-out v8", &shipped.evaluate(&v8));
            print_metrics("shipped-sim held-out v9", &shipped.evaluate(&v9));
            println!("summary: {}", shipped.summary_json());
        }
        "compare19wide" => {
            // Round 9 wide: behavior data (20,124) vs wide data
            // (37,740) on frozen held-out v10. NOTE: both arms use
            // the scaled 405,098-param architecture; the original
            // 137,994-param before-measurement on v10 (0.8656) was
            // taken before any wide template existed and is
            // recorded in docs/brain-training-wave19.md. The wide
            // arm adds cosine LR + EMA selection + a DPO-style
            // preference stage on confusable boundaries.
            let epochs: usize = parse_epochs(&args, 1, 14);
            let train_before = data::train_set_wave19_behavior();
            print_mode_counts("behavior train modes", &train_before);
            print_mode_counts("wide train modes", &train);
            println!("params={} (all native, no external weights)",
                Brain::new_seeded(42).param_count());
            let mut before = Brain::new_seeded(42);
            print_metrics("untrained held-out v10", &before.evaluate(&data::held_out_v10_set()));
            let rb = before.train_curriculum(&train_before, epochs);
            println!("behavior recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                rb.examples, rb.epochs, rb.steps,
                rb.first_epoch_loss, rb.last_epoch_loss, rb.seconds);
            print_heldout_v10(&before);
            println!("behavior calibration ECE v10: {:.4}",
                before.calibration_ece(&data::held_out_v10_set()));

            let mut wide = Brain::new_seeded(42);
            let rw = wide.train_curriculum_wide(&train, epochs);
            println!("wide recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s",
                rw.examples, rw.epochs, rw.steps,
                rw.first_epoch_loss, rw.last_epoch_loss, rw.seconds);
            print_heldout_v10(&wide);
            println!("wide calibration ECE v10: {:.4}",
                wide.calibration_ece(&data::held_out_v10_set()));
            // Preference stage (DPO-style, anchor = wide weights):
            // hard-mined pairs only, gated on an internal
            // validation split with rollback. (Ungated training
            // on easy pairs measurably damaged v10: 0.9766 ->
            // 0.9406 in round-9 testing; that path is not used.)
            for (label, set) in [
                ("v6", data::held_out_v6_set()), ("v7", data::held_out_v7_set()),
                ("v8", data::held_out_v8_set()), ("v9", data::held_out_v9_set()),
            ] {
                print_metrics(&format!("wide held-out {label}"), &wide.evaluate(&set));
            }
            let pairs = agent_brain::preference_pairs_hard(&wide, &train, 40);
            println!("hard preference pairs={} accuracy before={:.4}",
                pairs.len(), wide.preference_accuracy(&pairs));
            let gate: Vec<data::Example> =
                train.iter().step_by(20).cloned().collect();
            let kept = wide.train_preferences_gated(
                &pairs, &gate, 0.02, 1, 0.0005, 0.3)
                .expect("gated preference training");
            println!("preference stage kept={kept} accuracy after={:.4}",
                wide.preference_accuracy(&pairs));
            print_heldout_v10(&wide);
            for (label, set) in [
                ("v6", data::held_out_v6_set()), ("v7", data::held_out_v7_set()),
                ("v8", data::held_out_v8_set()), ("v9", data::held_out_v9_set()),
            ] {
                print_metrics(&format!("behavior held-out {label}"), &before.evaluate(&set));
                print_metrics(&format!("wide+pref held-out {label}"), &wide.evaluate(&set));
            }
            print_metrics("wide+pref held-out v1", &wide.evaluate(&held));
            // Hard-example mining sample (next-round candidates).
            let hard = agent_brain::mine_hard_examples(
                &wide, &data::held_out_v10_set(), 5);
            for (ex, ce) in &hard {
                println!("hard v10 ce={ce:.3} section={} mode={}", ex.section, ex.mode);
            }
            // Shipped-build simulation: English-only subset, seed 11,
            // 14 epochs = crates/unified trained_brain path (which
            // calls train_curriculum; wide trainer shown for the
            // coordinator decision in the doc).
            let shipped_train: Vec<data::Example> = train.iter()
                .filter(|e| e.request.is_ascii()).cloned().collect();
            let mut shipped = Brain::new_seeded(11);
            let rs = shipped.train_curriculum(&shipped_train, 14);
            println!("shipped-sim (en-only, seed11, train_curriculum): examples={} loss {:.4} -> {:.4} in {:.2}s",
                rs.examples, rs.first_epoch_loss, rs.last_epoch_loss, rs.seconds);
            print_heldout_v10(&shipped);
            print_metrics("shipped-sim held-out v6 (en)",
                &shipped.evaluate(&data::held_out_v6_set().into_iter()
                    .filter(|e| e.request.is_ascii()).collect::<Vec<_>>()));
            println!("summary: {}", shipped.summary_json());
        }
        "eval10" => {
            // Frozen held-out v10 against the CURRENT recipe. Used
            // to measure the wave-19 behavior recipe on v10 before
            // any round-9 wide training existed (see data.rs).
            let epochs: usize = parse_epochs(&args, 1, 14);
            let mut brain = Brain::new_seeded(42);
            print_metrics("untrained held-out v10", &brain.evaluate(&data::held_out_v10_set()));
            let report = brain.train_curriculum(&train, epochs);
            println!("recipe: examples={} epochs={} steps={} loss {:.4} -> {:.4} in {:.2}s params={}",
                report.examples, report.epochs, report.steps,
                report.first_epoch_loss, report.last_epoch_loss, report.seconds,
                brain.param_count());
            print_heldout_v10(&brain);
            print_metrics("held-out v6 (regression)", &brain.evaluate(&data::held_out_v6_set()));
            print_metrics("held-out v7 (regression)", &brain.evaluate(&data::held_out_v7_set()));
            print_metrics("held-out v8 (regression)", &brain.evaluate(&data::held_out_v8_set()));
            print_metrics("held-out v9 (regression)", &brain.evaluate(&data::held_out_v9_set()));
        }
        "--help" | "-h" | "help" => {
            println!("usage: agent-brain (train [weights_out] [epochs]|eval [weights]|predict [weights] <request...>|probe [weights] <probe.tsv>|demo-online|compare|compare13|compare14|compare15|compare16|compare18|compare19|compare19wide|eval10 [epochs])");
        }
        other => {
            eprintln!("unknown command: {other} (train|eval|predict|probe|demo-online|compare|compare13|compare14|compare15|compare16|compare18|compare19|compare19wide|eval10)");
            std::process::exit(2);
        }
    }
}
