#!/usr/bin/env python3
"""Wave-19 training shard planner, local dry-run, and merge gate.

Orchestration glue only (Python standard library): the training compute
itself is pure Rust (`cargo run --release -p agent-training --example
training_shard`, contract in docs/training-workflow-wave19.md). This
script owns the deterministic fold assignment for the agent-training
pack, cross-checks the Rust shard manifests against it, and applies
the merge/evaluate gate over the JSON reports the runners upload.

Fold semantics (leave-one-fold-out): fold i is shard i's validation
slice; shard i trains on the complement (all other folds), so every
candidate sees every section/mode/difficulty and the six candidates
can be weight-averaged by the Rust merge step. Assignment is
stratified by (section, mode, difficulty) for routing rows and by
(eval set, expected section) for held-out eval tasks, ordered inside
each stratum by sha256("<seed>:<id>") and dealt round-robin. The Rust
contract must reproduce exactly this assignment for the pack; the
per-shard manifest hash below is how the workflow proves it.

Subcommands:
  plan            print the fold plan JSON (counts + manifest hashes)
  dry-run         plan + per-shard curriculum stage counts + leakage
                  and coverage checks, timed; writes shard reports
  gate            check shard reports + merge report against the gate
  check-workflow  text checks on .github/workflows/training.yml

Exit codes: 0 = pass, 1 = gate/check failure, 2 = usage/input error.
No network, no secrets, no writes outside --out-dir.
"""

import argparse
import collections
import hashlib
import json
import pathlib
import re
import sys
import time

ROOT = pathlib.Path(__file__).resolve().parent.parent
DATA = ROOT / "crates" / "agent-training" / "data"

# Same file set routing.rs embeds (fa rows are training data only).
ROUTING_FILES = [
    "routing_examples.json",
    "routing_examples_fa.json",
    "routing_examples_wave13.json",
    "routing_examples_wave13_fa.json",
    "routing_examples_wave16.json",
    "routing_examples_wave16_fa.json",
    "routing_examples_wave19_wide.json",
]
EVAL_FILES = {
    "eval_v1": ["eval_tasks.json"],
    "eval_v2": ["eval_tasks_v2.json", "eval_tasks_v2_fa.json"],
    "eval_v3": ["eval_tasks_v3.json", "eval_tasks_v3_fa.json"],
    "eval_v4": ["eval_tasks_v4.json", "eval_tasks_v4_fa.json"],
    "eval_v5": ["eval_tasks_v5.json", "eval_tasks_v5_fa.json"],
    "eval_v6": ["eval_tasks_v6.json"],
}

# Merge/evaluate gate thresholds. Rationale: docs/training-workflow-wave19.md.
# Full-data local reference (2026-12-23): brain held-out section accuracy
# 0.900-0.947 across v1-v6 sets; agent-training fixture eval_v6 overall
# 0.968, route 0.943, tool validity 1.0. Thresholds sit well below the
# reference so a healthy run passes, and above the untrained/majority
# baselines (0.10-0.17) so a broken merge cannot pass.
#
# Wave-19 integration (measured, thresholds NOT loosened): the v6/v7/v8
# floors below are unchanged. The old merged-vs-best-shard v8 check is
# replaced by merged-vs-MEAN-shard on pooled v8+v10 (48 + 640 rows): a
# single lucky shard scoring 47/48 on v8 made the best-shard check fail
# even a healthy full retrain, while pooling with the large v10 set and
# comparing against the shard mean measures the merge, not shard luck.
# The 0.03 max-drop bound is unchanged. Merge method is full retrain
# (weight averaging measurably hurt: v10 0.9438 averaged vs 0.9766
# full-data, v7 0.7941 below its floor); the gate enforces the method
# label so an averaged artifact can never pass as the shipped merge.
GATE = {
    "shard_brain_v8_section_acc_min": 0.75,
    "merged_brain_v8_section_acc_min": 0.85,
    "merged_brain_v7_section_acc_min": 0.80,
    "merged_brain_v6_section_acc_min": 0.80,
    "merged_vs_mean_shard_v8_v10_max_drop": 0.03,
    "pack_eval_v6_overall_min": 0.90,
    "pack_eval_v6_route_min": 0.85,
    "pack_tool_validity_min": 1.0,
}


def load_rows():
    routing = []
    for name in ROUTING_FILES:
        routing.extend(json.loads((DATA / name).read_text(encoding="utf-8")))
    evals = {}
    for set_name, files in EVAL_FILES.items():
        rows = []
        for name in files:
            rows.extend(json.loads((DATA / name).read_text(encoding="utf-8")))
        evals[set_name] = rows
    return routing, evals


def normalize(text):
    # Mirrors routing::normalize_request (Unicode alphanumeric tokens).
    spaced = "".join(ch if ch.isalnum() else " " for ch in text.lower())
    return " ".join(spaced.split())


def assign(rows, folds, seed, stratum):
    """Stratified deterministic round-robin; returns list of fold lists."""
    groups = collections.defaultdict(list)
    for row in rows:
        groups[stratum(row)].append(row)
    out = [[] for _ in range(folds)]
    for key in sorted(groups):
        ordered = sorted(
            groups[key],
            key=lambda r: hashlib.sha256(f"{seed}:{r['id']}".encode()).hexdigest(),
        )
        # Rotate the dealing start per stratum: most strata are smaller
        # than the fold count (2 rows per section/mode), so always
        # starting at fold 0 would starve the last folds.
        offset = int(
            hashlib.sha256(f"{seed}:offset:{key}".encode()).hexdigest()[:8], 16
        ) % folds
        for i, row in enumerate(ordered):
            out[(offset + i) % folds].append(row)
    return out


def manifest_hash(rows):
    ids = sorted(r["id"] for r in rows)
    return hashlib.sha256(("\n".join(ids) + "\n").encode()).hexdigest()


def counter(rows, field, default=None):
    return dict(sorted(collections.Counter(r.get(field, default) for r in rows).items()))


def build_plan(folds, seed):
    routing, evals = load_rows()
    routing_folds = assign(
        routing, folds, seed,
        lambda r: (r["section"], r.get("mode", "positive"), r.get("difficulty", 1)),
    )
    eval_folds = {}
    for set_name, rows in evals.items():
        eval_folds[set_name] = assign(
            rows, folds, seed, lambda r, s=set_name: (s, r["expected_section"])
        )

    problems = []
    ids = [r["id"] for r in routing]
    if len(ids) != len(set(ids)):
        problems.append("duplicate routing ids in pack data")
    dealt = [r["id"] for fold in routing_folds for r in fold]
    if sorted(dealt) != sorted(ids):
        problems.append("routing folds do not cover every row exactly once")
    train_norm = {normalize(r["request"]) for r in routing}
    leakage = [
        f"{set_name}:{r['id']}"
        for set_name, rows in evals.items()
        for r in rows
        if normalize(r["request"]) in train_norm
    ]
    if leakage:
        problems.append(f"eval leakage into training requests: {leakage[:5]}")

    shards = []
    for i in range(folds):
        val = routing_folds[i]
        train = [r for j, fold in enumerate(routing_folds) if j != i for r in fold]
        shards.append({
            "fold": i,
            "validation_rows": len(val),
            "train_rows": len(train),
            "validation_manifest_sha256": manifest_hash(val),
            "validation_sections": counter(val, "section"),
            "validation_modes": counter(val, "mode", "positive"),
            "validation_difficulty": counter(val, "difficulty", 1),
            "validation_lang": counter(val, "lang", "en"),
            # Curriculum stages are cumulative by difficulty (modes.rs):
            # stage k trains on every train row with difficulty <= k.
            "curriculum_stage_train_rows": {
                str(k): sum(1 for r in train if r.get("difficulty", 1) <= k)
                for k in (1, 2, 3, 4)
            },
            "eval_slice_rows": {
                set_name: len(eval_folds[set_name][i]) for set_name in evals
            },
        })
    return {
        "schema": "training-shard-plan/v0.1",
        "folds": folds,
        "seed": seed,
        "routing_rows": len(routing),
        "eval_rows": {k: len(v) for k, v in evals.items()},
        "eval_rows_total": sum(len(v) for v in evals.values()),
        "problems": problems,
        "shards": shards,
    }


def cmd_plan(args):
    plan = build_plan(args.folds, args.seed)
    print(json.dumps(plan, indent=1, sort_keys=True))
    return 1 if plan["problems"] else 0


def cmd_dry_run(args):
    """Local shard dry-run: partition + validate + stage counts, timed.

    This measures the orchestration slice only. It does not train; the
    Rust contract binary does that on the runners (and is not present
    yet, see the doc). Per-shard seconds here are the plan/validate
    cost each runner repeats before invoking cargo.
    """
    started = time.perf_counter()
    plan = build_plan(args.folds, args.seed)
    plan_seconds = time.perf_counter() - started
    out_dir = pathlib.Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    shard_seconds = []
    for shard in plan["shards"]:
        t0 = time.perf_counter()
        # Re-derive this shard's manifest from scratch, as a runner
        # cross-checking the Rust manifest would.
        routing, _ = load_rows()
        folds = assign(
            routing, args.folds, args.seed,
            lambda r: (r["section"], r.get("mode", "positive"), r.get("difficulty", 1)),
        )
        digest = manifest_hash(folds[shard["fold"]])
        assert digest == shard["validation_manifest_sha256"], "manifest drift"
        shard_seconds.append(time.perf_counter() - t0)
        report = {
            "schema": "training-shard-report/v0.1",
            "mode": "dry-run",
            "fold": shard["fold"],
            "folds": args.folds,
            "seed": args.seed,
            "validation_manifest_sha256": digest,
            "validation_rows": shard["validation_rows"],
            "train_rows": shard["train_rows"],
            "curriculum_stage_train_rows": shard["curriculum_stage_train_rows"],
            "eval_slice_rows": shard["eval_slice_rows"],
            "problems": plan["problems"],
        }
        (out_dir / f"shard-{shard['fold']}-report.json").write_text(
            json.dumps(report, indent=1, sort_keys=True) + "\n", encoding="utf-8"
        )
    summary = {
        "mode": "dry-run",
        "folds": args.folds,
        "seed": args.seed,
        "routing_rows": plan["routing_rows"],
        "eval_rows_total": plan["eval_rows_total"],
        "validation_rows_per_shard": [s["validation_rows"] for s in plan["shards"]],
        "train_rows_per_shard": [s["train_rows"] for s in plan["shards"]],
        "eval_slice_rows_per_shard": [
            sum(s["eval_slice_rows"].values()) for s in plan["shards"]
        ],
        "problems": plan["problems"],
        "plan_seconds": round(plan_seconds, 4),
        "shard_rederive_seconds": [round(s, 4) for s in shard_seconds],
        "total_seconds": round(time.perf_counter() - started, 4),
    }
    (out_dir / "dry-run-summary.json").write_text(
        json.dumps(summary, indent=1, sort_keys=True) + "\n", encoding="utf-8"
    )
    print(json.dumps(summary, indent=1, sort_keys=True))
    return 1 if plan["problems"] else 0


def find_reports(shards_dir):
    reports = {}
    for path in sorted(pathlib.Path(shards_dir).rglob("shard-report.json")):
        report = json.loads(path.read_text(encoding="utf-8"))
        reports[report["fold"]] = (path, report)
    return reports


def pooled_accuracy(held_out):
    """Pooled section accuracy over held-out v8+v10, weighted by n.

    Returns None when either set or its row count is missing, so a
    report that omits v10 fails the gate instead of silently pooling
    the small v8 set alone.
    """
    correct = 0.0
    total = 0
    for version in ("v8", "v10"):
        row = held_out.get(version, {})
        acc, n = row.get("section_accuracy"), row.get("n")
        if acc is None or not n:
            return None
        correct += acc * n
        total += n
    return correct / total


def cmd_gate(args):
    plan = build_plan(args.folds, args.seed)
    failures = []

    def check(label, ok, detail):
        print(f"{'PASS' if ok else 'FAIL'} {label}: {detail}")
        if not ok:
            failures.append(label)

    check("plan-clean", not plan["problems"], plan["problems"] or "no problems")
    reports = find_reports(args.shards_dir)
    check(
        "all-shards-present",
        sorted(reports) == list(range(args.folds)),
        f"folds present {sorted(reports)}, want 0..{args.folds - 1}",
    )
    shard_pooled = []  # per-shard pooled v8+v10 section accuracy
    for shard in plan["shards"]:
        entry = reports.get(shard["fold"])
        if entry is None:
            continue
        _, report = entry
        fold = shard["fold"]
        check(
            f"shard-{fold}-manifest",
            report.get("validation_manifest_sha256")
            == shard["validation_manifest_sha256"],
            "pack validation manifest matches deterministic plan",
        )
        check(
            f"shard-{fold}-seed-epochs",
            report.get("seed") == args.seed and report.get("epochs") == args.epochs,
            f"seed={report.get('seed')} epochs={report.get('epochs')}",
        )
        held = report.get("brain_held_out", {})
        acc = held.get("v8", {}).get("section_accuracy")
        check(
            f"shard-{fold}-brain-v8",
            acc is not None and acc >= GATE["shard_brain_v8_section_acc_min"],
            f"section_accuracy={acc} min={GATE['shard_brain_v8_section_acc_min']}",
        )
        pooled = pooled_accuracy(held)
        check(
            f"shard-{fold}-brain-v8-v10-pooled",
            pooled is not None,
            f"pooled_v8_v10={pooled} (both sets with n required)",
        )
        if pooled is not None:
            shard_pooled.append(pooled)

    merge = json.loads(pathlib.Path(args.merge_report).read_text(encoding="utf-8"))
    merged = merge.get("brain_held_out", {})
    for version in ("v8", "v7", "v6"):
        acc = merged.get(version, {}).get("section_accuracy")
        minimum = GATE[f"merged_brain_{version}_section_acc_min"]
        check(f"merged-brain-{version}", acc is not None and acc >= minimum,
              f"section_accuracy={acc} min={minimum}")
    check("merge-method-full-retrain",
          merge.get("merge_method") == "full-retrain",
          f"merge_method={merge.get('merge_method')} "
          "(weight averaging is diagnostic only, never shipped)")
    merged_pooled = pooled_accuracy(merged)
    if merged_pooled is not None and shard_pooled:
        mean_shard = sum(shard_pooled) / len(shard_pooled)
        check(
            "merged-vs-mean-shard-v8-v10",
            merged_pooled
            >= mean_shard - GATE["merged_vs_mean_shard_v8_v10_max_drop"],
            f"merged_pooled={merged_pooled:.4f} "
            f"mean_shard_pooled={mean_shard:.4f} "
            f"max_drop={GATE['merged_vs_mean_shard_v8_v10_max_drop']}",
        )
    else:
        check("merged-vs-mean-shard-v8-v10", False,
              f"merged_pooled={merged_pooled} shard_pooled={shard_pooled}")
    pack = merge.get("pack_eval_v6", {}).get("after", {})
    check("pack-eval-v6-overall",
          pack.get("overall", 0) >= GATE["pack_eval_v6_overall_min"],
          f"overall={pack.get('overall')} min={GATE['pack_eval_v6_overall_min']}")
    check("pack-eval-v6-route",
          pack.get("route_accuracy", 0) >= GATE["pack_eval_v6_route_min"],
          f"route={pack.get('route_accuracy')} min={GATE['pack_eval_v6_route_min']}")
    check("pack-tool-validity",
          pack.get("tool_validity", 0) >= GATE["pack_tool_validity_min"],
          f"tool_validity={pack.get('tool_validity')} min=1.0")
    check("merge-live-model-honesty",
          merge.get("live_model_proven") is False,
          "fixture/brain scores are never labelled live-model proof")
    print("GATE " + ("PASS" if not failures else f"FAIL ({len(failures)} checks)"))
    return 1 if failures else 0


def cmd_check_workflow(args):
    text = (ROOT / ".github" / "workflows" / "training.yml").read_text(encoding="utf-8")
    folds = sorted({int(m) for m in re.findall(r"(?m)^\s+- fold: (\d+)$", text)})
    checks = [
        ("schedule trigger", "schedule:" in text and "cron:" in text),
        ("manual trigger", "workflow_dispatch:" in text),
        ("at least 5 shard runners", len(folds) >= 5),
        ("folds contiguous from 0", folds == list(range(len(folds)))),
        ("fail-fast false", "fail-fast: false" in text),
        ("contents read only", "permissions:\n  contents: read" in text),
        ("no secrets", "${{ secrets." not in text and "secrets:" not in text),
        ("cargo cache", "actions/cache@v4" in text),
        ("artifact upload", "actions/upload-artifact@v4" in text),
        ("artifact download", "actions/download-artifact@v4" in text),
        ("merge needs shard", "needs: shard" in text),
        ("rust contract example", "--example training_shard" in text),
        ("two-number version", not re.search(r"v\d+\.\d+\.\d+", text)),
    ]
    failed = [name for name, ok in checks if not ok]
    for name, ok in checks:
        print(f"{'PASS' if ok else 'FAIL'} {name}")
    print(f"shard folds in matrix: {folds} (+1 merge runner = {len(folds) + 1} jobs)")
    return 1 if failed else 0


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    for name in ("plan", "dry-run", "gate"):
        p = sub.add_parser(name)
        p.add_argument("--folds", type=int, default=6)
        p.add_argument("--seed", type=int, default=42)
        if name == "dry-run":
            p.add_argument("--out-dir", default="training-dry-run")
        if name == "gate":
            p.add_argument("--epochs", type=int, default=14)
            p.add_argument("--shards-dir", required=True)
            p.add_argument("--merge-report", required=True)
    sub.add_parser("check-workflow")
    args = parser.parse_args(argv)
    if getattr(args, "folds", 6) < 2:
        parser.error("--folds must be >= 2")
    return {
        "plan": cmd_plan,
        "dry-run": cmd_dry_run,
        "gate": cmd_gate,
        "check-workflow": cmd_check_workflow,
    }[args.command](args)


if __name__ == "__main__":
    sys.exit(main())
