#!/usr/bin/env python3
"""unified v0.1 - deterministic CycloneDX SBOM from Cargo.lock.

Usage:
  python3 release/make-sbom.py [--lock PATH] [--out PATH]

Default output: dist/unified-v0.1-sbom.cdx.json next to this script's
parent directory. The SBOM lists every package pinned in Cargo.lock
(name, exact version, crates.io SHA-256 checksum when present, purl,
and the dependency graph). Output is deterministic: sorted, no
timestamp, no random serial number, so identical lockfiles produce
byte-identical SBOMs and its hash can live in SHA256SUMS.txt.

The user-visible product version is exactly two numbers (v0.1).
Workspace crates carry the internal tooling version 0.1.0 in
Cargo.lock; they are reported here as 0.1 so no three-number form of
the product version is ever surfaced. Third-party dependency versions
are reported exactly as pinned - that is their version, not ours.

Exit status: 0 = written, 1 = generation failure, 2 = usage error.
"""

import hashlib
import json
import os
import re
import sys

VERSION = "v0.1"
SCRIPT_DIR = os.path.dirname(os.path.abspath(__file__))
REPO_DIR = os.path.dirname(SCRIPT_DIR)
DEFAULT_LOCK = os.path.join(REPO_DIR, "Cargo.lock")
DEFAULT_OUT = os.path.join(REPO_DIR, "dist", "unified-%s-sbom.cdx.json" % VERSION)


def usage():
    print("unified %s SBOM generator" % VERSION)
    print("Usage: python3 release/make-sbom.py [--lock PATH] [--out PATH]")
    print("  --lock PATH  Cargo.lock to read (default: %s)" % DEFAULT_LOCK)
    print("  --out PATH   SBOM to write (default: %s)" % DEFAULT_OUT)


def parse_lock(text):
    """Minimal Cargo.lock parser: [[package]] blocks with name, version,
    optional source/checksum, and an optional dependencies array."""
    packages = []
    for block in re.split(r"(?m)^\[\[package\]\]\s*$", text)[1:]:
        pkg = {"dependencies": []}
        for key in ("name", "version", "source", "checksum"):
            m = re.search(r'(?m)^%s = "([^"]*)"' % key, block)
            if m:
                pkg[key] = m.group(1)
        m = re.search(r"(?ms)^dependencies = \[(.*?)^\]", block)
        if m:
            pkg["dependencies"] = re.findall(r'"([^"]+)"', m.group(1))
        if "name" not in pkg or "version" not in pkg:
            raise ValueError("Cargo.lock package block without name/version")
        packages.append(pkg)
    if not packages:
        raise ValueError("no [[package]] entries found in Cargo.lock")
    return packages


def display_version(pkg):
    # Workspace crates (no registry source) carry the internal 0.1.0;
    # surface the two-number product version instead.
    if "source" not in pkg and pkg["version"].endswith(".0"):
        return pkg["version"][:-2]
    return pkg["version"]


def bom_ref(pkg):
    return "pkg:cargo/%s@%s" % (pkg["name"], display_version(pkg))


def resolve_dependency(dep, by_name_version, by_name):
    """A lock dependency string is "name", "name version", or
    "name version (source)". Resolve it to the pinned package."""
    parts = dep.split()
    name = parts[0]
    if len(parts) >= 2 and (name, parts[1]) in by_name_version:
        return by_name_version[(name, parts[1])]
    candidates = by_name.get(name, [])
    if len(candidates) == 1:
        return candidates[0]
    return None


def build_sbom(packages):
    by_name_version = {(p["name"], p["version"]): p for p in packages}
    by_name = {}
    for p in packages:
        by_name.setdefault(p["name"], []).append(p)

    components = []
    for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
        if pkg["name"] == "unified" and "source" not in pkg:
            continue  # the product itself is the metadata component
        comp = {
            "type": "library",
            "bom-ref": bom_ref(pkg),
            "name": pkg["name"],
            "version": display_version(pkg),
            "purl": bom_ref(pkg),
        }
        if pkg.get("checksum"):
            comp["hashes"] = [{"alg": "SHA-256", "content": pkg["checksum"]}]
        if pkg.get("source"):
            comp["properties"] = [{"name": "cargo:source", "value": pkg["source"]}]
        components.append(comp)

    dependencies = []
    for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
        refs = []
        for dep in pkg["dependencies"]:
            target = resolve_dependency(dep, by_name_version, by_name)
            if target is None:
                raise ValueError("unresolved dependency %r of %s" % (dep, pkg["name"]))
            refs.append(bom_ref(target))
        entry = {"ref": bom_ref(pkg)}
        if refs:
            entry["dependsOn"] = sorted(set(refs))
        dependencies.append(entry)

    return {
        "bomFormat": "CycloneDX",
        "specVersion": "1.5",
        "version": 1,
        "metadata": {
            "tools": [{"vendor": "unified", "name": "make-sbom.py", "version": "0.1"}],
            "component": {
                "type": "application",
                "bom-ref": "pkg:cargo/unified@0.1",
                "name": "unified",
                "version": "0.1",
                "purl": "pkg:cargo/unified@0.1",
            },
        },
        "components": components,
        "dependencies": dependencies,
    }


def main(argv):
    lock_path, out_path = DEFAULT_LOCK, DEFAULT_OUT
    i = 0
    while i < len(argv):
        arg = argv[i]
        if arg in ("-h", "--help"):
            usage()
            return 0
        if arg in ("--lock", "--out"):
            if i + 1 >= len(argv):
                print("make-sbom: %s needs a value" % arg, file=sys.stderr)
                return 2
            if arg == "--lock":
                lock_path = argv[i + 1]
            else:
                out_path = argv[i + 1]
            i += 2
            continue
        if arg.startswith("--lock="):
            lock_path = arg[len("--lock="):]
        elif arg.startswith("--out="):
            out_path = arg[len("--out="):]
        else:
            print("make-sbom: unknown argument: %s" % arg, file=sys.stderr)
            usage()
            return 2
        i += 1

    try:
        with open(lock_path, "r", encoding="utf-8") as fh:
            packages = parse_lock(fh.read())
        sbom = build_sbom(packages)
    except (OSError, ValueError) as exc:
        print("make-sbom: FAIL %s" % exc, file=sys.stderr)
        return 1

    data = (json.dumps(sbom, indent=2, sort_keys=False) + "\n").encode("utf-8")
    out_dir = os.path.dirname(os.path.abspath(out_path))
    try:
        os.makedirs(out_dir, exist_ok=True)
        tmp_path = out_path + ".tmp"
        with open(tmp_path, "wb") as fh:
            fh.write(data)
        os.replace(tmp_path, out_path)
    except OSError as exc:
        print("make-sbom: FAIL cannot write %s: %s" % (out_path, exc), file=sys.stderr)
        return 1

    print("make-sbom: wrote %s" % out_path)
    print("make-sbom: %d lock packages, %d components, %d dependency entries"
          % (len(packages), len(sbom["components"]), len(sbom["dependencies"])))
    print("make-sbom: sha256 %s" % hashlib.sha256(data).hexdigest())
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
