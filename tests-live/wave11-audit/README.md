# Wave 11 audit probes (lane 14)

`probe_http_gates.py` — raw-HTTP probe of the loopback Host/Origin gate,
admin-token auth, path-traversal/encoding attempts, framing caps and
monitor secret hygiene. Spawns the built binary on a scratch port with a
scratch data dir and kills it afterwards; read-only against the repo.

    python3 tests-live/wave11-audit/probe_http_gates.py [path-to-unified]

Findings and interpretation: `docs/audit-wave11.md`.
