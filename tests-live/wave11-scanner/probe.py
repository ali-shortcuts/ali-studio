#!/usr/bin/env python3
"""Wave-11 scanner parity probe (loopback/fixtures only).

No external network and no third-party scanning: this harness only
  1. accounts the check catalog in crates/scanner/src/catalog.rs
     (count + per-category counts, unique ids, English-only titles),
  2. runs the scanner crate's wave11 Rust tests, which exercise the
     new collectors against hand-built fixtures and 127.0.0.1 servers
     (silent/malformed/huge-header/banner-mismatch cases included),
  3. checks docs/scanner-wave11.md states the same catalog counts.

Tiers match tests-live/README.md: PASS / FAIL (exit 1) / GAP.
Python 3 standard library only. It builds only the scanner package
with CARGO_BUILD_JOBS=2; if another lane has the workspace mid-edit
and the build fails, that is reported as FAIL with the compiler tail,
never as a pass against a stale binary.
"""
import argparse, json, os, re, shutil, subprocess, sys

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
CATALOG = os.path.join(ROOT, "crates", "scanner", "src", "catalog.rs")
DOC = os.path.join(ROOT, "docs", "scanner-wave11.md")
RESULTS = []

EXPECTED_TOTAL = 78
EXPECTED_BY_CATEGORY = {
    "Headers": 21, "Tls": 22, "Dns": 15,
    "Ports": 8, "Cookies": 8, "Watch": 4,
}


def record(tier, name, detail=""):
    RESULTS.append({"tier": tier, "name": name, "detail": str(detail)[:500]})
    print(f"{tier:4} {name}" + (f" — {detail}" if detail else ""))


def check(name, ok, detail=""):
    record("PASS" if ok else "FAIL", name, detail)
    return ok


def catalog_accounting():
    src = open(CATALOG, encoding="utf-8").read()
    entries = re.findall(r'check!\("([^"]+)",\s*C::(\w+),', src)
    ids = [i for i, _ in entries]
    check("catalog total is 78 (was 62 in wave 10)",
          len(ids) == EXPECTED_TOTAL, f"found {len(ids)}")
    check("catalog ids unique", len(set(ids)) == len(ids),
          f"{len(ids) - len(set(ids))} duplicates")
    by_cat = {}
    for _, cat in entries:
        by_cat[cat] = by_cat.get(cat, 0) + 1
    check("catalog categories are the expected 6 with wave-11 counts",
          by_cat == EXPECTED_BY_CATEGORY, f"found {by_cat}")
    titles = re.findall(r'check!\("[^"]+",\s*C::\w+,\s*S::\w+,\s*[\d.]+,\s*"([^"]+)"', src)
    check("every catalog title parsed", len(titles) == len(ids),
          f"{len(titles)} titles for {len(ids)} checks")
    check("catalog titles English-only (ASCII)",
          all(t.isascii() for t in titles))
    for new_id in [
        "headers.csp-incomplete-directives", "headers.cache-control-sensitive",
        "headers.content-type-missing", "tls.no-san", "tls.weak-key",
        "tls.eku-not-serverauth", "tls.chain-cert-expired",
        "dns.reserved-address", "dns.spf-lookup-limit", "dns.dmarc-multiple",
        "dns.dmarc-partial", "ports.database-open", "ports.remote-access-open",
        "ports.banner-mismatch", "cookies.samesite-invalid",
        "cookies.duplicate-name",
    ]:
        check(f"wave-11 check present: {new_id}", new_id in ids)


def doc_accounting():
    if not os.path.exists(DOC):
        record("FAIL", "docs/scanner-wave11.md exists", "missing")
        return
    doc = open(DOC, encoding="utf-8").read()
    check("doc states 62 -> 78 checks", "62" in doc and "78" in doc)
    check("doc is English-only (ASCII)", doc.isascii())
    check("doc names unproven scope", "Unproven" in doc)


def rust_wave11_tests():
    cargo = shutil.which("cargo") or os.path.expanduser("~/.cargo/bin/cargo")
    if not os.path.exists(cargo):
        record("GAP", "cargo available for wave11 Rust tests", "cargo not found")
        return
    # Private target dir: avoids the workspace cargo lock queue and
    # the small /tmp tmpfs; safe to delete, recreated on each run.
    target = os.path.join(os.path.dirname(__file__), ".target")
    env = dict(os.environ, CARGO_BUILD_JOBS="2", CARGO_TARGET_DIR=target)
    env["PATH"] = os.path.dirname(cargo) + os.pathsep + env.get("PATH", "")
    try:
        r = subprocess.run(
            [cargo, "test", "-p", "unified-scanner", "--offline", "wave11"],
            cwd=ROOT, env=env, capture_output=True, text=True, timeout=900,
        )
    except subprocess.TimeoutExpired:
        record("FAIL", "wave11 Rust tests finish", "timed out after 900s")
        return
    out = r.stdout + r.stderr
    passed = sum(int(n) for n in re.findall(r"(\d+) passed", out))
    failed = sum(int(n) for n in re.findall(r"(\d+) failed", out))
    check("wave11 Rust tests pass (fixtures + 127.0.0.1 only)",
          r.returncode == 0 and failed == 0 and passed > 0,
          f"{passed} passed, {failed} failed, exit {r.returncode}")
    if r.returncode != 0:
        print("\n".join(out.splitlines()[-25:]))


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--strict", action="store_true",
                    help="GAPs also fail the exit code")
    ap.add_argument("--no-build", action="store_true",
                    help="skip the cargo test run (accounting only)")
    args = ap.parse_args()

    catalog_accounting()
    doc_accounting()
    if args.no_build:
        record("GAP", "wave11 Rust tests", "skipped by --no-build")
    else:
        rust_wave11_tests()

    fails = [r for r in RESULTS if r["tier"] == "FAIL"]
    gaps = [r for r in RESULTS if r["tier"] == "GAP"]
    summary = {
        "wave": 11, "lane": "scanner",
        "catalog_before": 62, "catalog_after": EXPECTED_TOTAL,
        "categories": EXPECTED_BY_CATEGORY,
        "pass": len([r for r in RESULTS if r["tier"] == "PASS"]),
        "fail": len(fails), "gap": len(gaps), "results": RESULTS,
    }
    out_path = os.path.join(os.path.dirname(__file__), "results.json")
    with open(out_path, "w", encoding="utf-8") as fh:
        json.dump(summary, fh, indent=2)
    print(f"\n{summary['pass']} PASS, {len(fails)} FAIL, {len(gaps)} GAP "
          f"-> {out_path}")
    return 1 if fails or (args.strict and gaps) else 0


if __name__ == "__main__":
    sys.exit(main())
