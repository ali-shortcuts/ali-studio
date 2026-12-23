#!/usr/bin/env python3
"""Wave 11 website-models fixture check.

One-browser rule: this script NEVER launches a browser. It only
probes whether a CDP endpoint is already reachable on loopback
(read-only GET /json/version). If none is, proof stays at fixture
level and is labelled as such; if one is, it reports that a live
guest Gemma agent-loop proof is possible for the parent lane to
arrange (this script still types nothing and signs into nothing).
"""
import json
import socket
import sys


def probe(port: int) -> bool:
    try:
        with socket.create_connection(("127.0.0.1", port), timeout=1.5) as sock:
            sock.sendall(b"GET /json/version HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            data = sock.recv(4096).decode("utf-8", "replace")
        return "200" in data.splitlines()[0] and "Browser" in data
    except OSError:
        return False


def main() -> int:
    reachable = [p for p in (9222, 9223) if probe(p)]
    report = {
        "cdp_reachable_ports": reachable,
        "proof_level": "live-possible" if reachable else "fixture-only",
        "browser_launched": False,
        "note": (
            "A CDP browser is already open; live guest proof must reuse "
            "that one browser, one tab per site, session preserved."
            if reachable
            else "No CDP browser already reachable; no browser was launched. "
            "Wave 11 website proof is fixture-level only."
        ),
    }
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
