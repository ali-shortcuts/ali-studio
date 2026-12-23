# Licence map — wave 12 additions (patterns only, no copied code)

Checked 2026-12-22 via web search. Extends
`docs/research-wave11/LICENCE-MAP.md` and
`docs/research-wave10/LICENCE-MAP-FA.md` — not repeated here. Rule
unchanged: **pattern yes, code no**; reimplement natively in Rust.
Not legal advice; re-check before any public release.

Verdicts: ✅ pattern free (MIT/Apache/BSD/MPL) · ⚠️ idea only
(GPL/AGPL/source-available — no code, no derivative, no linking) ·
🔌 separate subprocess of user-installed binary only.

Wave-12 additions cover the two areas waves 10–11 did not map:
agent/LLM observability (the monitor's nearest neighbours) and the
Agent Skills format (the skills registry's nearest standard).

## Agent / LLM observability (monitor patterns)

| Project | Licence | Verdict | Native pattern to implement |
|---|---|---|---|
| OpenTelemetry (API/SDK/OTLP/Collector) | Apache-2.0 | ✅ implement to spec | span/trace/attribute naming conventions and an OTLP-shaped export of the existing waterfall, so `bugs.jsonl` traces can leave the tool without a vendor format; sampling + tail-based retention ideas |
| Prometheus | Apache-2.0 | ✅ | already emitting Prometheus text; alert-rule shape (for-duration, severity labels) for monitor alert rules; recording-rule style pre-aggregation for the console |
| Langfuse | MIT core, `ee/` enterprise dirs separate | ✅ core pattern; ⚠️ ee features idea only | trace → observation → score hierarchy, prompt-version linking (we have hash-only prompt link), eval scores attached to traces, dataset/experiment runs for the agent eval harness |
| Opik (Comet) | Apache-2.0 whole repo | ✅ | online scoring of spans as they arrive, experiment comparison tables |
| Arize Phoenix | Elastic License 2.0 (source-available, not OSI) | ⚠️ idea only | OpenInference semantic conventions as a naming reference from public docs; no code, no hosted-service use |
| Grafana / Loki / Tempo / Mimir | AGPL-3.0 | ⚠️ idea only | dashboard/panel composition, log-trace correlation UX, exemplars — behaviour from public docs only, never embed |
| Vector | MPL-2.0 | ✅ pattern | pipeline transform/sink topology for a future monitor export path; file-level copyleft means pattern, not vendoring |
| Fluent Bit | Apache-2.0 | ✅ | bounded buffering + backpressure discipline for log shipping |

## Agent Skills format (skills registry patterns)

| Project | Licence | Verdict | Native pattern to implement |
|---|---|---|---|
| Agent Skills specification (agentskills.io, AAIF) | code Apache-2.0, docs CC-BY-4.0; unversioned, pin a commit | ✅ implement to spec | `SKILL.md` folder format (frontmatter name/description/license/compatibility/allowed-tools + scripts/references/assets) as an import/export surface for the native registry; progressive disclosure (metadata first, body on demand) for skill search |
| anthropics/skills examples | mostly Apache-2.0; document skills (docx/pdf/pptx/xlsx) source-available terms in some listings | ✅ Apache parts; ⚠️ document skills idea only | per-skill `LICENSE.txt` discipline: every registry entry carries its own licence field (our descriptors already carry version/kind; add licence before any third-party skill import) |
| Skill supply-chain guidance (Anthropic engineering) | docs | ✅ implement as policy | skills are executable instructions: import only from trusted sources, show allowed-tools + scripts before enabling, sandbox script execution — same consent shape as ali-studio plugins |

## Notes for the coordinator

- No new dependency is proposed. The two actionable, licence-clean
  items are (1) OTLP-shaped trace export + OpenInference-style
  attribute names for the monitor waterfall, and (2) Agent Skills
  `SKILL.md` import/export with a per-skill licence field and
  consent gate. Both are pattern/spec implementations in native Rust.
- Acquisition watch (licences can change after acquisition, as
  RSSHub MIT→AGPL showed in wave 11): Langfuse was acquired by
  ClickHouse (Jan 2026, MIT core retained so far) and Arize by
  Dynatrace (Oct 2026, Phoenix ELv2 retained so far). Re-check both
  before relying on either pattern source at release time.

## Sources (checked 2026-12-22)

- Langfuse MIT core / `ee/` split, Phoenix ELv2, Opik Apache-2.0:
  https://devplace.net/news/62d7cbc39d7d-langfuse-vs-phoenix-open-source-llm-observability ·
  https://dev.to/shubhampalriwala/opik-vs-langfuse-vs-arize-phoenix-open-source-llm-tracing-and-evals-compared-2026-2klj
- OpenTelemetry/Prometheus Apache-2.0, Grafana stack AGPL-3.0,
  Vector MPL-2.0, Fluent Bit Apache-2.0:
  https://compile7.org/decompile/top-open-source-observability-tools ·
  https://blog.sajidiqubal.com/open-source-observability-stack/
- Agent Skills spec licence (Apache-2.0 code / CC-BY-4.0 docs,
  AAIF stewardship, unversioned):
  https://standards.bundu.org/register/agent_skills/ ·
  https://canonagent.com/specs/agent-skills
- anthropics/skills licence split and supply-chain guidance:
  https://tomrochette.com/agents/skills/anthropic-agent-skills/ ·
  https://www.open-source-tools.com/anthropic-skills
