# Wave 11 website-models fixture harness

Fixture-level adversarial proof for the website (MaxRouter-role)
agent brain: exactly-once dispatch/result, unknown-result blocking,
follow-up continuity, selector-drift depth, clean model names,
quota/login/verification gates before typing, and stale-tab
recovery in the same browser.

One-browser rule: nothing here launches a browser. `check.py` only
probes whether a CDP endpoint is already reachable on loopback
(read-only). With none reachable, proof is fixture-only and labelled
as such. With one reachable, live guest proof must reuse that one
browser, one tab per site, session preserved; login sites stay
fail-closed and verification is never bypassed.

Run: `./run.sh` (cargo wave11 tests + CDP probe + English audit).
