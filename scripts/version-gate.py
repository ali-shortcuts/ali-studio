#!/usr/bin/env python3
"""Two-number user-visible version gate for unified v0.1.

Owner rule: every user-visible version is exactly two numbers (v0.1,
0.1) -- never three (v0.1.0, 0.1.0). The packaging greps only see
v-prefixed forms in staged text; this gate also catches bare version
fields that ship or are displayed, notably:
  - companion/manifest.json "version" (browser extension version)
  - "plugin_version" values in the plugin manifest code/example
    (crates/ali-studio/src/plugins.rs), shown in the plugin list
  - installer/packaging VERSION= assignments
Internal tooling versions (Cargo.toml package version, dependency
tables) are not user-visible and are out of scope.
Exit: 0 clean, 1 findings, 2 usage/IO error.
"""

import json
import os
import re
import sys

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
TWO = re.compile(r"^v?[0-9]+\.[0-9]+$")
findings = 0


def report(where, detail):
    global findings
    findings += 1
    print("FAIL %s: %s" % (where, detail))


def check_value(where, value):
    if not TWO.match(value.strip()):
        report(where, "version %r is not exactly two numbers" % value)


def main():
    # Companion extension version.
    manifest = os.path.join(REPO, "companion", "manifest.json")
    try:
        with open(manifest, encoding="utf-8") as fh:
            doc = json.load(fh)
        check_value("companion/manifest.json version", str(doc.get("version", "")))
        if "version_name" in doc:
            check_value("companion/manifest.json version_name",
                        str(doc["version_name"]))
    except (OSError, ValueError) as exc:
        print("version-gate: cannot read companion/manifest.json: %s" % exc,
              file=sys.stderr)
        return 2

    # plugin_version literals anywhere in shipped Rust sources (the
    # example manifest and any bundled plugin), plus doc examples.
    pat = re.compile(r'plugin_version"\s*:\s*"([^"]+)"'
                     r'|plugin_version:\s*"([^"]+)"\.to_string\(\)')
    crates = os.path.join(REPO, "crates")
    for dirpath, dirnames, filenames in os.walk(crates):
        dirnames[:] = [d for d in dirnames if d != "target"]
        for name in sorted(filenames):
            if not name.endswith(".rs"):
                continue
            path = os.path.join(dirpath, name)
            try:
                with open(path, encoding="utf-8", errors="replace") as fh:
                    for lineno, line in enumerate(fh, 1):
                        for m in pat.finditer(line):
                            value = m.group(1) or m.group(2)
                            check_value(
                                "%s:%d plugin_version"
                                % (os.path.relpath(path, REPO), lineno), value)
            except OSError as exc:
                print("version-gate: %s" % exc, file=sys.stderr)
                return 2

    # Installer/packaging VERSION assignments must agree on v0.1.
    for rel in ("installer/install.sh", "installer/uninstall.sh",
                "installer/package-linux.sh", "packaging/rebuild-dist.sh",
                "packaging/audit-install.sh", "packaging/verify-strict.sh"):
        path = os.path.join(REPO, rel)
        if not os.path.isfile(path):
            report(rel, "missing")
            continue
        with open(path, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                m = re.match(r'VERSION="([^"]+)"', line)
                if m:
                    check_value("%s VERSION" % rel, m.group(1))
                    break

    if findings:
        print("version-gate: FAIL %d finding(s); user-visible versions "
              "must be exactly two numbers" % findings)
        return 1
    print("version-gate: PASS all user-visible versions are two numbers")
    return 0


if __name__ == "__main__":
    sys.exit(main())
