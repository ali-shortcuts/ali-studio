# Aligned research + licence map — wave 16, lane L

Date: 2026-12-22, checked via web search. Local only, v0.1, no
GitHub/push, no code changed in this lane. Extends
`docs/research-wave10/LICENCE-MAP-FA.md`,
`research-wave11/LICENCE-MAP.md`, `research-wave12/LICENCE-MAP.md`,
`research-wave13/ALIGNED-RESEARCH.md`,
`research-wave15/INTEGRATION-INVENTORY.md` and
`video-research-wave11/` — projects already mapped there (LiteLLM,
Bifrost, DBOS, CrewAI, changedetection.io, GDELT, nuclei, SARIF,
MediaInfo/QCTools, Inspect AI, Miniflux, Uptime Kuma, GPTCache,
A2A, OpenTelemetry, Langfuse, Agent Skills, OTIO, MLT, Remotion,
whisper.cpp, Kokoro, Piper…) are **not repeated**. This edition
covers only the **remaining engine/connectable surfaces** named
in the wave-15 inventory: MCP client/transport/auth, native
codecs, weights-backed speech, storage, alert channels, licence
audit, and the gateway/news protocol surfaces still missing.
Rule unchanged: **pattern yes, code no**; clean-room native Rust
reimplementation, engines labelled, subprocess-only for external
binaries. Not legal advice; re-check licences (and patents,
where flagged) before any public release.

Verdicts: ✅ pattern free (MIT/Apache/BSD/public domain) ·
⚠️ idea only (GPL/AGPL/source-available/BSL/SSPL — no code, no
derivative, no linking) · 🔌 separate subprocess of a
user-installed binary only · 🧩 dependency candidate (permissive
crate; adoption still needs the cargo licence audit + owner
decision, and a dependency is never claimed as native work).

Counting rule for every item below: it enters
`parity/CAPABILITY-2X.md` only when wired into a reachable path
**and** proven at a named live tier (L0/L1/L2). A pattern in this
file counts for nothing by itself.

## 1. MCP — downstream client, Streamable HTTP, OAuth

Current state (wave-15 inventory §1): unified stdio server +
studio stdio/loopback-HTTP server; no downstream MCP client, no
Streamable HTTP on unified, elicitation builders not wired, no
OAuth. This is the largest connectable-surface gap: without a
client role, external MCP servers cannot become gateway/skills
tools, and without Streamable HTTP the unified server cannot be
reached by remote MCP clients.

| Project/spec | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| rmcp (official Rust MCP SDK) | Apache-2.0 for new contributions, MIT retained for pre-transition contributions (read the LICENSE file; SPDX tag is NOASSERTION) | 🧩/✅ | Feature-gated client+server in one crate; stdio, child-process and Streamable HTTP transports; OAuth 2.1 client with PKCE, resource binding, protected-resource metadata, dynamic registration, token refresh. Two adoption shapes: (a) pattern only — implement Streamable HTTP + client lifecycle natively to spec, matching our hand-rolled JSON-RPC; (b) dependency — only after licence audit, exact-version pin (SDK has shipped rapid major versions), and an honesty note that MCP transport becomes library work, not native. No server-side auth middleware is documented upstream — that part stays ours either way |
| Supergateway | Claimed MIT, but at least one registry review found **no licence file in repo** — verify before any reliance | ✅ pattern, ⚠️ licence unverified | Bidirectional transport bridging as a CLI shape: stdio→Streamable HTTP/SSE/WebSocket and remote→stdio, several servers on one URL, health endpoint, CORS flags. Native shape: `unified mcp bridge` subcommand reusing our server core; never bundle the Node tool |
| mcp-proxy (sparfenyuk) | MIT | ✅ | Named-servers config file (several backends, one process, per-backend endpoints) — pattern for a downstream-server registry with per-server tool filtering and consent, feeding the gateway MCP role (Bifrost pattern, wave 13) |
| MCP authorization spec (OAuth 2.1 resource server) | Spec, implement-to-spec | ✅ | Protected-resource metadata document, `WWW-Authenticate` challenge, scope step-up on 403, audience/resource binding. Native: bearer-token mode stays for loopback; OAuth mode only for non-loopback binds, fail-closed default |

Roadmap slice: (1) Streamable HTTP server transport on unified
(session id, SSE framing for server→client, resumability
optional) proven L1 against a real MCP client; (2) downstream
client (stdio child-process first, then Streamable HTTP) with
per-server consent + tool allowlist, proven L1 against a local
test server; (3) elicitation wired through the HTTP transport
(pending-request correlation the sync stdio loop lacks);
(4) OAuth resource-server mode. Each step is one connectable
capability; none moves a 2x ratio alone, but (2) is what makes
external tools countable as skills/gateway breadth honestly.

## 2. Native codecs — closing engine rows without lying

Current state: engines table 13 native / 8 FFmpeg / 1
Blender-unproven; JPEG/WebP decode, compressed audio, caption
burn-in, transcode stay engine-driven. The honest options per
row are: native slice, permissive dependency labelled as such,
or permanent engine label. Patent position is separate from
copyright licence and is flagged where it binds.

| Project/format | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| zune-jpeg / jpeg-decoder / jpeg-encoder | MIT OR Apache-2.0 (zune also Zlib) | 🧩 | Baseline+progressive JPEG decode/encode as a labelled dependency, or pattern for a native baseline decoder slice (DCT/Huffman are spec maths). Either way the engines row flips from "engine-driven" to "dependency" or "native" — never silently |
| image-webp | MIT OR Apache-2.0 | 🧩 | Lossy+lossless WebP decode, lossless encode. No permissive pure-Rust lossy WebP encoder is known — lossy encode stays FFmpeg-engine or is dropped, stated plainly |
| rav1e / ravif (AV1/AVIF) | BSD-2-Clause / BSD-3-Clause; AV1 royalty-free under the AOM patent licence | 🧩/✅ | Native-ecosystem AV1 encode path that avoids the H.264 patent pool entirely; slow without asm — position as quality/offline preset, not realtime. AVIF stills via ravif shape |
| OpenH264 | BSD-2-Clause source; **patent grant covers only Cisco-built binaries, not self-compiled source**; H.264 pool royalty-free only under the annual unit threshold | 🔌/⚠️ | Never bundle a self-built encoder claiming Cisco's umbrella. H.264 encode stays: user-installed FFmpeg subprocess (current, labelled), or OS hardware encoder (VAAPI/NVENC/QSV/Media Foundation) probed at runtime. Revisit after pool expiry horizon; not legal advice |
| x264 / x265 | GPL-2.0-or-later (+ patent pools; HEVC pools fragmented, no sunset) | 🔌 only | Subprocess of user-installed FFmpeg only; never link, never bundle, never require. HEVC encode is not a roadmap item |
| libvpx (VP8/VP9) | BSD, royalty-free patent grant | 🔌 | Acceptable engine row inside user FFmpeg; a native VP9 encoder is out of scope |
| Hardware encode probe (VAAPI/NVENC/QSV) | FFmpeg wrappers LGPL; drivers vendor-licensed | ✅ pattern | Extend engine detection: probe `-encoders` for `h264_vaapi/nvenc/qsv`, `av1_*`, test-encode 1 frame, cache verdict in monitor. Capability counted only when the probe passes on that machine (L1), never assumed |

Roadmap slice: JPEG decode first (thumbnails/posters stop
needing FFmpeg), then WebP decode, then hardware-encode probe,
then optional rav1e AVIF/AV1 preset. Caption burn-in (libass
shaping) and transcode remain engine rows by design.

## 3. Weights-backed speech — owner-decision surface

Current state: transcribe/whisperx/kokoro/musetalk shapes are
plan-only; weights not downloaded, owner decision pending;
speech today is flite-via-FFmpeg or labelled tone. Kokoro
(Apache-2.0) and whisper.cpp (MIT) are already mapped
(wave 11); additions below are the runtime/weights discipline,
not new models. **No weights are bundled without an explicit
owner decision on licence + size + language coverage** — fa/ps
coverage is the deciding test, not English benchmarks.

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| sherpa-onnx | Apache-2.0 runtime; ONNX Runtime MIT; **weights per model** | 🔌/🧩 | One offline runtime shape for STT/TTS/VAD/diarization with per-model licence registry (model id, licence, size, languages, attribution string) checked before download; first-use download with checksum, never silent bundling. Subprocess/sidecar shape keeps the main binary weights-free |
| Moonshine | MIT code + MIT streaming/English models; **legacy non-English models non-commercial** | ⚠️ per-model | Streaming STT pattern (word timings while speaking); adopt only MIT-licensed model files, registry must distinguish them from community-licence files |
| Parakeet TDT (NVIDIA) | Apache-2.0 code, **CC-BY-4.0 weights**, European languages | ⚠️ attribution + language fit | Accurate English/EU option only; attribution string in UI/export; does not solve fa/ps, so never the default for Afghan use cases |
| Vosk | Apache-2.0 code; model licences unstated in README | ⚠️ verify per model | Small streaming models shape; licence-registry entry required before any model is offered |
| Speaches | MIT | ✅ pattern | OpenAI-compatible speech server shape (`/v1/audio/transcriptions`, `/v1/audio/speech`) as a gateway surface: speech models become provider-shaped, countable like other gateway surfaces, load-on-demand with honest cold-start labelling |

Roadmap slice: licence-registry + download/consent flow first
(counts as infrastructure, not capability), then one STT and
one TTS model proven L1 on fa/ps samples with word-error/latency
recorded in evidence, then the OpenAI-shaped speech surface.
Lip-sync (MuseTalk-class) stays out until weights licence +
consent-for-likeness policy are decided.

## 4. Storage — from JSON/JSONL files to an embedded store

Current state: JSON/JSONL files everywhere; no SQLite/Redis/
Postgres integration (wave-15 inventory §3). Files are honest
and inspectable; the pressure points are news store growth,
orchestration journal/checkpoint durability (DBOS pattern,
wave 13), and monitor query speed.

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| SQLite via rusqlite | rusqlite MIT; SQLite public domain (bundled amalgamation is C) | 🧩 | Embedded ACID store, WAL mode, FTS5 for news fa/ps search; bundled build is deterministic on Windows. Cost: C code in the binary — labelled dependency, licence-audit entry, never "native Rust" |
| redb | MIT OR Apache-2.0, pure Rust, single-process ACID | 🧩 | Pure-Rust embedded KV for journal/checkpoint/ledger where SQL is not needed; keeps the one-binary/no-C story. Single-maintainer risk noted; small forkable codebase |
| sled | MIT OR Apache-2.0 | ⚠️ maturity | Effectively unmaintained — pattern reference only, do not adopt |
| tantivy | MIT | 🧩 | Lucene-style full-text index if news search outgrows FTS5/sqlite or file scans; only with measured need |

Roadmap slice: journal/checkpoint store first (orchestration
crash-resume proof depends on it), news store second (only with
a migration that preserves OPML/JSONL export), monitor stays
JSONL (append-only evidence file is a feature). Storage is
infrastructure: it unlocks proof, it is not itself breadth.

## 5. Alert channels and observability export

Current state: webhook + ntfy + telegram alert channels;
email/SMTP and OTLP/Sentry export missing (OTLP pattern mapped
wave 12). Scanner watch/alerts and news publish→alert both
depend on this surface.

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| lettre | MIT | 🧩/✅ | SMTP submission client shape: STARTTLS/implicit TLS via rustls, AUTH PLAIN/LOGIN/XOAUTH2, connection pool, Unicode message builder. Native alternative is a minimal SMTP client over existing rustls stack (EHLO/STARTTLS/AUTH/DATA) — small enough to stay native; lettre is the behaviour reference either way. Credentials from env/secret store, never logged, never in config files |
| Apprise | BSD-2-Clause | ✅ pattern | One notification URL scheme per service (`mailto://`, `tgram://`, `ntfy://`…) with tags/routing — pattern for unifying our three channels + email behind one alert-rule surface; implement the URL grammar natively for the services we actually support, never claim Apprise's catalogue |
| ntfy (server) | Apache-2.0/GPL dual (verify per component) | 🔌 | Already a channel; self-hosted server stays user-installed, we ship only the publish client |

Roadmap slice: email channel (native SMTP or lettre, decided
by audit) + alert-rule shape (for-duration, severity, dedupe
window — Prometheus pattern, wave 12) proven L1 against a local
SMTP sink and L2 only with Ali's real mailbox/relay.

## 6. Gateway and news protocol surfaces still missing

| Surface/spec | Licence/terms | Verdict | Clean-room native pattern |
|---|---|---|---|
| Gemini-shaped gateway surface (`generateContent` / `streamGenerateContent`) | Google API terms for the service; shape implementable from public docs | ✅ implement to spec | The +1 inbound protocol that takes gateway 3→4 surfaces (2.0x nominal in protocol unit — still needs L2 real-key proof before any peer claim). Translation both ways incl. function calling, inline data, safety settings pass-through labelled |
| WebSub (W3C Recommendation) | W3C spec, implement to spec | ✅ | Subscriber role only: discover hub/topic via Link headers, subscribe with secret, verify intent challenge (text/plain + nosniff, 404 for unknown), HMAC-verify distributions, lease renewal. Cuts news latency for hub-enabled feeds toward the publish→alert <5 min gate; polling remains the fallback. Callback must be network-reachable — on a home machine this is opt-in via the existing server bind, SSRF guard applies to hub URLs |
| Fever / Google Reader API compatibility | De-facto specs (Miniflux pattern, wave 11) | ✅ | Reader-client surface for news: existing mobile feed readers become our client instead of building an Android app first. Counts as one connectable surface when proven against a real reader app (L2) |

## 7. Licence audit and distribution hygiene

Current state: no cargo-licence audit output in repo; transitive
licences not evidenced (wave-15 inventory §10). This blocks any
distribution claim and every 🧩 adoption above.

| Tool | Licence | Verdict | Use |
|---|---|---|---|
| cargo-deny | MIT OR Apache-2.0 | ✅ tool, not a dependency | `deny.toml` allowlist (MIT/Apache/BSD/ISC/Zlib/Unicode/CDLA-Permissive for webpki-roots data…), bans GPL/AGPL/source-available in the linked graph, RustSec advisories, source restrictions. Gate in CI/local verify before packaging |
| cargo-about | MIT OR Apache-2.0 | ✅ tool | Generates third-party notices (licence texts + NOTICE files) shipped inside Linux/Windows packages; notices must travel with the binary |
| SBOM (CycloneDX/SPDX generators) | Various permissive | ✅ | Machine-readable component list per package; counts as distribution evidence, not capability |

Roadmap slice: deny.toml + about.toml + generated notices in
both packages, verified by the existing verify-release step.
Until this lands, every 🧩 item in this file stays a candidate.

## 8. Prioritised adoption list for wave 17+

Ordered by (2x-gate value × sections unlocked) ÷ risk, matching
`parity/CAPABILITY-2X.md` §3. P0 is proof on Ali's
machine/accounts — no pattern substitutes for it.

**P0 — close honesty gaps first (no new pattern needed)**
1. Website guest/login proof 8/8 in the one browser; telegram
   real-bot proof; real Windows install/run/uninstall; gateway
   real provider key; B-0 denominators.

**P1 — connectable surfaces that unlock counted breadth**
2. MCP downstream client + Streamable HTTP (§1) — external
   tools become honest skills/gateway breadth; elicitation wired.
3. Gemini-shaped gateway surface (§6) + website-as-provider
   conversion (after P0.1) — gateway protocol unit 3→4.
4. Licence audit gate (§7) — unblocks every dependency decision
   and any distribution.
5. Journal/checkpoint embedded store (§4, redb-shaped) —
   orchestration crash-resume fault-injection proof.
6. Email alert channel + alert rules (§5) — scanner watch and
   news publish→alert become live links.

**P2 — engine-row conversion and depth with proof attached**
7. Native/dependency JPEG + WebP decode, hardware-encode probe
   (§2); AV1/AVIF preset only if render times prove acceptable.
8. Speech licence registry + one fa/ps-proven STT/TTS pair +
   OpenAI-shaped speech surface (§3), owner decision first.
9. WebSub subscriber + Fever/Reader compatibility (§6) for
   news latency and a real reader client.
10. Scanner 86→≥120 checks under live-matrix discipline +
    SARIF (wave 13); media recipes run 6→≥25.

**Explicitly not adopted**: self-built OpenH264 claiming
Cisco's patent umbrella, x264/x265 linking or bundling, HEVC
encode, sled, Moonshine community-licence weights, any weights
bundling without owner decision, Supergateway code (licence
file unverified), captcha/verification bypass, fake accounts,
second browser, spam/fake-reporting, offensive scanning,
community scanner templates, embedding an external model as
the agent brain.
