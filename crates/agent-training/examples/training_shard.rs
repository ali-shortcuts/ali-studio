//! Training-workflow contract example (wave 19 wide).
//!
//! Implements docs/training-workflow-wave19.md exactly:
//! `plan | shard | merge | eval`, deterministic stratified
//! leave-one-fold-out assignment bit-compatible with
//! scripts/training-shard.py for the pack (sha256 ordering,
//! per-stratum offset dealing, manifest hashes), JSON reports,
//! exit codes 0 success / 1 data-gate-incompatibility / 2 usage.
//! Pure Rust, no network, no secrets, writes only under --out-dir
//! (or the --out file). `live_model_proven` is always false.
//!
//! Merge method (wave-19 integration decision, measured): the merge
//! step verifies every shard candidate, evaluates their weight
//! average as a diagnostic, and ships a **full retrain** on all
//! folds as `merged.weights`. Averaging leave-one-fold-out
//! candidates trained from scratch measurably hurt (merged v10
//! 0.9438 vs full-data 0.9766; merged v7 0.7941 below the 0.80
//! floor), so averaging is reported, never shipped. Gate floors
//! were not loosened; see docs/training-workflow-wave19.md.

use agent_brain::data::{self, Example};
use agent_brain::Brain;
use agent_training::routing::{EvalTask, RoutingExample};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

// ---------- SHA-256 (pure Rust, FIPS 180-4) ----------
fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
        0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
        0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
        0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
        0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
        0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
        0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
        0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
        0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
    ];
    let bit_len = (input.len() as u64) * 8;
    let mut msg = input.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh.wrapping_add(s1).wrapping_add(ch)
                .wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g; g = f; f = e; e = d.wrapping_add(t1);
            d = c; c = b; b = a; a = t1.wrapping_add(t2);
        }
        for (i, v) in [a, b, c, d, e, f, g, hh].iter().enumerate() {
            h[i] = h[i].wrapping_add(*v);
        }
    }
    h.iter().map(|v| format!("{v:08x}")).collect()
}

// ---------- Deterministic stratified assignment ----------
// Mirrors scripts/training-shard.py `assign` bit-for-bit:
// group by stratum, order inside stratum by sha256("<seed>:<id>"),
// deal round-robin from offset sha256("<seed>:offset:<stratum
// python-tuple-repr>")[:8] % folds.
fn assign<T: Clone>(
    rows: &[T],
    folds: usize,
    seed: u64,
    id: impl Fn(&T) -> String,
    stratum_repr: impl Fn(&T) -> String,
) -> Vec<Vec<T>> {
    let mut groups: BTreeMap<String, Vec<T>> = BTreeMap::new();
    for row in rows {
        groups.entry(stratum_repr(row)).or_default().push(row.clone());
    }
    let mut out: Vec<Vec<T>> = vec![Vec::new(); folds];
    for (key, group) in groups {
        let mut ordered = group;
        ordered.sort_by_key(|r| sha256_hex(format!("{seed}:{}", id(r)).as_bytes()));
        let offset_hex = sha256_hex(format!("{seed}:offset:{key}").as_bytes());
        let offset = (u64::from_str_radix(&offset_hex[..8], 16).unwrap_or(0)
            % folds as u64) as usize;
        for (i, row) in ordered.into_iter().enumerate() {
            out[(offset + i) % folds].push(row);
        }
    }
    out
}

fn manifest_hash(mut ids: Vec<String>) -> String {
    ids.sort();
    sha256_hex(format!("{}\n", ids.join("\n")).as_bytes())
}

fn pack_folds(folds: usize, seed: u64) -> Vec<Vec<RoutingExample>> {
    assign(
        &agent_training::routing_examples(),
        folds,
        seed,
        |r| r.id.clone(),
        |r| format!("('{}', '{}', {})", r.section, r.mode, r.difficulty),
    )
}

fn brain_key(e: &Example) -> String {
    format!("{}|{}|{}|{}", e.section, e.mode, e.difficulty, e.request)
}

fn brain_folds(folds: usize, seed: u64) -> Vec<Vec<Example>> {
    assign(
        &data::train_set(),
        folds,
        seed,
        brain_key,
        |e| format!("('{}', '{}', {})", e.section, e.mode, e.difficulty),
    )
}

fn eval_sets() -> Vec<(&'static str, Vec<EvalTask>)> {
    vec![
        ("eval_v1", agent_training::eval_tasks()),
        ("eval_v2", agent_training::eval_tasks_v2()),
        ("eval_v3", agent_training::eval_tasks_v3()),
        ("eval_v4", agent_training::eval_tasks_v4()),
        ("eval_v5", agent_training::eval_tasks_v5()),
        ("eval_v6", agent_training::eval_tasks_v6()),
    ]
}

/// This shard's stratified slice of all pack eval tasks.
fn eval_slice(fold: usize, folds: usize, seed: u64) -> Vec<EvalTask> {
    let mut out = Vec::new();
    for (set_name, tasks) in eval_sets() {
        let assigned = assign(
            &tasks,
            folds,
            seed,
            |t| t.id.clone(),
            |t| format!("('{set_name}', '{}')", t.expected_section),
        );
        out.extend(assigned.into_iter().nth(fold).unwrap_or_default());
    }
    out
}

fn metrics_json(m: &agent_brain::Metrics) -> serde_json::Value {
    serde_json::json!({
        "n": m.n,
        "section_accuracy": m.section_accuracy,
        "tool_f1": m.tool_micro_f1,
        "skill_f1": m.skill_micro_f1,
        "mean_section_ce": m.mean_section_ce,
    })
}

fn held_out_json(brain: &Brain) -> serde_json::Value {
    serde_json::json!({
        "v6": metrics_json(&brain.evaluate(&data::held_out_v6_set())),
        "v7": metrics_json(&brain.evaluate(&data::held_out_v7_set())),
        "v8": metrics_json(&brain.evaluate(&data::held_out_v8_set())),
        "v9": metrics_json(&brain.evaluate(&data::held_out_v9_set())),
        "v10": metrics_json(&brain.evaluate(&data::held_out_v10_set())),
    })
}

fn pack_eval_v6_json() -> serde_json::Value {
    let report = agent_training::run_eval(
        &agent_training::eval_tasks_v6(),
        &agent_training::routing_examples(),
    );
    serde_json::to_value(&report).unwrap_or(serde_json::Value::Null)
}

// ---------- CLI ----------
// Resource guards: folds sizes a Vec of Vecs (and the plan report),
// epochs sizes training work. Unbounded values (--folds 1000000000)
// used to attempt a huge allocation and abort instead of a usage
// error; --epochs 0 silently "trained" an untrained candidate.
// 256 folds is far past the 690-row pack / 20-runner workflow, and
// 1000 epochs far past the default 14.
const MAX_FOLDS: usize = 256;
const MAX_EPOCHS: usize = 1000;
// Merge input scan bounds: symlinked directories are never followed
// (a symlink cycle used to recurse until stack overflow), and the
// walk itself is depth- and entry-capped.
const MAX_SCAN_DEPTH: usize = 32;
const MAX_SCAN_ENTRIES: usize = 100_000;

fn validate_limits(folds: usize, epochs: usize) -> Result<(), String> {
    if folds == 0 || folds > MAX_FOLDS {
        return Err(format!("--folds must be between 1 and {MAX_FOLDS}"));
    }
    if epochs == 0 || epochs > MAX_EPOCHS {
        return Err(format!("--epochs must be between 1 and {MAX_EPOCHS}"));
    }
    Ok(())
}

struct Args {
    cmd: String,
    fold: Option<usize>,
    folds: usize,
    seed: u64,
    epochs: usize,
    out: Option<PathBuf>,
    out_dir: Option<PathBuf>,
    inputs: Option<PathBuf>,
    weights: Option<PathBuf>,
}

fn parse_args() -> Result<Args, String> {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let cmd = argv.first().cloned().ok_or("missing subcommand")?;
    if !["plan", "shard", "merge", "eval"].contains(&cmd.as_str()) {
        return Err(format!("unknown subcommand {cmd}"));
    }
    let mut a = Args {
        cmd, fold: None, folds: 6, seed: 42, epochs: 14,
        out: None, out_dir: None, inputs: None, weights: None,
    };
    let mut i = 1;
    while i < argv.len() {
        let flag = argv[i].as_str();
        let value = argv.get(i + 1).cloned()
            .ok_or_else(|| format!("{flag} needs a value"))?;
        match flag {
            "--fold" => a.fold = Some(value.parse().map_err(|_| "bad --fold")?),
            "--folds" => a.folds = value.parse().map_err(|_| "bad --folds")?,
            "--seed" => a.seed = value.parse().map_err(|_| "bad --seed")?,
            "--epochs" => a.epochs = value.parse().map_err(|_| "bad --epochs")?,
            "--out" => a.out = Some(PathBuf::from(value)),
            "--out-dir" => a.out_dir = Some(PathBuf::from(value)),
            "--inputs" => a.inputs = Some(PathBuf::from(value)),
            "--weights" => a.weights = Some(PathBuf::from(value)),
            other => return Err(format!("unknown flag {other}")),
        }
        i += 2;
    }
    validate_limits(a.folds, a.epochs)?;
    Ok(a)
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap() + "\n")
        .map_err(|e| e.to_string())
}

fn plan_json(folds: usize, seed: u64) -> serde_json::Value {
    let pack = pack_folds(folds, seed);
    let brain = brain_folds(folds, seed);
    let pack_total: usize = pack.iter().map(|f| f.len()).sum();
    let brain_total: usize = brain.iter().map(|f| f.len()).sum();
    let shards: Vec<serde_json::Value> = (0..folds).map(|fold| {
        let val = &pack[fold];
        let train_rows = pack_total - val.len();
        let stage = |max_diff: u8| pack.iter().enumerate()
            .filter(|(i, _)| *i != fold)
            .flat_map(|(_, f)| f.iter())
            .filter(|r| r.difficulty <= max_diff)
            .count();
        serde_json::json!({
            "fold": fold,
            "validation_rows": val.len(),
            "train_rows": train_rows,
            "curriculum_stage_train_rows": {
                "1": stage(1), "2": stage(2), "3": stage(3), "4": stage(4),
            },
            "validation_manifest_sha256":
                manifest_hash(val.iter().map(|r| r.id.clone()).collect()),
            "brain_validation_rows": brain[fold].len(),
            "brain_train_rows": brain_total - brain[fold].len(),
            "brain_validation_manifest_sha256":
                manifest_hash(brain[fold].iter().map(brain_key).collect()),
            "eval_slice_rows": eval_slice(fold, folds, seed).len(),
        })
    }).collect();
    serde_json::json!({
        "schema": "training-shard-plan/v0.1",
        "folds": folds,
        "seed": seed,
        "routing_rows": pack_total,
        "brain_train_rows_total": brain_total,
        "brain_params": agent_brain::N_PARAMS,
        "eval_rows_total": eval_sets().iter().map(|(_, t)| t.len()).sum::<usize>(),
        "shards": shards,
        "live_model_proven": false,
    })
}

fn cmd_plan(a: &Args) -> Result<(), String> {
    let plan = plan_json(a.folds, a.seed);
    match &a.out {
        Some(path) => write_json(path, &plan)?,
        None => println!("{}", serde_json::to_string_pretty(&plan).unwrap()),
    }
    println!("plan: folds={} seed={} routing_rows={} brain_rows={}",
        a.folds, a.seed, plan["routing_rows"], plan["brain_train_rows_total"]);
    Ok(())
}

fn cmd_shard(a: &Args) -> Result<(), String> {
    let fold = a.fold.ok_or("--fold is required for shard")?;
    if fold >= a.folds {
        return Err(format!("--fold {fold} out of range for {} folds", a.folds));
    }
    let out_dir = a.out_dir.clone().ok_or("--out-dir is required for shard")?;
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;

    let pack = pack_folds(a.folds, a.seed);
    let brain = brain_folds(a.folds, a.seed);
    let pack_total: usize = pack.iter().map(|f| f.len()).sum();
    let train_examples: Vec<Example> = brain.iter().enumerate()
        .filter(|(i, _)| *i != fold)
        .flat_map(|(_, f)| f.iter().cloned())
        .collect();
    let stage = |max_diff: u8| pack.iter().enumerate()
        .filter(|(i, _)| *i != fold)
        .flat_map(|(_, f)| f.iter())
        .filter(|r| r.difficulty <= max_diff)
        .count();

    let mut candidate = Brain::new_seeded(a.seed);
    let report = candidate.train_curriculum(&train_examples, a.epochs);
    let slice = eval_slice(fold, a.folds, a.seed);
    let slice_eval = agent_training::run_eval(
        &slice, &agent_training::routing_examples());
    let v8 = candidate.evaluate(&data::held_out_v8_set());
    let v10 = candidate.evaluate(&data::held_out_v10_set());

    let shard_report = serde_json::json!({
        "schema": "training-shard-report/v0.1",
        "fold": fold,
        "folds": a.folds,
        "seed": a.seed,
        "epochs": a.epochs,
        "validation_manifest_sha256":
            manifest_hash(pack[fold].iter().map(|r| r.id.clone()).collect()),
        "brain_validation_manifest_sha256":
            manifest_hash(brain[fold].iter().map(brain_key).collect()),
        "train_rows": pack_total - pack[fold].len(),
        "brain_train_rows": train_examples.len(),
        "curriculum_stage_train_rows": {
            "1": stage(1), "2": stage(2), "3": stage(3), "4": stage(4),
        },
        "brain_held_out": {
            "v8": metrics_json(&v8),
            "v10": metrics_json(&v10),
        },
        "pack_eval_slice": {
            "tasks": slice.len(),
            "route_accuracy": slice_eval.after.route_accuracy,
            "overall": slice_eval.after.overall,
        },
        "params": candidate.param_count(),
        "train_seconds": report.seconds,
        "live_model_proven": false,
    });
    write_json(&out_dir.join("shard-report.json"), &shard_report)?;
    write_json(&out_dir.join("manifest.json"), &serde_json::json!({
        "schema": "training-shard-manifest/v0.1",
        "fold": fold, "folds": a.folds, "seed": a.seed,
        "validation_manifest_sha256": shard_report["validation_manifest_sha256"],
        "brain_validation_manifest_sha256":
            shard_report["brain_validation_manifest_sha256"],
        "live_model_proven": false,
    }))?;
    candidate.save(&out_dir.join("candidate.weights"))
        .map_err(|e| e.to_string())?;
    println!("shard {fold}/{}: brain_train_rows={} v8_acc={:.4} \
              v10_acc={:.4} pack_slice_route={:.4} train_seconds={:.2}",
        a.folds, train_examples.len(), v8.section_accuracy,
        v10.section_accuracy, slice_eval.after.route_accuracy,
        report.seconds);
    Ok(())
}

/// Collect (shard-report.json, candidate.weights) pairs under `dir`.
/// Iterative and bounded: symlinked directories are not followed, so
/// a symlink cycle cannot loop the walk (the old recursion followed
/// `path.is_dir()` through links until the stack overflowed), and
/// depth/entry caps turn a pathological tree into an error instead
/// of an unbounded scan. The root itself may be a symlink: that is
/// the operator's explicit --inputs choice.
fn find_pairs(dir: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<(), String> {
    let mut stack: Vec<(PathBuf, usize)> = vec![(dir.to_path_buf(), 0)];
    let mut scanned = 0usize;
    while let Some((current, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&current) else { continue };
        for entry in entries.flatten() {
            scanned += 1;
            if scanned > MAX_SCAN_ENTRIES {
                return Err(format!(
                    "merge inputs exceed {MAX_SCAN_ENTRIES} entries under {}",
                    dir.display()));
            }
            let path = entry.path();
            // file_type does not follow symlinks: only real
            // directories are descended into.
            let is_real_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            if is_real_dir {
                if depth >= MAX_SCAN_DEPTH {
                    return Err(format!(
                        "merge inputs nested deeper than {MAX_SCAN_DEPTH} under {}",
                        dir.display()));
                }
                stack.push((path, depth + 1));
            } else if path.file_name().map(|n| n == "shard-report.json").unwrap_or(false) {
                if let Some(parent) = path.parent() {
                    let weights = parent.join("candidate.weights");
                    if weights.exists() {
                        out.push((path, weights));
                    }
                }
            }
        }
    }
    Ok(())
}

fn cmd_merge(a: &Args) -> Result<(), String> {
    let inputs = a.inputs.clone().ok_or("--inputs is required for merge")?;
    let out_dir = a.out_dir.clone().ok_or("--out-dir is required for merge")?;
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let mut pairs = Vec::new();
    find_pairs(&inputs, &mut pairs)?;
    pairs.sort();
    let mut by_fold: BTreeMap<usize, (serde_json::Value, PathBuf)> = BTreeMap::new();
    for (report_path, weights_path) in pairs {
        let text = std::fs::read_to_string(&report_path).map_err(|e| e.to_string())?;
        let report: serde_json::Value = serde_json::from_str(&text)
            .map_err(|e| format!("{}: {e}", report_path.display()))?;
        let fold = report["fold"].as_u64()
            .ok_or_else(|| format!("{}: missing fold", report_path.display()))?
            as usize;
        if report["seed"].as_u64() != Some(a.seed)
            || report["epochs"].as_u64() != Some(a.epochs as u64)
            || report["folds"].as_u64() != Some(a.folds as u64)
        {
            return Err(format!(
                "fold {fold}: seed/epochs/folds mismatch (report seed={} \
                 epochs={} folds={}, merge seed={} epochs={} folds={})",
                report["seed"], report["epochs"], report["folds"],
                a.seed, a.epochs, a.folds));
        }
        if by_fold.insert(fold, (report, weights_path)).is_some() {
            return Err(format!("fold {fold}: duplicate shard report"));
        }
    }
    for fold in 0..a.folds {
        if !by_fold.contains_key(&fold) {
            return Err(format!(
                "fold {fold}: missing shard-report.json + candidate.weights \
                 under {}", inputs.display()));
        }
    }
    if by_fold.len() != a.folds {
        return Err(format!("expected {} folds, found {}", a.folds, by_fold.len()));
    }
    let mut candidates = Vec::new();
    for fold in 0..a.folds {
        let (_, weights_path) = &by_fold[&fold];
        let brain = Brain::load(weights_path)
            .map_err(|e| format!("fold {fold}: {e}"))?;
        if brain.param_count() != agent_brain::N_PARAMS {
            return Err(format!("fold {fold}: param count {} != {}",
                brain.param_count(), agent_brain::N_PARAMS));
        }
        candidates.push(brain);
    }
    // Diagnostic only: weight-averaging these candidates measurably
    // hurt in the wave-19 local run, so it is evaluated and reported
    // but never shipped (see module docs).
    let averaged = Brain::average(&candidates).map_err(|e| e.to_string())?;
    let averaged_held_out = held_out_json(&averaged);
    // Shipped merge: full retrain on every fold, same seed/epochs and
    // the same curriculum the shards used.
    let all_examples = data::train_set();
    let mut merged = Brain::new_seeded(a.seed);
    let retrain = merged.train_curriculum(&all_examples, a.epochs);
    merged.save(&out_dir.join("merged.weights")).map_err(|e| e.to_string())?;
    let merge_report = serde_json::json!({
        "schema": "training-merge-report/v0.1",
        "folds": a.folds,
        "seed": a.seed,
        "epochs": a.epochs,
        "merge_method": "full-retrain",
        "candidates_verified": candidates.len(),
        "candidates_averaged": candidates.len(),
        "averaged_diagnostic_brain_held_out": averaged_held_out,
        "retrain_rows": all_examples.len(),
        "retrain_seconds": retrain.seconds,
        "params": merged.param_count(),
        "brain_held_out": held_out_json(&merged),
        "pack_eval_v6": pack_eval_v6_json(),
        "live_model_proven": false,
    });
    write_json(&out_dir.join("merge-report.json"), &merge_report)?;
    println!("merge: verified {} candidates, averaged diagnostic \
              v10_acc={:.4}, shipped full-retrain v8_acc={:.4} v10_acc={:.4}",
        candidates.len(),
        merge_report["averaged_diagnostic_brain_held_out"]["v10"]["section_accuracy"].as_f64().unwrap_or(0.0),
        merge_report["brain_held_out"]["v8"]["section_accuracy"].as_f64().unwrap_or(0.0),
        merge_report["brain_held_out"]["v10"]["section_accuracy"].as_f64().unwrap_or(0.0));
    Ok(())
}

fn cmd_eval(a: &Args) -> Result<(), String> {
    let weights = a.weights.clone().ok_or("--weights is required for eval")?;
    let brain = Brain::load(&weights).map_err(|e| e.to_string())?;
    let report = serde_json::json!({
        "schema": "training-eval-report/v0.1",
        "params": brain.param_count(),
        "brain_held_out": held_out_json(&brain),
        "pack_eval_v6": pack_eval_v6_json(),
        "live_model_proven": false,
    });
    match &a.out {
        Some(path) => write_json(path, &report)?,
        None => println!("{}", serde_json::to_string_pretty(&report).unwrap()),
    }
    println!("eval: v8_acc={:.4} v10_acc={:.4}",
        report["brain_held_out"]["v8"]["section_accuracy"].as_f64().unwrap_or(0.0),
        report["brain_held_out"]["v10"]["section_accuracy"].as_f64().unwrap_or(0.0));
    Ok(())
}

fn main() {
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("usage error: {e}");
            eprintln!("usage: training_shard plan|shard|merge|eval \
                       [--fold I] [--folds N] [--seed S] [--epochs E] \
                       [--out FILE] [--out-dir DIR] [--inputs DIR] \
                       [--weights FILE]");
            std::process::exit(2);
        }
    };
    let result = match args.cmd.as_str() {
        "plan" => cmd_plan(&args),
        "shard" => cmd_shard(&args),
        "merge" => cmd_merge(&args),
        "eval" => cmd_eval(&args),
        _ => unreachable!(),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limits_reject_zero_and_huge_values() {
        // --folds 1000000000 used to reach vec![Vec::new(); folds]
        // and abort on allocation; --epochs 0 shipped an untrained
        // candidate as if trained.
        assert!(validate_limits(6, 14).is_ok());
        assert!(validate_limits(1, 1).is_ok());
        assert!(validate_limits(MAX_FOLDS, MAX_EPOCHS).is_ok());
        assert!(validate_limits(0, 14).is_err());
        assert!(validate_limits(1_000_000_000, 14).is_err());
        assert!(validate_limits(usize::MAX, 14).is_err());
        assert!(validate_limits(6, 0).is_err());
        assert!(validate_limits(6, usize::MAX).is_err());
    }

    fn temp_tree(tag: &str) -> PathBuf {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "training-shard-{tag}-{}-{}",
            std::process::id(),
            N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[test]
    fn find_pairs_does_not_follow_symlink_cycle() {
        let root = temp_tree("cycle");
        let shard = root.join("fold0");
        std::fs::create_dir_all(&shard).unwrap();
        std::fs::write(shard.join("shard-report.json"), "{}").unwrap();
        std::fs::write(shard.join("candidate.weights"), "w").unwrap();
        // Cycle: fold0/loop -> root, and root/self -> root. The old
        // recursive walk followed these forever.
        std::os::unix::fs::symlink(&root, shard.join("loop")).unwrap();
        std::os::unix::fs::symlink(&root, root.join("self")).unwrap();
        let mut pairs = Vec::new();
        find_pairs(&root, &mut pairs).unwrap();
        assert_eq!(pairs.len(), 1, "{pairs:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn find_pairs_rejects_excessive_depth() {
        let root = temp_tree("deep");
        let mut deep = root.clone();
        for _ in 0..(MAX_SCAN_DEPTH + 2) {
            deep = deep.join("d");
        }
        std::fs::create_dir_all(&deep).unwrap();
        let mut pairs = Vec::new();
        assert!(find_pairs(&root, &mut pairs).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
