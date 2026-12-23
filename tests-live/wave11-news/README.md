# Wave 11 news live proof

Local adversarial fixture feed server (in-process, 127.0.0.1) driving
the real tracked-ingest pipeline: fa RSS with relative links, JSON
Feed, gzip content-encoding, flaky 503 + Retry-After retry, empty
feed, malformed body, redirect loop, huge payload over the size cap,
truncated Content-Length body, SSRF alternate IP spellings, OPML
import with a blocked localhost feed + export round-trip, phrase /
exclusion search, and editorial embargo + audit history.

Also runs a labeled fa/ps/en clustering corpus (same-story vs
different-story pairs) through body SimHash, cross-language anchors,
and title near-duplicate gates, reporting precision/recall.

Run: `sh run.sh` — prints one JSON evidence object, exit 1 on failure.
