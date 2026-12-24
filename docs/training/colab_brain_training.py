#!/usr/bin/env python3
"""Colab-ready launcher for wave-19 wide brain training.

Orchestration glue only: the training compute is pure Rust
(agent-brain / agent-training). No external model or dataset is
downloaded; the only network use is cloning the project repo if
REPO_URL is set by the user, and installing the Rust toolchain
if cargo is missing.

Usage in Colab:
    !python colab_brain_training.py --repo https://github.com/OWNER/REPO.git
or, with the project already present:
    !python colab_brain_training.py --project /content/unified-rust

Outputs: plan.json, shard dirs, merged.weights, merge-report.json
under --out (default ./training-out). Measured locally the full
train is ~15 s on CPU; Colab GPU is not needed at 405,098 params.
"""

import argparse
import pathlib
import shutil
import subprocess
import sys


def run(cmd, cwd=None):
    print("+", " ".join(cmd), flush=True)
    subprocess.run(cmd, cwd=cwd, check=True)


def ensure_cargo():
    if shutil.which("cargo"):
        return
    home_cargo = pathlib.Path.home() / ".cargo" / "bin" / "cargo"
    if home_cargo.exists():
        return
    run(["bash", "-c",
         "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs "
         "| sh -s -- -y --profile minimal"])


def cargo_env():
    import os
    env = dict(os.environ)
    env["PATH"] = str(pathlib.Path.home() / ".cargo" / "bin") + ":" + env["PATH"]
    env["CARGO_BUILD_JOBS"] = "2"
    return env


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--repo", help="git URL to clone (user-supplied)")
    ap.add_argument("--project", default=".",
                    help="path to unified-rust checkout")
    ap.add_argument("--folds", type=int, default=6)
    ap.add_argument("--seed", type=int, default=42)
    ap.add_argument("--epochs", type=int, default=14)
    ap.add_argument("--out", default="training-out")
    args = ap.parse_args()

    project = pathlib.Path(args.project).resolve()
    if args.repo:
        if not (project / "Cargo.toml").exists():
            run(["git", "clone", "--depth", "1", args.repo, str(project)])
    if not (project / "crates" / "agent-brain").exists():
        print("error: --project does not look like unified-rust",
              file=sys.stderr)
        return 2

    ensure_cargo()
    env = cargo_env()
    out = pathlib.Path(args.out).resolve()
    out.mkdir(parents=True, exist_ok=True)

    def shard_cmd(*extra):
        cmd = ["cargo", "run", "--release", "--locked", "-j2",
               "-p", "agent-training", "--example", "training_shard",
               "--", *extra]
        print("+", " ".join(cmd), flush=True)
        subprocess.run(cmd, cwd=project, env=env, check=True)

    shard_cmd("plan", "--folds", str(args.folds), "--seed",
              str(args.seed), "--out", str(out / "plan.json"))
    for fold in range(args.folds):
        shard_cmd("shard", "--fold", str(fold), "--folds",
                  str(args.folds), "--seed", str(args.seed),
                  "--epochs", str(args.epochs),
                  "--out-dir", str(out / f"shard-{fold}"))
    shard_cmd("merge", "--inputs", str(out), "--folds",
              str(args.folds), "--seed", str(args.seed),
              "--epochs", str(args.epochs),
              "--out-dir", str(out / "merged"))
    print(f"done: {out / 'merged' / 'merged.weights'}")
    print(f"report: {out / 'merged' / 'merge-report.json'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
