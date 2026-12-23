# Aligned research + licence map — wave 13, lane I

Date: 2026-12-22, checked via web search. Extends
`docs/research-wave10/LICENCE-MAP-FA.md`, `research-wave11/LICENCE-MAP.md`,
`research-wave12/LICENCE-MAP.md` and `video-research-wave11/` — projects
already mapped there (LiteLLM, LangGraph, Temporal, Playwright,
browser-use, grammY, Miniflux, Uptime Kuma, GPTCache, promptfoo,
sqlite-vec, A2A, OpenTelemetry, Langfuse, Agent Skills, OTIO, MLT,
Remotion, whisper.cpp, Kokoro…) are **not repeated**. Rule unchanged:
**pattern yes, code no**; clean-room native Rust reimplementation.
Not legal advice; re-check licences before any public release
(acquisitions change them — RSSHub, Langfuse, Arize precedents).

Verdicts: ✅ pattern free (MIT/Apache/BSD) · ⚠️ idea only
(GPL/AGPL/source-available/BSL/SSPL — no code, no derivative, no
linking) · 🔌 separate subprocess of user-installed binary only.

Target gaps (from `CAPABILITY-2X.md`): live proof (telegram 0,
website 1/8, Windows), gateway 4th surface + cache, orchestration
durability/templates, news 0 sources, scanner like-for-like depth,
media recipes/QC, agent eval on real data, monitor taxonomy.

## 1. Gateway — 4th surface, cache, MCP/A2A governance

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| Bifrost (Maxim AI) | Apache-2.0 core; Enterprise adds SSO/RBAC/guardrails/clustering | ✅ core pattern; ⚠️ enterprise features idea only | One process, three roles (LLM + MCP + A2A gateway) is exactly our 4th-surface shape; per-key MCP tool filtering; CEL-style routing rules as data; session affinity; exact+semantic cache split. Implement routing-rule expressions and tool-filtering natively; no Go code |
| Envoy AI Gateway / Agent Router | Apache-2.0 (Agentic AI Foundation) | ✅ | Token-aware quotas (TPM/TPD per team/app/model) distinct from currency budgets; two-tier auth/routing; provider prompt-cache prefix awareness. We are single-binary, not Kubernetes — take quota model, not topology |

Sources: https://theaiengineering.com/articles/bifrost-vs-litellm ·
https://llmopsguide.com/articles/bifrost-ai-gateway ·
https://api7.ai/litellm-vs-envoy-ai-gateway

## 2. Orchestration — durable execution, templates

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| DBOS Transact | MIT library; Conductor/Enterprise Extensions proprietary | ✅ library pattern | **In-process checkpointing**: step memoisation into the app's own store, no orchestrator server — closest fit to one native binary. Native: journal each DAG step result + idempotency key in our existing checkpoint store; crash-resume replays journal, never re-executes side effects |
| Hatchet | MIT (engine + SDKs) | ✅ | Postgres-backed DAGs, per-tenant round-robin fairness, rate limits/priority, durable-task eviction freeing worker slots while waiting on HITL |
| Restate | BSL 1.1 server (Apache-2.0 after 4 yrs), MIT SDKs | ⚠️ idea only | Keyed virtual-object state per session, awakeables for HITL — behaviour from public docs only |
| Inngest | SSPL server (Apache-2.0 after 3 yrs), Apache-2.0 SDKs | ⚠️ idea only | Event-driven step functions; same caution |
| CrewAI | MIT | ✅ | Role/goal/backstory/task crew definition as *data* — template format for growing 9 → 18+ role templates, incl. Afghan use cases; sequential/hierarchical process split |
| AG2 | Apache-2.0 | ✅ | Typed channels (conversation/consulting/discussion/workflow) and speaker-selection patterns (round-robin/manual/handoff) for multi-agent DAG nodes. AutoGen itself is maintenance-mode — do not pattern on it |

Sources: https://prasad.tech/blog/temporal-alternatives/ ·
https://agentscamp.com/guides/comparisons/best-durable-execution-engines-for-ai-agents-2026 ·
https://resources.rework.com/tools/ai-agents/best-open-source-ai-agent-frameworks ·
https://aidtoolstack.com/compare/ag2-vs-crew-ai

## 3. Website — selector drift, change detection

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| changedetection.io | Apache-2.0 (note: separate commercial licence for reselling the software itself) | ✅ pattern | Selector/XPath/JSONPath-scoped change watches with ignore/trigger text rules and diff notifications — native shape for **selector-drift detection**: scheduled read-only probe of each mapped site's composer/banner anchors, diff vs baseline, human-approved remap queue. Never auto-remap, never bypass gates |
| chromiumoxide | MIT OR Apache-2.0 | ✅ pattern / possible dependency after review | Typed CDP domain modules generated from protocol definitions; connect-to-running-instance support fits the one-browser rule. Our CDP layer is hand-rolled; pattern = generated typed commands + event enum, not a rewrite mandate |

Sources: https://github.com/dgtlmoon/changedetection.io ·
https://www.open-source-tools.com/changedetection-io ·
https://docs.rs/crate/chromiumoxide_cdp/latest/source/README.md

## 4. News — sources, health, distribution

| Project/data | Licence/terms | Verdict | Clean-room native pattern |
|---|---|---|---|
| GDELT Project | Datasets free for unlimited use incl. commercial, with citation + link; underlying articles remain publishers' | ✅ data source (metadata only) | Keyless DOC 2.0 API / bulk files as one *bundled source class* for Afghanistan/region coverage (article URLs/titles/tone, not article text); honour ~1 req/5 s, prefer bulk files; ship citation string in UI/export. Solves "0 bundled sources" without scraping publishers |
| Activepieces | MIT core; `ee/` commercial | ✅ core pattern | "Pieces" as small typed trigger/action units doubling as MCP servers — pattern for news→Telegram / news→media distribution actions as countable, human-gated units |
| Windmill / n8n | AGPL-3.0+proprietary parts / Sustainable Use License | ⚠️ idea only | Script-to-flow composition UX only; no code, no embedding |

Sources: https://hyperresearch.ai/guides/gdelt-api ·
https://gdeltcloud.com/gdelt-api ·
https://automationatlas.io/guides/open-source-automation-licences-commercial-use/ ·
https://automationalts.com/compare/n8n-vs-activepieces-vs-windmill/

## 5. Scanner — like-for-like depth, interchange

| Project/spec | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| Nuclei + nuclei-templates | MIT (engine and templates) | ✅ pattern; templates are dual-use — **do not bundle community templates** | Template-as-data check format (id, severity, tags, matchers/extractors), signed-template discipline, tag/severity filtering, request clustering + per-host rate limits. Native: declarative check descriptors for our own defensive catalog (headers/TLS/DNS/email), each with fixture + FP note; own-network/authorized scope enforced in code |
| SARIF 2.1.0 | OASIS Standard, RF on RAND terms | ✅ implement to spec | Scanner/monitor findings export as SARIF (runs → rules → results, fingerprints for cross-run identity) so findings land in GitHub/GitLab code-scanning and CI gates |

Sources: https://github.com/projectdiscovery/docs/blob/HEAD/opensource/nuclei/faq.mdx ·
https://nhimg.org/nuclei-guide ·
https://docs.oasis-open.org/sarif/sarif/v2.1.0/os/sarif-v2.1.0-os.html

## 6. Media — QC depth

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| MediaInfo / MediaConch | BSD-style / BSD-2-Clause (assets CC BY 4.0) | ✅ pattern | Unified technical-metadata model + policy/conformance checking shape for the ≥30 QC checks (codec, loudness, caption presence, safe-zone) |
| QCTools | GPLv3 whole program (BAVC parts BSD-3) | ⚠️ idea only / 🔌 user-installed subprocess | Per-frame statistics graphs and anomaly list-view as QC UX reference from public docs; never bundle/link |

Sources: https://wiki.licenseware.io/wiki/mediaarea-licensing/ ·
https://mediaarea.net/QCTools/License

## 7. Agent brain/eval — real-data gate

| Project | Licence | Verdict | Clean-room native pattern |
|---|---|---|---|
| Inspect AI (UK AISI + Meridian) | MIT | ✅ | Task = dataset + solver/agent + scorer decomposition; per-sample sandboxing; approval policies for tool calls; log viewer shape. Native: our eval harness adopts dataset/solver/scorer records so brain, gateway, scam-flag and news-clustering evals share one ≥200-case release gate (complements promptfoo pattern from wave 11) |

Sources: https://github.com/UKGovernmentBEIS/inspect_ai/ ·
http://dev.to/shubhampalriwala/inspect-ai-vs-deepeval-vs-promptfoo-which-eval-framework-should-you-use-for-agents-2026-57fb

## 8. Prioritised adoption list for wave 14

Ordered by (2x-gate value × sections unlocked) ÷ risk. P0 items are
proof, not patterns — no research substitutes for them.

**P0 — close honesty gaps first (no new pattern needed)**
1. Real Telegram proof (B-1), login-gated website proof (B-2), real
   Windows proof (B-3), B-0 denominators. Until these land, every
   2x claim stays void regardless of breadth added.

**P1 — highest multiplier patterns**
2. **DBOS-style in-process step journal** for orchestration
   crash-resume with zero duplicated side effects (fault-injection
   proven) + CrewAI-style role templates as data (9 → 18).
3. **Bifrost-style 4th gateway surface**: MCP/A2A gateway role with
   per-key tool filtering + exact-match cache with hit-rate reporting
   (semantic cache opt-in only, false-hit measured).
4. **GDELT as first bundled news source class** (metadata + citation,
   bulk-file preferred) + source health scoring; news→Telegram and
   news→media as Activepieces-style typed, human-gated actions.
5. **changedetection-style selector-drift probes** for the 8 website
   mappings (read-only, diff vs baseline, human-approved remap).

**P2 — breadth with proof attached**
6. **Nuclei-style declarative defensive checks** (own catalog only,
   signed descriptors, fixture + FP note each) 81 → 120+, plus
   **SARIF export** for scanner + monitor findings.
7. **Inspect-style dataset/solver/scorer eval gate** ≥200 cases
   across brain/gateway/telegram/news; real run outcomes into gated
   brain learning.
8. **MediaInfo/MediaConch-style QC pack** ≥30 checks; QCTools UX
   idea only. OTIO import (wave-11 backlog) remains the interchange gap.
9. **Hatchet-style fairness/rate-limit queues** where orchestration
   and telegram sender share scheduling; Envoy-style token quotas in
   gateway beside currency budgets.

**Explicitly not adopted**: Restate/Inngest/Windmill/n8n/QCTools code
or embedding (BSL/SSPL/AGPL/source-available/GPL — idea only),
community nuclei templates (dual-use, scope), AutoGen (maintenance
mode), any captcha/verification bypass, fake accounts, second
browser, spam/fake-reporting, offensive scanning — a capability
requiring any of these is not counted, ever.
