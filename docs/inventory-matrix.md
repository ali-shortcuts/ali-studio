# Inventory — original Matrix vs Ali Studio (wave 18b)

Source of truth for the original: private repo `ali-shortcuts/matrix` at commit
`bbd5e8538d9c8202d81c2d3f31a25623b331681b` (2026-12-16, "SB13 absorption, registry 2314"),
read read-only through the GitHub connector on 2026-12-23: root/`src`/`bin`/`config`/`docs`/
`specs`/`scripts`/`skills`/`tests` listings plus the text of `README.md`, `package.json`,
`bin/matrix.ts`, `src/index.ts`, `src/mcp-server.ts`, `src/dashboard-server.ts`,
`src/agent-factory.ts`, `src/skill-registry.ts` and every other `src/**` module's exports.
No Matrix code was run, built, cloned or copied. This closes the unknown-denominator
items U1-U4/U6 in `docs/traceability-orchestration.md` (module, command, roster and
memory/verifier counts are now known); U5 (live behaviour) is answered from Matrix's own
`docs/STATUS.md` / README evidence, not re-run here.

Counterpart evidence: `docs/traceability-orchestration.md`, `docs/traceability-index.md`,
`docs/traceability-core.md`, `docs/traceability-gateway.md`, `crates/orchestration/src/`
(incl. `control_plane.rs` 37-entry catalog, `agent_core.rs`), `crates/unified/src/wave10.rs`
`CLI_COMMANDS` (41 top-level commands), `crates/gateway/src/`, `crates/skills/src/`.
Integration work was running in parallel; this file is the only file written by this lane
and no code was edited, so binary-reachability statements are as of the wave-17/18 docs.

Status meanings: **exact** = same capability, same role, in the shipped tool;
**equivalent** = summarized better/stronger compatible equivalent per Ali's wave-17 rule;
**partial** = counterpart exists but a named half is missing; **missing** = no counterpart;
**manual** = not code-portable as-is (archive/evidence, owner decision, credential, licence,
or real-host proof only Ali/the host can supply). Every inventoried row has exactly one
status: **zero unmapped rows** (see the count table at the end).

## Verdict up front

**Matrix is NOT deletion-ready.** The orchestration core (DAG, planner, agent loop,
verifier, memory, budgets, checkpoints) is exact/equivalent, but whole Matrix surfaces
have no Ali Studio counterpart yet: the DeepSeek Harness plugin mount itself, Lean 4 /
Mathlib / SymPy math + proof audit, repository intelligence (tree-sitter/LSP), the
2,314-skill registry content (Ali Studio has 12,227 native skills but no id-level mapping
to Matrix skill ids was found), external-MCP client + 9 configured servers, E2B sandbox,
worktree isolation/merge, durable queue + admission controller as named surfaces, TTC
tournament, research crawler, benchmark suites, and the 32-role roster (Ali Studio ships
9 role templates). Deleting the original now would lose those capabilities and all
`evidence/`/`docs/`/`specs/` history. Checklist at the end.

## 1. CLI commands (`bin/matrix.ts`, bin name `matrix`)

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| `matrix run "<objective>" [--name] [--tasks 50] [--concurrency 16] [--risk LITE|FULL|ULTRA]` (+dashboard on 4141, execution report) | partial | `unified goal …`, `plan`, `control`; `crates/orchestration/src/agent_core.rs` `run_goal`, `mission.rs` `run_mission` | No single binary command that decomposes into 20-200 tasks and runs them with a live model; mission/agent-core are crate + partial binary surfaces, L1/L1-scripted, 0 L2 |
| `matrix dashboard [--port 4141]` | equivalent | `unified console` / `serve` (web console + chat + admin) | Different routes/port; see section 4 |
| `matrix mcp` (stdio MCP server, `mcp.js`) | equivalent | `unified mcp` | Tool names differ (`orchestration_*`, `skills_*` vs `matrix_*`); see section 3 |
| `matrix stats` (version, role count, concurrency cap, projects, tasks) | equivalent | `unified status`, `about`, `control` | Role count differs (9 templates vs 32 roles) |
| `matrix preflight [--json]` (deployment config, redacted, exit 0/2) | partial | `unified doctor`, `config validate/show` | No Matrix deployment-risk (LITE/FULL/ULTRA) preflight report |
| `matrix skills list [--json]` | equivalent | `unified skills count|search`, `/admin/skills` | Lists Ali Studio's 12,227 skills, not Matrix's 2,314 ids |
| `matrix skills run <id> < input.json` (schema-validated, sandboxed, exit 1/2/3) | partial | Native skills execute in shipped binary (12,227 tested, wave 18) | No stdin-JSON run-by-Matrix-id command; no per-skill sandbox entrypoint contract |
| `matrix skills describe <id> [--json]` (manifest + in/out schemas) | partial | `unified skills search`, `/admin/skills/{id}` | No Matrix manifest/schema describe surface |
| `matrix help` / unknown command -> usage | exact | `unified help` (lists every command) | — |
| npm scripts: `build`, `build:mcp`, `build:cli`, `build:all`, `build:types`, `typecheck` | equivalent | Cargo workspace build; `installer/package-linux.sh`, `packaging/rebuild-dist.sh` | TypeScript/esbuild pipeline itself is not ported (by design, native Rust) |
| npm scripts: `test`, `test:unit`, `test:acceptance`, `test:phase0`, `test:upgrade` | partial | Cargo test suites per crate (orchestration 218+ wave-18 tests) | Matrix's 70 test files (section 10) are not ported as tests |
| npm scripts: `bench:phase0`, `bench:scale`, `bench:queue` | missing | — | No phase0/scale/queue benchmark commands |

## 2. DeepSeek Harness plugin surface (`src/index.ts`, `package.json`, cordis patches)

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| Package `dsh-plugin-matrix` v0.1.0, `engines.dsh >=0.2.2-rc.1 <0.4.0`, Node >=24.9 | manual | Ali Studio is a standalone Rust binary, not a DSH plugin | Owner decision: keep a DSH plugin shell or retire the host integration |
| Cordis `apply(ctx, config)`; `inject = ['tools','commands','subagents']`; `ctx.provide('matrix', hub)` | missing | — | No Cordis/DSH mount in Ali Studio |
| Native subagent provider `matrix` via `ctx.subagents.registerProvider()` + `startActivation()` child agents (Acceptance A live-proven in Matrix) | missing | `agent_core.rs` subagents are in-process | Real DSH child-agent delegation has no counterpart; L2 proof in Matrix only |
| Harness command `matrix-status` | equivalent | `unified status` / `control` | Not registered inside DSH |
| Event hooks: `ctx.on('session/event')` -> control-plane emit | partial | Monitor timeline + bug monitor (`crates/core`, `monitor.rs` audit) | No DSH session-event ingestion |
| Dashboard auto-start in plugin lifecycle (`autoStartDashboard`, `dashboardPort`, effect cleanup) | equivalent | `unified console` owns its server lifecycle | Not inside DSH web profile |
| `cordis.patch.yml` bundle patch (insert id `matrix`) | missing | — | — |
| `cordis.dev.yml` dev overlay (dashboard disabled, absolute path) | manual | — | Contains a stale absolute path from the old checkout name; archive only |
| `files:` bundle (`index.js`, `mcp.js`, `bin/`, `dist/types/`, `cordis.patch.yml`, `skills/`) | equivalent | Single binary + installer/packaging | Bundled JS artifacts (649 KB + 535 KB) not ported |
| Config `MatrixConfig` (dashboard port/auto-start) | partial | `unified config init/show/validate/path` | Different config schema |

## 3. MCP / Harness tools (21 `matrix_*`, identical in `src/index.ts` and `src/mcp-server.ts`)

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| `matrix_run_project` — autonomous project, 20-200 tasks, verified evidence report | partial | `orchestration_run` MCP + `agent_core::run_goal` / `run_mission` | No live-model 20-200-task run proven (0 L2) |
| `matrix_create_project` — tracked project, riskMode LITE/FULL/ULTRA | partial | `agent_core::GoalSpec::intake`, mission runner | No persistent project registry with risk modes in binary |
| `matrix_add_task` — DAG node + dependencies + criteria | equivalent | `plan` command, `Dag`/`DagNode`, planner sub-steps | Not an MCP tool with the same schema |
| `matrix_dag_status` — DAG stats + critical-path ready tasks | equivalent | `control`, `dag-demo`, monitor audit | Critical-path ready list not exposed as a tool |
| `matrix_math_theorem` — register theorem + optional Lean 4 proof, axiom audit | missing | — | No Lean/Mathlib engine |
| `matrix_proof_audit` — proof trust, placeholders, kernel evidence, Lean availability | missing | — | No proof-assurance counterpart |
| `matrix_query_memory` — 8-category native memory query | equivalent | `unified memory remember|recall|list`; provenance/episodic/vector memory | Categories differ; see `memory.ts` row |
| `matrix_ttc_rollout` — Test-Time Compute RTV+PDR | missing | Gateway routing tournament only (different thing) | No PDR summary / recursive tournament voting |
| `matrix_system_stats` — workforce, roles, cost, memory | equivalent | `unified status`, `control --json`, `/admin/status` | — |
| `matrix_workforce` — 100-200 logical-worker reputation pool | partial | Bounded worker pool in `run_dag`; shared budget | No reputation scoring / adaptive 100-200 pool surface |
| `matrix_verify_workspace` — repo gates: typecheck/build/test/audit/secret scan | partial | `unified verify`, `orchestration_verify`, assurance secret scan | Does not detect+run a repo's declared build/test commands |
| `matrix_security_assess` — secret scan, SBOM, threat model, adapters | partial | Assurance secret scan/redaction; scanner section | No SBOM, threat-model baseline or scanner adapters |
| `matrix_security_test_g` — controlled defensive fixture, FP checks, policy gates | missing | — | No equivalent fixture tool |
| `matrix_research_crawl` — bounded allowlisted crawl with counters | partial | `agent_core::research_files` (local, cited); news fetch | No allowlisted web crawler with discovery/inspection counters |
| `matrix_benchmark_compare` — baseline vs candidate speedup/cost/quality | partial | `eval.rs` harness + 200-case corpus (wave 18) | No measured baseline/candidate comparison tool |
| `matrix_index_repository` — incremental repo map: files/imports/symbols | missing | Local research file search only | No tree-sitter/LSP symbol index |
| `matrix_trace_specification` — requirement->task->evidence traceability | partial | Traceability docs + claim/evidence verification | No executable spec-trace tool |
| `matrix_install` — discover/install/upgrade/migrate/rollback/uninstall marker | partial | `installer/` install/uninstall/package scripts | No in-tool installer lifecycle command; Windows proof pending |
| `matrix_skills_list` — skill inventory with real statuses | equivalent | `unified skills count|search`, `/admin/skills` | Different registry (12,227 vs 2,314) |
| `matrix_skill_enable` — activate with owner-approved permissions | partial | Skills are native/always-on; HITL approvals exist | No per-skill enable/permission grant |
| `matrix_skill_disable` — disable until re-enabled with approval | partial | — | No per-skill disable switch |
| MCP resource `matrix://status` | equivalent | `unified status` / admin status API | Not an MCP resource |
| MCP resource `matrix://skills` | equivalent | `/admin/skills`, `skills_cli` | Not an MCP resource |
| MCP prompt `project-kickoff` (name, objective, riskMode) | partial | `agent` prompt pack summary/prompt | No MCP prompt with that contract |
| MCP protocol surface: initialize (2024-11-05), tools/list, tools/call, resources, prompts (stdio JSON-RPC) | equivalent | `unified mcp` stdio server | Tool/resource/prompt sets differ as above |

## 4. Dashboard HTTP routes (`src/dashboard-server.ts`, default port 4141)

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| `GET /` dashboard HTML (escaped runtime values, unavailable states) | equivalent | Web console (8 sections) + web chat | Different UI |
| `GET /api/state` full snapshot | equivalent | `/admin/status`, `api_status` | Schema differs |
| `GET /api/overview` | equivalent | `/admin/api/health`, dashboard API | — |
| `GET /api/health` | equivalent | `/admin/health`, `/admin/api/health` | — |
| `GET /api/math` theorem/proof view | missing | — | No math engine |
| `GET /api/security` security view | partial | Scanner checks/report APIs | No Matrix security-report view |
| `GET /api/project?id=` project+tasks+events+artifacts (404 unknown) | partial | `/admin/pipeline/runs/{id}`, orchestration runs API | No project/task/event/artifact composite |
| `GET /events` SSE live stream | equivalent | `/admin/api/events`, monitor tail | Payload differs |

## 5. Source modules (`src/**`, every file)

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| src/adaptive-scheduler.ts — AdaptiveScheduler, rate-limit-aware concurrency | partial | DAG bounded pool; gateway ratelimit/circuit | No adaptive concurrency scheduler as a surface |
| src/admission-controller.ts — concurrency/rate/budget reservations, refusals | partial | SharedBudget reservations; gateway ratelimit | No admission controller with persistence |
| src/agent-factory.ts — 32 roles/7 squads, spawn, permission ceilings, worktree isolation | partial | AgentFactory + 9 role templates + capability profiles | Roster 9 vs 32; no worktree isolation (section 6) |
| src/authorization.ts — risk-based approval decisions + audit ids | equivalent | HITL interrupts, side-effect classes, approval policy | — |
| src/auto-orchestrator.ts — runProject, review pacing/quota retries, native cost extraction | partial | Mission runner + agent loop + reverify loop | No quota/review-pacing policy; no DSH native cost |
| src/benchmark-runner.ts — BenchmarkEngine, HeldOutBenchmarkSuite (Lean/code/MiniF2F) | partial | Eval harness + 200-case synthetic corpus | No held-out Lean/code benchmark suite |
| src/completion-gate.ts — verified/candidate/blocked/failed gate, analysis roles | equivalent | Criteria verifier + assurance layers + mission final verification | — |
| src/context-manager.ts — L0-L3 context packing, token budget, stable prefix hash | partial | Agent-training pack/retrieval; brain context | No context-packing surface in orchestration crate |
| src/control-plane.ts — deterministic state machine, append-only events, checkpoint/recovery | equivalent | Control-plane catalog + event log + checkpoint store | Project state machine semantics differ |
| src/dashboard-server.ts — see section 4 | equivalent | Console/serve + admin API | — |
| src/deployment-config.ts — env config parse, risk modes, redacted report | partial | Config validate + doctor; secret redaction | No deployment-risk report |
| src/documentation-intelligence.ts — version-exact docs registry, API verification | missing | — | Context7 was external-MCP only; no native docs registry |
| src/durable-queue.ts — leased durable queue, dead-letter, stats (10k logical) | partial | Checkpoint/event-log durability; goal schedules | No leased durable work queue |
| src/evidence.ts — EvidenceStore (observed/unverified/failed/skipped) | equivalent | Claim/evidence verification, monitor timeline | — |
| src/evidence/change-set.ts — bounded change-set parse/apply, path validation | partial | Agent-core confined file/code tools | No change-set patch contract |
| src/evidence/evidence-pipeline.ts — change-set + acceptance + security + review pipeline | partial | Mission verification + assurance | No evidence pipeline of that shape |
| src/evidence/workspace-evidence.ts — git change-set/acceptance/security evidence, bundles+hash | partial | Monitor audit; redaction | No git evidence bundle collector |
| src/external-mcp.ts — fail-closed external MCP config loader/connect | missing | Connector catalog fails closed (browser/GitHub) | No external MCP server loader (section 8) |
| src/host-adapter.ts — host hub, registration/lifecycle receipts | missing | — | DSH-specific |
| src/host-discovery.ts — discoverHost, host identity/confidence | missing | Doctor/engines probe (different scope) | No DSH host discovery |
| src/host-lifecycle.ts — install/upgrade/mount lifecycle, failure classification (39 KB) | missing | Installer scripts | No DSH profile lifecycle adapter |
| src/index.ts — plugin entry, tool/provider/hook registration (section 2-3) | partial | Unified binary + MCP server registration | No DSH mount |
| src/installer.ts — discover/install/upgrade/migrate/rollback/uninstall marker + integrity | partial | installer/ + packaging/ scripts, audit-install | No in-tool lifecycle; real Windows unproven |
| src/live/admission-gate.mjs — in-flight gate 1..256 | partial | Bounded DAG pool | — |
| src/live/openai-compatible-adapter.mjs — live config/preflight/budget adapter | equivalent | Gateway providers + GatewayProvider | Live-provider L2 proof still owed in Ali Studio |
| src/live/synthetic-tasks.mjs — synthetic task catalog + solution verifier | equivalent | 200-case eval corpus + scripted runner | Corpus content differs |
| src/lsp-client.ts — real LSP client, tsserver resolution, locations | missing | — | No LSP client |
| src/math-engine.ts — Lean 4 theorem DAG, proof status, axiom audit, SymPy CAS | missing | — | Entire math surface absent |
| src/mcp-client.ts — stdio MCP client (tools/resources/prompts) | missing | MCP server only; connector catalog | No MCP client |
| src/mcp-server.ts — 21 tools + 2 resources + 1 prompt (section 3) | equivalent | `unified mcp` | Surface differs per-tool above |
| src/memory.ts — 8-category memory, provenance, confidence, contradiction | equivalent | Provenance + episodic + vector memory, contradiction gate | Category taxonomy differs |
| src/model-gateway.ts — router, circuit breakers, fallback cascades, cost breakdown, traces | equivalent | `crates/gateway` (routing, ratelimit, ledger, cache, guardrails) | Gateway traceability 72/90 mapped; 0 L2 |
| src/orchestration/code-patch.mjs — gate detection, patch verify/integrate | partial | Agent-core file tools + verifier | No patch integration gates |
| src/orchestration/dag-runner.mjs — runDag bounded in-flight | exact | `run_dag` bounded worker pool | — |
| src/orchestration/orchestrator.mjs — runPlan, prompt/verify reply | equivalent | Mission runner / agent loop | — |
| src/orchestration/plan.mjs — validate/expand plan (max 1000 tasks, depth 3) | equivalent | Planner + sub-workflow expansion | Bounds differ |
| src/orchestration/task-kinds.mjs — code/prompt/text/research/data verifiers | partial | Criteria verifier grammar | No per-kind pure verifiers |
| src/production-readiness.ts — readiness checks/blockers/next actions | equivalent | Doctor + control catalog + traceability gaps | — |
| src/project-registry.ts — versioned project artifacts (constitution..release_plan) | missing | — | No project artifact registry |
| src/proof-assurance.ts — Lean availability, theorem search, cycles, checkpoints | missing | — | — |
| src/providers/anthropic.ts — Anthropic adapter | equivalent | Gateway providers | Real-key proof owed (L2) |
| src/providers/errors.ts — error classification, Retry-After, redaction | equivalent | Gateway errors/ratelimit | — |
| src/providers/gemini.ts — Gemini adapter | equivalent | Gateway providers | Real-key proof owed |
| src/providers/http.ts — JSON HTTP, local-base-url guard | equivalent | Gateway HTTP ingress/providers | — |
| src/providers/index.ts — default adapter factory from env | equivalent | Gateway provider config | — |
| src/providers/openai-compatible.ts — OpenAI-compatible adapter | equivalent | Gateway providers + website models | — |
| src/providers/openai-responses.ts — OpenAI Responses adapter | equivalent | Gateway `responses.rs` | — |
| src/providers/routes.ts — model discovery routes, chat-model filter, discovery roles | partial | Gateway routing + models/providers commands | No auto-discovery route builder proven live |
| src/repository-intelligence.ts — tree-sitter/LSP/regex index, symbols, refs, call graph, rename preview (42 KB) | missing | Local file research search only | Largest single missing module |
| src/research-crawler.ts — allowlisted crawler, stages, counters, manifest hash | partial | Local cited research; news sources | No web crawler |
| src/review-policy.ts — independent review assignment | partial | Reverify loop; reviewer template | No review-assignment policy |
| src/sandbox/e2b-adapter.ts — E2B sandbox run (SDK not installed, no live call in Matrix) | missing | Confined local tools | Cloud sandbox absent; Matrix itself never live-proved it |
| src/security-orchestrator.ts — secret scan, SBOM, threat model, policy gates, Test-G fixture | partial | Assurance secret scan; scanner catalog | No SBOM/threat model/Test-G |
| src/skill-registry.ts — manifest schema, permissions, statuses, 2,314 real skill dirs (121 KB) | partial | 12,227 native skills, count/search/admin | No manifest/permission/enable-disable contract; ids unmapped (section 7) |
| src/skill-runner.ts — sandboxed entrypoint run, schema validation, stdout cap, network isolation | partial | Native in-process skill execution, all tested | No sandboxed external entrypoint runner |
| src/specification-engine.ts — spec artifacts + traceability completeness | partial | Traceability docs; claim/evidence | No executable spec engine |
| src/task-dag.ts — dependency scheduler, critical-path priority, DAG file load | equivalent | Dag + patterns + joins + planner | Critical-path priority not claimed |
| src/ttc.ts — PDR structured summaries + recursive tournament voting | missing | — | — |
| src/types.ts — Project/Task/Worker/Memory/Theorem/Verification/Route types | equivalent | Rust types across orchestration/gateway | Schema-level differences per row above |
| src/usage-ledger.ts — file usage/cost ledger | equivalent | Gateway ledger + cost table + shared budget | — |
| src/verifier.ts — 7-layer ProofGuard (typecheck/lint/tests/critic/security…) + self-repair | partial | Assurance layers + reverify/repair + secret scan | Does not run repo typecheck/lint/test layers |
| src/version.ts — MATRIX_VERSION 0.1.0 / major 0.1 | equivalent | v0.1 two-number versioning | — |
| src/worker-pool.ts — bounded pool, retry/cancel, checkpoint/resume, ProviderRateCircuit | equivalent | DAG pool + node retry + cancellation + gateway circuit | — |
| src/workforce-intelligence.ts — worker reputation scores/metrics (never grants permissions) | missing | — | No reputation pool |
| src/worktree-coordinator.ts — disposable git worktrees, merge/conflict reporting | missing | — | No worktree isolation/merge |

## 6. Specialist roles (`src/agent-factory.ts`, 32 roles / 7 squads)

Ali Studio ships 9 role templates (planner, researcher, coder, reviewer,
security-auditor, data-analyst, translator, executor, summarizer) with budget/retry/
verifier criteria. Rows below map each Matrix role to the closest template; squad-level
coverage is therefore partial by construction, and per-role default model + allowed-tool
ceilings from Matrix are not reproduced.

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| `project_director` (planning) | partial | planner |  |
| `product_manager` (planning) | partial | planner |  |
| `requirements_analyst` (planning) | partial | planner |  |
| `specification_engineer` (planning) | partial | planner |  |
| `technical_architect` (planning) | partial | planner |  |
| `research_specialist` (research) | equivalent | researcher |  |
| `repository_analyst` (research) | partial | researcher (no repo index) |  |
| `documentation_researcher` (research) | partial | researcher (no docs registry) |  |
| `backend_engineer` (implementation) | equivalent | coder |  |
| `frontend_engineer` (implementation) | equivalent | coder |  |
| `database_engineer` (implementation) | partial | coder/data-analyst |  |
| `api_engineer` (implementation) | equivalent | coder |  |
| `infrastructure_engineer` (implementation) | partial | executor |  |
| `devops_engineer` (implementation) | partial | executor |  |
| `devsecops_engineer` (implementation) | partial | security-auditor |  |
| `aiml_engineer` (implementation) | partial | coder |  |
| `coder` (implementation) | exact | coder |  |
| `test_designer` (quality) | partial | reviewer |  |
| `test_engineer` (quality) | partial | coder/reviewer |  |
| `code_reviewer` (quality) | equivalent | reviewer |  |
| `performance_engineer` (quality) | partial | data-analyst |  |
| `security_reviewer` (quality) | equivalent | security-auditor |  |
| `math_researcher` (formal) | missing | — (no math engine) |  |
| `proof_engineer` (formal) | missing | — |  |
| `counterexample_researcher` (formal) | missing | — |  |
| `axiom_auditor` (formal) | missing | — |  |
| `proof_explainer` (formal) | partial | summarizer/translator |  |
| `integrator` (release) | partial | executor (no worktree merge) |  |
| `documentation_engineer` (release) | partial | summarizer |  |
| `release_engineer` (release) | partial | executor |  |
| `meta_optimizer` (improvement) | missing | — (no log-mining optimizer) |  |
| `benchmark_engineer` (improvement) | partial | data-analyst + eval harness |  |

## 7. Skills registry (2,314 real skills, `REAL_SKILL_DIRS` in `src/skill-registry.ts`)

Matrix registry at this commit: 2,314 manifest-backed skills, 0 pending (commit message;
README's older 62-skill text is stale). Each skill has a manifest, input/output schemas,
a sandboxed entrypoint, a selftest and a SKILL.md. Ali Studio has 12,227 native skills
(wave 18: all native/tested, 456 hand-written, rest templated variants), but a search of
`crates/` found no Matrix skill ids, so **no id-level or content-level mapping exists**.
Every Matrix skill below is therefore **partial**: category-level capability is covered
by Ali Studio's larger native registry, the Matrix skill's own content/contract is not
ported. Appendix A lists every one of the 2,314 skill directories as its own row so the
denominator is auditable; category counts:

| Skill category (directory prefix) | Count | Status |
|---|---:|---|
| `skills/intake/3e-2/…` | 4 | partial |
| `skills/intake/aide/…` | 19 | partial |
| `skills/intake/aider/…` | 2 | partial |
| `skills/intake/awesome/…` | 6 | partial |
| `skills/intake/design/…` | 2 | partial |
| `skills/intake/graphify/…` | 1 | partial |
| `skills/intake/marketingskills/…` | 53 | partial |
| `skills/intake/meta/…` | 3 | partial |
| `skills/intake/naming/…` | 1 | partial |
| `skills/intake/observability/…` | 1 | partial |
| `skills/intake/sagargupta/…` | 2020 | partial |
| `skills/intake/scientific/…` | 125 | partial |
| `skills/intake/superpowers/…` | 15 | partial |
| `skills/intake/thinking/…` | 3 | partial |
| `skills/intake/trailofbits/…` | 5 | partial |
| `skills/intake/vercel/…` | 6 | partial |
| `skills/intake/writing/…` | 1 | partial |
| `skills/intake/wshobson/…` | 2 | partial |
| `skills/mathematics/…` | 1 | partial |
| `skills/ops/…` | 3 | partial |
| `skills/orchestration/…` | 7 | partial |
| `skills/proof/…` | 3 | partial |
| `skills/proposed/…` | 4 | partial |
| `skills/quality/…` | 3 | partial |
| `skills/repo/…` | 6 | partial |
| `skills/security/…` | 3 | partial |
| `skills/specialist-roles/…` | 11 | partial |
| `skills/tools/…` | 3 | partial |
| `skills/verification/…` | 1 | partial |
| **Total** | **2314** | **partial (all)** |

Skill-system features around the registry:

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| Manifest schema (`skills/manifest.schema.json`, kinds planner/coder/reviewer/researcher/math/devops/context) | partial | Native skill registry metadata | No Matrix manifest contract |
| Permissions (`repo.read/write`, `shell.test/build`, `docs.write`) + activation policy | partial | HITL side-effect classes; tool allow-lists | No per-skill permission grants |
| Statuses registered/active/disabled/specification_pending (0 pending now) | partial | Native/descriptor split (now 0 descriptor-only) | No enable/disable lifecycle |
| `skills/registry.yaml` (209 KB fail-closed registry) | missing | — | Not ported; content is part of what deletion would lose |
| `skills/README.md` skill contract + proposed-spec skills (sirena, context-haft, punytail, cloud-code; owner confirmation pending in Matrix) | manual | — | Owner must confirm/retire the four proposed specs |
| Skill selftests + inventory test executing every skill | equivalent | Skills suite executes all 12,227 native skills | Different skills |

## 8. External MCP servers (`config/external-mcp-servers.json`, fail-closed loader)

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| ast-grep (MIT) — dump_syntax_tree, test_match_code_rule, find_code, find_code_by_rule | missing | — | Needs clone + AST_GREP_MCP_DIR |
| context7 (MIT) — resolve-library-id, query-docs | missing | — | No docs-grounding server wiring |
| repomix (MIT, --sandbox) — pack_codebase, read/grep output, fs read | missing | Context packing is partial (section 5) | — |
| github (MIT, credential) — 92 tools / 22 toolsets upstream | manual | GitHub connector exists for the agent, not in Ali Studio | Credential + docker/binary route is owner's |
| serena (GPL-3.0-or-later, client-use only, never vendored) — initial_instructions, serena_repl | manual | — | Licence: separate process only; symbol editing absent |
| truthgate (MIT) — verify_response, ground_workspace_refs, list_rules, run_benchmark | partial | Claim/evidence verification | No TruthGate rules TG001-TG008 |
| e2b (Apache-2.0, credential) — sandbox adapter, no tools listed | manual | — | SDK/live call never proven in Matrix either |
| lean-ctx (Apache-2.0) — ctx_call/callgraph/compose/expand/glob/patch/read/search/session/shell/tree, shell | missing | — | — |
| terraform (MPL-2.0) — module/provider/policy search + docs (10 tools) | missing | — | — |

## 9. Specs, scripts, benchmarks, config

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| `specs/000-baseline-truth-and-reconciliation/` (spec/plan/tasks/checklist/…) | manual | See module rows for the same area | Spec text itself is archive/manual |
| `specs/001-host-discovery-and-real-plugin-integration/` (spec/plan/tasks/checklist/…) | missing | See module rows for the same area |  |
| `specs/002-control-plane-durable-state-dag-scheduler-recovery/` (spec/plan/tasks/checklist/…) | equivalent | See module rows for the same area |  |
| `specs/003-agent-factory-worker-pools-worktrees-review/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/004-model-gateway-and-token-cost-accounting/` (spec/plan/tasks/checklist/…) | equivalent | See module rows for the same area |  |
| `specs/005-proofguard-tdd-debugging-completion-gate/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/006-devsecops-policy-enforcement-audit/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/007-specification-engine-and-artifacts/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/008-memory-and-context-economy/` (spec/plan/tasks/checklist/…) | equivalent | See module rows for the same area |  |
| `specs/009-repository-and-documentation-intelligence/` (spec/plan/tasks/checklist/…) | missing | See module rows for the same area |  |
| `specs/010-mathematical-and-lean-engine/` (spec/plan/tasks/checklist/…) | missing | See module rows for the same area |  |
| `specs/011-dashboard-and-observability/` (spec/plan/tasks/checklist/…) | equivalent | See module rows for the same area |  |
| `specs/012-installer-ci-cd-adapters-release/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/013-research-crawler-and-skill-factory/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/014-benchmarks-and-acceptance-a-g/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/015-evidence-collection-and-verified-completion/` (spec/plan/tasks/checklist/…) | partial | See module rows for the same area |  |
| `specs/_shared/` | manual | — | Archive |
| `scripts/phase0-live-benchmark.mjs`, `upgrade-scale-bench.mjs`, `durable-queue-bench.mjs`, `run-throughput-bench.mjs` | missing | Eval harness only | No benchmark scripts |
| `scripts/research-run.mjs` | partial | Local research | No crawler run script |
| `scripts/run-benchmark-suite.mjs` | partial | 200-case eval runner | No held-out suite runner |
| `scripts/validate-specs.mjs` | missing | — | — |
| `scripts/harness/` (check-mcp, check-skill, gates 39 KB, run-harness, run-mcp-probe) | partial | Doctor/control catalog; skills suite | No conformance harness/gates equivalent |
| `benchmarks/held-out-suite.json` + `benchmarks/fixtures/code/{good,secret,syntax-error,wrong-output}` | missing | — | Fixture content not ported |
| `config/external-mcp-servers.json` | missing | — | Section 8 |
| `tsconfig.json`, `package-lock.json`, `.gitignore`, `.serena/` | manual | Cargo.lock equivalent for deps | Toolchain files; archive |
| Dependencies: tree-sitter-javascript/typescript, web-tree-sitter; dev: typescript, esbuild, typescript-language-server, @types/node | missing | Native Rust; no tree-sitter/LSP | Licence-clean to re-add if repo intelligence is built |

## 10. Tests, docs, evidence, reports (history, not runtime features)

Matrix `tests/` has 70 entries (68 test files + fixtures/support). None are ported as
tests; Ali Studio's own suites cover the equivalent areas named in section 5. Appendix B
lists every test file as a **manual** row (keep as regression reference until the missing
surfaces above are built or formally retired). `docs/` (57 entries incl. STATUS,
IMPLEMENTATION_STATUS, completion/continuation reports, ADRs, archive, baseline
inventory, requirements ledger), `evidence/` (156 top-level entries), `reports/`
(INDEX + continuation-12), `research/` (1 note) and `dist/types/` are **manual/archive**:
they are the proof history (incl. Acceptance A live pass) and must be exported/archived
before any deletion, not code-ported.

| Original Matrix item | Status | Ali Studio (unified-rust) counterpart | Evidence / gap |
|---|---|---|---|
| `docs/` 57 entries | manual | Traceability docs in Ali Studio | Export before deletion |
| `evidence/` 156 top-level entries | manual | `evidence/` in unified-rust (different content) | Export before deletion |
| `reports/` INDEX + continuation-12 | manual | — | Export before deletion |
| `research/cloudflare-security-audit-skill.md` | manual | — | Archive |
| `dist/types/` generated type declarations | manual | — | Regenerable; archive only |
| `index.js` (649 KB) + `mcp.js` (535 KB) + `bin/matrix.js` bundles | manual | Single Rust binary | Regenerable from source; do not delete source first |

## 11. Count table (zero unmapped)

| Category | Rows | exact | equivalent | partial | missing | manual |
|---|---:|---:|---:|---:|---:|---:|
| cli | 12 | 1 | 5 | 5 | 1 | 0 |
| plugin | 10 | 0 | 3 | 2 | 3 | 2 |
| tools | 25 | 0 | 8 | 12 | 5 | 0 |
| routes | 8 | 0 | 5 | 2 | 1 | 0 |
| modules | 65 | 1 | 25 | 24 | 15 | 0 |
| roles | 32 | 1 | 6 | 20 | 5 | 0 |
| skills | 2314 | 0 | 0 | 2314 | 0 | 0 |
| skill-system | 6 | 0 | 1 | 3 | 1 | 1 |
| external-mcp | 9 | 0 | 0 | 1 | 5 | 3 |
| specs | 26 | 0 | 4 | 11 | 8 | 3 |
| archive | 6 | 0 | 0 | 0 | 0 | 6 |
| tests | 70 | 0 | 0 | 0 | 0 | 70 |
| **Total** | **2583** | **3** | **57** | **2394** | **44** | **85** |

Unmapped rows: **0**. Exact+equivalent is the deletion-safe share; partial/missing/manual
rows are the work or decisions still owed. The 2,314 partial skill rows dominate the
total and must not be averaged away: at feature level (excluding per-skill and per-test
rows) the picture is the same verdict — core equivalent, several whole surfaces missing.

## 12. Deletion-readiness checklist

| Check | State |
|---|---|
| Inventory complete, zero unmapped rows (this file) | DONE |
| Orchestration core exact/equivalent with tests (DAG, planner, agent loop, verifier, memory, budget, checkpoint) | DONE (crate; binary reachability partial, wave-17/18 docs) |
| DSH plugin mount + native subagent provider replaced or formally retired by Ali | OPEN — missing, owner decision |
| Lean 4/Mathlib/SymPy math engine + proof audit built or formally retired | OPEN — missing |
| Repository intelligence (tree-sitter/LSP index, call graph, rename preview) built or retired | OPEN — missing |
| 2,314 Matrix skills: id-level mapping/port, or Ali accepts category-level equivalent in writing | OPEN — partial, all 2,314 |
| Skill manifest/permission/enable-disable + sandboxed runner contract | OPEN — partial |
| External MCP client + 9 configured servers (incl. licence/credential decisions for serena/github/e2b) | OPEN — missing/manual |
| Worktree isolation + merge coordinator; durable queue; admission controller; workforce reputation | OPEN — missing/partial |
| TTC rollout, research crawler, benchmark suites/scripts, documentation intelligence, project registry, spec engine | OPEN — missing/partial |
| 32-role roster parity or accepted 9-template equivalent | OPEN — partial (5 formal roles missing) |
| Dashboard math/security/project routes | OPEN — missing/partial |
| Live proof in Ali Studio at Matrix's proven tier (Acceptance-A-style live child agents; real provider key L2) | OPEN — 0 L2 in orchestration catalog |
| `docs/` + `evidence/` + `reports/` + `specs/` exported/archived outside the repo | OPEN — manual |
| Four proposed-spec skills confirmed or retired by Ali | OPEN — manual |
| Ali's explicit deletion approval after the above | OPEN — not given; originals must not be deleted yet |

**Verdict: NOT deletion-ready.** Zero rows are unmapped, but partial + missing + manual
rows remain in every category except the orchestration core. Re-run this inventory
against a newer Matrix commit before any deletion decision; Matrix was still absorbing
skills at the inventoried commit (remainder noted in its commit message), so the
denominator can grow.

## Appendix A — every Matrix skill directory (2,314 rows, all partial)

Status for every row: **partial** — category covered by Ali Studio's 12,227 native
skills, Matrix skill id/content/contract not ported (section 7).

1. `skills/specialist-roles/architect` — partial
2. `skills/specialist-roles/benchmark_engineer` — partial
3. `skills/specialist-roles/coder` — partial
4. `skills/specialist-roles/documentation_engineer` — partial
5. `skills/specialist-roles/integrator` — partial
6. `skills/specialist-roles/meta_optimizer` — partial
7. `skills/specialist-roles/planner` — partial
8. `skills/specialist-roles/proof_engineer` — partial
9. `skills/specialist-roles/reviewer` — partial
10. `skills/specialist-roles/security_reviewer` — partial
11. `skills/specialist-roles/test_engineer` — partial
12. `skills/mathematics/formal-proofs` — partial
13. `skills/orchestration/hundred-subagents` — partial
14. `skills/verification/verification-pyramid` — partial
15. `skills/tools/index-repository` — partial
16. `skills/tools/math-theorem` — partial
17. `skills/tools/benchmark-compare` — partial
18. `skills/repo/repo-search` — partial
19. `skills/repo/repo-dead-code` — partial
20. `skills/repo/repo-dependency-graph` — partial
21. `skills/repo/repo-hotspots` — partial
22. `skills/repo/code-review` — partial
23. `skills/repo/spec-tracer` — partial
24. `skills/proof/lean-file-audit` — partial
25. `skills/proof/mathlib-import-check` — partial
26. `skills/proof/proof-plan` — partial
27. `skills/quality/test-plan` — partial
28. `skills/quality/acceptance-check` — partial
29. `skills/quality/evidence-aggregator` — partial
30. `skills/orchestration/dag-optimizer` — partial
31. `skills/orchestration/cost-estimator` — partial
32. `skills/orchestration/risk-assessor` — partial
33. `skills/orchestration/ttc-tournament` — partial
34. `skills/orchestration/merge-planner` — partial
35. `skills/orchestration/context-packer` — partial
36. `skills/security/secret-scanner` — partial
37. `skills/security/dependency-audit` — partial
38. `skills/security/license-check` — partial
39. `skills/ops/memory-consolidator` — partial
40. `skills/ops/changelog-builder` — partial
41. `skills/ops/release-checklist` — partial
42. `skills/intake/superpowers/brainstorming` — partial
43. `skills/intake/superpowers/diagnosing-superpowers` — partial
44. `skills/intake/superpowers/dispatching-parallel-agents` — partial
45. `skills/intake/superpowers/executing-plans` — partial
46. `skills/intake/superpowers/finishing-a-development-branch` — partial
47. `skills/intake/superpowers/receiving-code-review` — partial
48. `skills/intake/superpowers/requesting-code-review` — partial
49. `skills/intake/superpowers/subagent-driven-development` — partial
50. `skills/intake/superpowers/systematic-debugging` — partial
51. `skills/intake/superpowers/test-driven-development` — partial
52. `skills/intake/superpowers/using-git-worktrees` — partial
53. `skills/intake/superpowers/using-superpowers` — partial
54. `skills/intake/superpowers/verification-before-completion` — partial
55. `skills/intake/superpowers/writing-plans` — partial
56. `skills/intake/superpowers/writing-skills` — partial
57. `skills/intake/aider/feedback-loop` — partial
58. `skills/intake/aider/repo-map` — partial
59. `skills/proposed/sirena` — partial
60. `skills/proposed/context-haft` — partial
61. `skills/proposed/punytail` — partial
62. `skills/proposed/cloud-code` — partial
63. `skills/intake/meta/harness-eval` — partial
64. `skills/intake/meta/skill-creator` — partial
65. `skills/intake/meta/mcp-builder` — partial
66. `skills/intake/wshobson/python-development` — partial
67. `skills/intake/wshobson/security-scanning` — partial
68. `skills/intake/design/hallmark` — partial
69. `skills/intake/design/ui-ux-pro-max` — partial
70. `skills/intake/graphify` — partial
71. `skills/intake/awesome/artifacts-builder` — partial
72. `skills/intake/awesome/brand-guidelines` — partial
73. `skills/intake/awesome/internal-comms` — partial
74. `skills/intake/awesome/slack-gif-creator` — partial
75. `skills/intake/awesome/theme-factory` — partial
76. `skills/intake/trailofbits/differential-review` — partial
77. `skills/intake/trailofbits/static-analysis` — partial
78. `skills/intake/trailofbits/insecure-defaults` — partial
79. `skills/intake/trailofbits/secure-workflow-guide` — partial
80. `skills/intake/trailofbits/audit-prep` — partial
81. `skills/intake/awesome/algorithmic-art` — partial
82. `skills/intake/thinking/pre-mortem` — partial
83. `skills/intake/observability/otelcol-doctor` — partial
84. `skills/intake/writing/avoid-ai-writing` — partial
85. `skills/intake/vercel/react-best-practices` — partial
86. `skills/intake/vercel/web-design-guidelines` — partial
87. `skills/intake/vercel/composition-patterns` — partial
88. `skills/intake/vercel/react-view-transitions` — partial
89. `skills/intake/vercel/deploy-to-vercel` — partial
90. `skills/intake/vercel/vercel-optimize` — partial
91. `skills/intake/aide/assess-findings` — partial
92. `skills/intake/aide/autopilot` — partial
93. `skills/intake/aide/build-fix` — partial
94. `skills/intake/aide/code-search` — partial
95. `skills/intake/aide/context-usage` — partial
96. `skills/intake/aide/debug` — partial
97. `skills/intake/aide/decide` — partial
98. `skills/intake/aide/design` — partial
99. `skills/intake/aide/docs` — partial
100. `skills/intake/aide/forget` — partial
101. `skills/intake/aide/git` — partial
102. `skills/intake/aide/implement` — partial
103. `skills/intake/aide/memorise` — partial
104. `skills/intake/aide/patterns` — partial
105. `skills/intake/aide/perf` — partial
106. `skills/intake/aide/plan-swarm` — partial
107. `skills/intake/aide/recall` — partial
108. `skills/intake/aide/reflect` — partial
109. `skills/intake/aide/review` — partial
110. `skills/intake/3e-2/lintlang-audit` — partial
111. `skills/intake/3e-2/agent-instructions` — partial
112. `skills/intake/3e-2/soc2-compliance` — partial
113. `skills/intake/3e-2/design-system` — partial
114. `skills/intake/thinking/five-whys-plus` — partial
115. `skills/intake/naming/naming` — partial
116. `skills/intake/thinking/first-principles` — partial
117. `skills/intake/scientific/13c-metabolic-flux` — partial
118. `skills/intake/scientific/analytical-method-validation` — partial
119. `skills/intake/scientific/cantera` — partial
120. `skills/intake/scientific/clinical-decision-support` — partial
121. `skills/intake/scientific/datalad` — partial
122. `skills/intake/scientific/geniml` — partial
123. `skills/intake/scientific/genomic-coordinates` — partial
124. `skills/intake/scientific/hypothesis-generation` — partial
125. `skills/intake/scientific/iso-standards-readiness` — partial
126. `skills/intake/scientific/lab-hardware-cad` — partial
127. `skills/intake/scientific/marine-carbonate-chemistry` — partial
128. `skills/intake/scientific/market-research-reports` — partial
129. `skills/intake/scientific/markitdown` — partial
130. `skills/intake/scientific/medchem` — partial
131. `skills/intake/scientific/molecular-dynamics` — partial
132. `skills/intake/scientific/molfeat` — partial
133. `skills/intake/scientific/openpiv` — partial
134. `skills/intake/scientific/pathway-enrichment` — partial
135. `skills/intake/scientific/peer-review` — partial
136. `skills/intake/scientific/pkpd-modeling` — partial
137. `skills/intake/scientific/pybamm` — partial
138. `skills/intake/scientific/pycalphad` — partial
139. `skills/intake/scientific/pytorch-lightning` — partial
140. `skills/intake/scientific/scholar-evaluation` — partial
141. `skills/intake/scientific/treatment-plans` — partial
142. `skills/intake/scientific/aeon` — partial
143. `skills/intake/scientific/anndata` — partial
144. `skills/intake/scientific/arbor` — partial
145. `skills/intake/scientific/arboreto` — partial
146. `skills/intake/scientific/astropy` — partial
147. `skills/intake/scientific/bids` — partial
148. `skills/intake/scientific/bulk-rnaseq` — partial
149. `skills/intake/scientific/cellprofiler` — partial
150. `skills/intake/scientific/cirq` — partial
151. `skills/intake/scientific/citation-management` — partial
152. `skills/intake/scientific/clinical-reports` — partial
153. `skills/intake/scientific/consciousness-council` — partial
154. `skills/intake/scientific/dask` — partial
155. `skills/intake/scientific/datamol` — partial
156. `skills/intake/scientific/deepchem` — partial
157. `skills/intake/scientific/dhdna-profiler` — partial
158. `skills/intake/scientific/diffdock` — partial
159. `skills/intake/scientific/esm` — partial
160. `skills/intake/scientific/experimental-design` — partial
161. `skills/intake/scientific/exploratory-data-analysis` — partial
162. `skills/intake/scientific/flowio` — partial
163. `skills/intake/scientific/flowkit` — partial
164. `skills/intake/scientific/fluidsim` — partial
165. `skills/intake/scientific/geomaster` — partial
166. `skills/intake/scientific/geopandas` — partial
167. `skills/intake/scientific/get-available-resources` — partial
168. `skills/intake/scientific/gtars` — partial
169. `skills/intake/scientific/histolab` — partial
170. `skills/intake/scientific/hypogenic` — partial
171. `skills/intake/scientific/lamindb` — partial
172. `skills/intake/scientific/liteparse` — partial
173. `skills/intake/scientific/mageck` — partial
174. `skills/intake/scientific/markdown-mermaid-writing` — partial
175. `skills/intake/scientific/matchms` — partial
176. `skills/intake/scientific/matlab` — partial
177. `skills/intake/scientific/networkx` — partial
178. `skills/intake/scientific/neurokit2` — partial
179. `skills/intake/scientific/neuropixels-analysis` — partial
180. `skills/intake/scientific/nextflow` — partial
181. `skills/intake/scientific/nmrglue` — partial
182. `skills/intake/scientific/nwb-conversion` — partial
183. `skills/intake/scientific/opentrons-integration` — partial
184. `skills/intake/scientific/pacsomatic` — partial
185. `skills/intake/scientific/pathml` — partial
186. `skills/intake/scientific/pennylane` — partial
187. `skills/intake/scientific/pi-agent` — partial
188. `skills/intake/scientific/polars` — partial
189. `skills/intake/scientific/polars-bio` — partial
190. `skills/intake/scientific/pptx-posters` — partial
191. `skills/intake/scientific/primer-design` — partial
192. `skills/intake/scientific/pufferlib` — partial
193. `skills/intake/scientific/pydeseq2` — partial
194. `skills/intake/scientific/pydicom` — partial
195. `skills/intake/scientific/pylabrobot` — partial
196. `skills/intake/scientific/pymatgen` — partial
197. `skills/intake/scientific/pymc` — partial
198. `skills/intake/scientific/pymoo` — partial
199. `skills/intake/scientific/pyopenms` — partial
200. `skills/intake/scientific/pysam` — partial
201. `skills/intake/scientific/pytdc` — partial
202. `skills/intake/scientific/pyzotero` — partial
203. `skills/intake/scientific/qiime2-amplicon` — partial
204. `skills/intake/scientific/qiskit` — partial
205. `skills/intake/scientific/qutip` — partial
206. `skills/intake/scientific/rdkit` — partial
207. `skills/intake/scientific/relion` — partial
208. `skills/intake/scientific/relsa-severity-assessment` — partial
209. `skills/intake/scientific/research-grants` — partial
210. `skills/intake/scientific/scanpy` — partial
211. `skills/intake/scientific/scientific-critical-thinking` — partial
212. `skills/intake/scientific/scientific-slides` — partial
213. `skills/intake/scientific/scientific-visualization` — partial
214. `skills/intake/scientific/scientific-writing` — partial
215. `skills/intake/scientific/scikit-bio` — partial
216. `skills/intake/scientific/scikit-learn` — partial
217. `skills/intake/scientific/scikit-survival` — partial
218. `skills/intake/scientific/scvelo` — partial
219. `skills/intake/scientific/scvi-tools` — partial
220. `skills/intake/scientific/seaborn` — partial
221. `skills/intake/scientific/shap` — partial
222. `skills/intake/scientific/simpy` — partial
223. `skills/intake/scientific/stable-baselines3` — partial
224. `skills/intake/scientific/statistical-analysis` — partial
225. `skills/intake/scientific/statistical-power` — partial
226. `skills/intake/scientific/statsmodels` — partial
227. `skills/intake/scientific/sympy` — partial
228. `skills/intake/scientific/tellurium` — partial
229. `skills/intake/scientific/tiledbvcf` — partial
230. `skills/intake/scientific/timesfm-forecasting` — partial
231. `skills/intake/scientific/torch-geometric` — partial
232. `skills/intake/scientific/torchdrug` — partial
233. `skills/intake/scientific/transformers` — partial
234. `skills/intake/scientific/umap-learn` — partial
235. `skills/intake/scientific/uncertainty-and-units` — partial
236. `skills/intake/scientific/vaex` — partial
237. `skills/intake/scientific/venue-templates` — partial
238. `skills/intake/scientific/waypoint-bio` — partial
239. `skills/intake/sagargupta/vision-skills` — partial
240. `skills/intake/sagargupta/agents-best-practices` — partial
241. `skills/intake/marketingskills/ab-testing` — partial
242. `skills/intake/marketingskills/ad-creative` — partial
243. `skills/intake/marketingskills/ads` — partial
244. `skills/intake/marketingskills/ai-seo` — partial
245. `skills/intake/marketingskills/analytics` — partial
246. `skills/intake/marketingskills/aso` — partial
247. `skills/intake/marketingskills/attribution` — partial
248. `skills/intake/marketingskills/churn-prevention` — partial
249. `skills/intake/marketingskills/co-marketing` — partial
250. `skills/intake/marketingskills/cold-email` — partial
251. `skills/intake/marketingskills/community-marketing` — partial
252. `skills/intake/marketingskills/competitor-profiling` — partial
253. `skills/intake/marketingskills/competitors` — partial
254. `skills/intake/marketingskills/content-strategy` — partial
255. `skills/intake/marketingskills/conversion-tracking` — partial
256. `skills/intake/marketingskills/copy-editing` — partial
257. `skills/intake/marketingskills/copywriting` — partial
258. `skills/intake/marketingskills/cro` — partial
259. `skills/intake/marketingskills/customer-research` — partial
260. `skills/intake/marketingskills/directory-submissions` — partial
261. `skills/intake/marketingskills/emails` — partial
262. `skills/intake/marketingskills/events` — partial
263. `skills/intake/marketingskills/free-tools` — partial
264. `skills/intake/marketingskills/image` — partial
265. `skills/intake/marketingskills/influencer-marketing` — partial
266. `skills/intake/marketingskills/launch` — partial
267. `skills/intake/marketingskills/lead-magnets` — partial
268. `skills/intake/marketingskills/link-building` — partial
269. `skills/intake/marketingskills/marketing-council` — partial
270. `skills/intake/marketingskills/marketing-ideas` — partial
271. `skills/intake/marketingskills/marketing-loops` — partial
272. `skills/intake/marketingskills/marketing-plan` — partial
273. `skills/intake/marketingskills/marketing-psychology` — partial
274. `skills/intake/marketingskills/offers` — partial
275. `skills/intake/marketingskills/onboarding` — partial
276. `skills/intake/marketingskills/paywalls` — partial
277. `skills/intake/marketingskills/popups` — partial
278. `skills/intake/marketingskills/pricing` — partial
279. `skills/intake/marketingskills/product-marketing` — partial
280. `skills/intake/marketingskills/programmatic-seo` — partial
281. `skills/intake/marketingskills/prospecting` — partial
282. `skills/intake/marketingskills/public-relations` — partial
283. `skills/intake/marketingskills/referrals` — partial
284. `skills/intake/marketingskills/reverse-engineer-marketing` — partial
285. `skills/intake/marketingskills/revops` — partial
286. `skills/intake/marketingskills/sales-enablement` — partial
287. `skills/intake/marketingskills/schema` — partial
288. `skills/intake/marketingskills/seo-audit` — partial
289. `skills/intake/marketingskills/signup` — partial
290. `skills/intake/marketingskills/site-architecture` — partial
291. `skills/intake/marketingskills/sms` — partial
292. `skills/intake/marketingskills/social` — partial
293. `skills/intake/marketingskills/video` — partial
294. `skills/intake/scientific/zarr-python` — partial
295. `skills/intake/scientific/biopython` — partial
296. `skills/intake/scientific/matplotlib` — partial
297. `skills/intake/sagargupta/agent-interface-design` — partial
298. `skills/intake/sagargupta/assumption-test` — partial
299. `skills/intake/sagargupta/blindspot-pass` — partial
300. `skills/intake/sagargupta/bom` — partial
301. `skills/intake/sagargupta/brainstorm-prototypes` — partial
302. `skills/intake/sagargupta/change-quiz` — partial
303. `skills/intake/sagargupta/clean-code-guard` — partial
304. `skills/intake/sagargupta/codex` — partial
305. `skills/intake/sagargupta/context-audit` — partial
306. `skills/intake/sagargupta/datasheets` — partial
307. `skills/intake/sagargupta/digikey` — partial
308. `skills/intake/sagargupta/docs-guard` — partial
309. `skills/intake/sagargupta/element14` — partial
310. `skills/intake/sagargupta/emc` — partial
311. `skills/intake/sagargupta/fable-domain` — partial
312. `skills/intake/sagargupta/fable-judge` — partial
313. `skills/intake/sagargupta/fable-loop` — partial
314. `skills/intake/sagargupta/fable-method` — partial
315. `skills/intake/sagargupta/game-build` — partial
316. `skills/intake/sagargupta/game-design` — partial
317. `skills/intake/sagargupta/game-qa` — partial
318. `skills/intake/sagargupta/implementation-notes` — partial
319. `skills/intake/sagargupta/implementation-plan` — partial
320. `skills/intake/sagargupta/interview-me` — partial
321. `skills/intake/sagargupta/ios-simulator-skill` — partial
322. `skills/intake/sagargupta/jlcpcb` — partial
323. `skills/intake/sagargupta/kicad` — partial
324. `skills/intake/sagargupta/lcsc` — partial
325. `skills/intake/sagargupta/mouser` — partial
326. `skills/intake/sagargupta/novel-game-analyze` — partial
327. `skills/intake/sagargupta/novel-to-game` — partial
328. `skills/intake/sagargupta/open-code-review` — partial
329. `skills/intake/sagargupta/open-code-review-delegate` — partial
330. `skills/intake/sagargupta/openqodex` — partial
331. `skills/intake/sagargupta/pavedpath-code` — partial
332. `skills/intake/sagargupta/pcbway` — partial
333. `skills/intake/sagargupta/pitch-packager` — partial
334. `skills/intake/sagargupta/ponytail` — partial
335. `skills/intake/sagargupta/ponytail-audit` — partial
336. `skills/intake/sagargupta/ponytail-debt` — partial
337. `skills/intake/sagargupta/ponytail-gain` — partial
338. `skills/intake/sagargupta/ponytail-help` — partial
339. `skills/intake/sagargupta/ponytail-review` — partial
340. `skills/intake/sagargupta/ponytail-task-to-pr` — partial
341. `skills/intake/sagargupta/progressive-disclosure` — partial
342. `skills/intake/sagargupta/rails-upgrade` — partial
343. `skills/intake/sagargupta/reference-hunt` — partial
344. `skills/intake/sagargupta/regression-proof` — partial
345. `skills/intake/sagargupta/spice` — partial
346. `skills/intake/sagargupta/test-blindspots` — partial
347. `skills/intake/sagargupta/test-guard` — partial
348. `skills/intake/sagargupta/upgrade-cleanup` — partial
349. `skills/intake/sagargupta/woo-guard` — partial
350. `skills/intake/sagargupta/wp-guard` — partial
351. `skills/intake/sagargupta/accessibility` — partial
352. `skills/intake/sagargupta/agent-brief` — partial
353. `skills/intake/sagargupta/architecture-feature-first` — partial
354. `skills/intake/sagargupta/armature-authoring` — partial
355. `skills/intake/sagargupta/audit` — partial
356. `skills/intake/sagargupta/bloc` — partial
357. `skills/intake/sagargupta/board-memo` — partial
358. `skills/intake/sagargupta/brief` — partial
359. `skills/intake/sagargupta/build` — partial
360. `skills/intake/sagargupta/build-or-not` — partial
361. `skills/intake/sagargupta/business-case` — partial
362. `skills/intake/sagargupta/code-as-policy` — partial
363. `skills/intake/sagargupta/connect` — partial
364. `skills/intake/sagargupta/context-tax-audit` — partial
365. `skills/intake/sagargupta/dart-3-updates` — partial
366. `skills/intake/sagargupta/dashboard` — partial
367. `skills/intake/sagargupta/debrief` — partial
368. `skills/intake/sagargupta/demo-prep` — partial
369. `skills/intake/sagargupta/discover` — partial
370. `skills/intake/sagargupta/docker-ros2-development` — partial
371. `skills/intake/sagargupta/earn-trust` — partial
372. `skills/intake/sagargupta/effective-dart` — partial
373. `skills/intake/sagargupta/engineering-change-descriptions` — partial
374. `skills/intake/sagargupta/engineering-code-review` — partial
375. `skills/intake/sagargupta/engineering-emergency-changes` — partial
376. `skills/intake/sagargupta/engineering-review-comments` — partial
377. `skills/intake/sagargupta/engineering-review-feedback` — partial
378. `skills/intake/sagargupta/engineering-small-prs` — partial
379. `skills/intake/sagargupta/evaluate` — partial
380. `skills/intake/sagargupta/evidence-first-review` — partial
381. `skills/intake/sagargupta/failure-repair` — partial
382. `skills/intake/sagargupta/fde` — partial
383. `skills/intake/sagargupta/fdeops-debug` — partial
384. `skills/intake/sagargupta/fdeops-review` — partial
385. `skills/intake/sagargupta/feedback` — partial
386. `skills/intake/sagargupta/firebase-ai` — partial
387. `skills/intake/sagargupta/firebase-analytics` — partial
388. `skills/intake/sagargupta/firebase-app-check` — partial
389. `skills/intake/sagargupta/firebase-auth` — partial
390. `skills/intake/sagargupta/firebase-cloud-firestore` — partial
391. `skills/intake/sagargupta/firebase-cloud-functions` — partial
392. `skills/intake/sagargupta/firebase-crashlytics` — partial
393. `skills/intake/sagargupta/firebase-data-connect` — partial
394. `skills/intake/sagargupta/firebase-database` — partial
395. `skills/intake/sagargupta/firebase-in-app-messaging` — partial
396. `skills/intake/sagargupta/firebase-messaging` — partial
397. `skills/intake/sagargupta/firebase-remote-config` — partial
398. `skills/intake/sagargupta/firebase-storage` — partial
399. `skills/intake/sagargupta/flutter-app-architecture` — partial
400. `skills/intake/sagargupta/flutter-best-practices` — partial
401. `skills/intake/sagargupta/flutter-change-notifier` — partial
402. `skills/intake/sagargupta/flutter-code-review` — partial
403. `skills/intake/sagargupta/flutter-errors` — partial
404. `skills/intake/sagargupta/flutter-pre-caching` — partial
405. `skills/intake/sagargupta/flutter-use-column-row-first` — partial
406. `skills/intake/sagargupta/flutterfire-configure` — partial
407. `skills/intake/sagargupta/generate-images-with-firebase-ai` — partial
408. `skills/intake/sagargupta/handoff` — partial
409. `skills/intake/sagargupta/handoff-doc` — partial
410. `skills/intake/sagargupta/harness-experiment` — partial
411. `skills/intake/sagargupta/imitation-learning` — partial
412. `skills/intake/sagargupta/inclusive-design` — partial
413. `skills/intake/sagargupta/independent-review` — partial
414. `skills/intake/sagargupta/ingest` — partial
415. `skills/intake/sagargupta/integrate` — partial
416. `skills/intake/sagargupta/isaac-sim` — partial
417. `skills/intake/sagargupta/lerobot` — partial
418. `skills/intake/sagargupta/lifting-loops` — partial
419. `skills/intake/sagargupta/long-command-check` — partial
420. `skills/intake/sagargupta/long-session-check` — partial
421. `skills/intake/sagargupta/magic-move-deck` — partial
422. `skills/intake/sagargupta/making-content` — partial
423. `skills/intake/sagargupta/mockito` — partial
424. `skills/intake/sagargupta/mocktail` — partial
425. `skills/intake/sagargupta/mujoco` — partial
426. `skills/intake/sagargupta/options` — partial
427. `skills/intake/sagargupta/patrol-e2e-testing` — partial
428. `skills/intake/sagargupta/physical-safety-protocol` — partial
429. `skills/intake/sagargupta/plan` — partial
430. `skills/intake/sagargupta/poc` — partial
431. `skills/intake/sagargupta/policy-monitoring` — partial
432. `skills/intake/sagargupta/policy-motion` — partial
433. `skills/intake/sagargupta/policy-perception` — partial
434. `skills/intake/sagargupta/pr-description` — partial
435. `skills/intake/sagargupta/pr-quiz` — partial
436. `skills/intake/sagargupta/pr-review` — partial
437. `skills/intake/sagargupta/pr-review-ci` — partial
438. `skills/intake/sagargupta/pr-review-tuning` — partial
439. `skills/intake/sagargupta/prioritize` — partial
440. `skills/intake/sagargupta/provider` — partial
441. `skills/intake/sagargupta/qa` — partial
442. `skills/intake/sagargupta/readout` — partial
443. `skills/intake/sagargupta/red-team` — partial
444. `skills/intake/sagargupta/req-design` — partial
445. `skills/intake/sagargupta/req-intake` — partial
446. `skills/intake/sagargupta/req-outcome` — partial
447. `skills/intake/sagargupta/req-prioritize` — partial
448. `skills/intake/sagargupta/req-ship` — partial
449. `skills/intake/sagargupta/req-track` — partial
450. `skills/intake/sagargupta/rescue` — partial
451. `skills/intake/sagargupta/revenuecat-testing` — partial
452. `skills/intake/sagargupta/review-capacity-check` — partial
453. `skills/intake/sagargupta/rig-onboarding` — partial
454. `skills/intake/sagargupta/riverpod` — partial
455. `skills/intake/sagargupta/robot-app-harness` — partial
456. `skills/intake/sagargupta/robot-bringup` — partial
457. `skills/intake/sagargupta/robot-data-quality` — partial
458. `skills/intake/sagargupta/robot-perception` — partial
459. `skills/intake/sagargupta/robot-reinforcement-learning` — partial
460. `skills/intake/sagargupta/robotics-design-patterns` — partial
461. `skills/intake/sagargupta/robotics-security` — partial
462. `skills/intake/sagargupta/robotics-software-principles` — partial
463. `skills/intake/sagargupta/robotics-testing` — partial
464. `skills/intake/sagargupta/rollback` — partial
465. `skills/intake/sagargupta/ros1` — partial
466. `skills/intake/sagargupta/ros2` — partial
467. `skills/intake/sagargupta/ros2-web-integration` — partial
468. `skills/intake/sagargupta/runbook` — partial
469. `skills/intake/sagargupta/scope` — partial
470. `skills/intake/sagargupta/score-use-cases` — partial
471. `skills/intake/sagargupta/ship` — partial
472. `skills/intake/sagargupta/step-structured-programs` — partial
473. `skills/intake/sagargupta/subagent-split-check` — partial
474. `skills/intake/sagargupta/switch-clients` — partial
475. `skills/intake/sagargupta/task-contracts` — partial
476. `skills/intake/sagargupta/taste-to-checks` — partial
477. `skills/intake/sagargupta/test-assumptions` — partial
478. `skills/intake/sagargupta/testing` — partial
479. `skills/intake/sagargupta/tool-budget-audit` — partial
480. `skills/intake/sagargupta/trajectory-review` — partial
481. `skills/intake/sagargupta/trial-evaluation` — partial
482. `skills/intake/sagargupta/what-breaks` — partial
483. `skills/intake/sagargupta/who-decides` — partial
484. `skills/intake/sagargupta/agent-builder` — partial
485. `skills/intake/sagargupta/aim` — partial
486. `skills/intake/sagargupta/architectural-analysis` — partial
487. `skills/intake/sagargupta/architectural-decision-record` — partial
488. `skills/intake/sagargupta/ask-matt` — partial
489. `skills/intake/sagargupta/autobahn` — partial
490. `skills/intake/sagargupta/automated-test-planning` — partial
491. `skills/intake/sagargupta/backprop` — partial
492. `skills/intake/sagargupta/claude-handoff` — partial
493. `skills/intake/sagargupta/code-overview` — partial
494. `skills/intake/sagargupta/code-overview-to-confluence` — partial
495. `skills/intake/sagargupta/code-walkthrough` — partial
496. `skills/intake/sagargupta/codebase-design` — partial
497. `skills/intake/sagargupta/coding-standard` — partial
498. `skills/intake/sagargupta/crossthink` — partial
499. `skills/intake/sagargupta/ddd-analysis` — partial
500. `skills/intake/sagargupta/debloat` — partial
501. `skills/intake/sagargupta/dedash` — partial
502. `skills/intake/sagargupta/dedot` — partial
503. `skills/intake/sagargupta/deid` — partial
504. `skills/intake/sagargupta/demock` — partial
505. `skills/intake/sagargupta/design-an-api` — partial
506. `skills/intake/sagargupta/detool` — partial
507. `skills/intake/sagargupta/diagnosing-bugs` — partial
508. `skills/intake/sagargupta/domain-modeling` — partial
509. `skills/intake/sagargupta/ea` — partial
510. `skills/intake/sagargupta/edit-for-readability` — partial
511. `skills/intake/sagargupta/elon` — partial
512. `skills/intake/sagargupta/explanation-guidance` — partial
513. `skills/intake/sagargupta/factchk` — partial
514. `skills/intake/sagargupta/gap-analysis` — partial
515. `skills/intake/sagargupta/git-guardrails-claude-code` — partial
516. `skills/intake/sagargupta/golang-benchmark` — partial
517. `skills/intake/sagargupta/golang-cli` — partial
518. `skills/intake/sagargupta/golang-code-style` — partial
519. `skills/intake/sagargupta/golang-concurrency` — partial
520. `skills/intake/sagargupta/golang-context` — partial
521. `skills/intake/sagargupta/golang-continuous-integration` — partial
522. `skills/intake/sagargupta/golang-data-structures` — partial
523. `skills/intake/sagargupta/golang-database` — partial
524. `skills/intake/sagargupta/golang-dependency-injection` — partial
525. `skills/intake/sagargupta/golang-dependency-management` — partial
526. `skills/intake/sagargupta/golang-design-patterns` — partial
527. `skills/intake/sagargupta/golang-documentation` — partial
528. `skills/intake/sagargupta/golang-error-handling` — partial
529. `skills/intake/sagargupta/golang-google-wire` — partial
530. `skills/intake/sagargupta/golang-gopls` — partial
531. `skills/intake/sagargupta/golang-graphql` — partial
532. `skills/intake/sagargupta/golang-grpc` — partial
533. `skills/intake/sagargupta/golang-how-to` — partial
534. `skills/intake/sagargupta/golang-lint` — partial
535. `skills/intake/sagargupta/golang-modernize` — partial
536. `skills/intake/sagargupta/golang-naming` — partial
537. `skills/intake/sagargupta/golang-observability` — partial
538. `skills/intake/sagargupta/golang-performance` — partial
539. `skills/intake/sagargupta/golang-pkg-go-dev` — partial
540. `skills/intake/sagargupta/golang-popular-libraries` — partial
541. `skills/intake/sagargupta/golang-project-layout` — partial
542. `skills/intake/sagargupta/golang-refactoring` — partial
543. `skills/intake/sagargupta/golang-safety` — partial
544. `skills/intake/sagargupta/golang-samber-do` — partial
545. `skills/intake/sagargupta/golang-samber-hot` — partial
546. `skills/intake/sagargupta/golang-samber-lo` — partial
547. `skills/intake/sagargupta/golang-samber-mo` — partial
548. `skills/intake/sagargupta/golang-samber-oops` — partial
549. `skills/intake/sagargupta/golang-samber-ro` — partial
550. `skills/intake/sagargupta/golang-samber-slog` — partial
551. `skills/intake/sagargupta/golang-security` — partial
552. `skills/intake/sagargupta/golang-spf13-cobra` — partial
553. `skills/intake/sagargupta/golang-spf13-viper` — partial
554. `skills/intake/sagargupta/golang-stay-updated` — partial
555. `skills/intake/sagargupta/golang-stretchr-testify` — partial
556. `skills/intake/sagargupta/golang-structs-interfaces` — partial
557. `skills/intake/sagargupta/golang-swagger` — partial
558. `skills/intake/sagargupta/golang-testing` — partial
559. `skills/intake/sagargupta/golang-troubleshooting` — partial
560. `skills/intake/sagargupta/golang-uber-dig` — partial
561. `skills/intake/sagargupta/golang-uber-fx` — partial
562. `skills/intake/sagargupta/grill-me` — partial
563. `skills/intake/sagargupta/grill-with-docs` — partial
564. `skills/intake/sagargupta/grilling` — partial
565. `skills/intake/sagargupta/guidance` — partial
566. `skills/intake/sagargupta/han-code-review` — partial
567. `skills/intake/sagargupta/han-feedback` — partial
568. `skills/intake/sagargupta/han-runbook` — partial
569. `skills/intake/sagargupta/hate` — partial
570. `skills/intake/sagargupta/html-summary` — partial
571. `skills/intake/sagargupta/implement` — partial
572. `skills/intake/sagargupta/implement-spec` — partial
573. `skills/intake/sagargupta/improve-codebase-architecture` — partial
574. `skills/intake/sagargupta/investigate` — partial
575. `skills/intake/sagargupta/investigate-to-confluence` — partial
576. `skills/intake/sagargupta/issue-triage` — partial
577. `skills/intake/sagargupta/iterative-plan-review` — partial
578. `skills/intake/sagargupta/labelchk` — partial
579. `skills/intake/sagargupta/loop-me` — partial
580. `skills/intake/sagargupta/macrothink` — partial
581. `skills/intake/sagargupta/mandela` — partial
582. `skills/intake/sagargupta/manual-test-planning` — partial
583. `skills/intake/sagargupta/markdown-to-confluence` — partial
584. `skills/intake/sagargupta/mattpocock-code-review` — partial
585. `skills/intake/sagargupta/mattpocock-handoff` — partial
586. `skills/intake/sagargupta/mattpocock-research` — partial
587. `skills/intake/sagargupta/mattpocock-tdd` — partial
588. `skills/intake/sagargupta/migrate-to-shoehorn` — partial
589. `skills/intake/sagargupta/modelchk` — partial
590. `skills/intake/sagargupta/multithink` — partial
591. `skills/intake/sagargupta/nba` — partial
592. `skills/intake/sagargupta/pairing` — partial
593. `skills/intake/sagargupta/paperthin` — partial
594. `skills/intake/sagargupta/perfect-docs` — partial
595. `skills/intake/sagargupta/plan-a-change` — partial
596. `skills/intake/sagargupta/plan-a-feature` — partial
597. `skills/intake/sagargupta/plan-a-feature-to-confluence` — partial
598. `skills/intake/sagargupta/plan-a-phased-build` — partial
599. `skills/intake/sagargupta/plan-implementation` — partial
600. `skills/intake/sagargupta/plan-work-items` — partial
601. `skills/intake/sagargupta/post-code-review-to-pr` — partial
602. `skills/intake/sagargupta/pr` — partial
603. `skills/intake/sagargupta/project-discovery` — partial
604. `skills/intake/sagargupta/project-documentation` — partial
605. `skills/intake/sagargupta/project-documentation-to-confluence` — partial
606. `skills/intake/sagargupta/prototype` — partial
607. `skills/intake/sagargupta/re0` — partial
608. `skills/intake/sagargupta/re0-git` — partial
609. `skills/intake/sagargupta/re0-import` — partial
610. `skills/intake/sagargupta/re0-loop` — partial
611. `skills/intake/sagargupta/re0-memo` — partial
612. `skills/intake/sagargupta/re0-merge` — partial
613. `skills/intake/sagargupta/re0-order` — partial
614. `skills/intake/sagargupta/re0-plan` — partial
615. `skills/intake/sagargupta/re0-readme` — partial
616. `skills/intake/sagargupta/re0-release` — partial
617. `skills/intake/sagargupta/re0-squash` — partial
618. `skills/intake/sagargupta/re0-style` — partial
619. `skills/intake/sagargupta/re0-tutorial` — partial
620. `skills/intake/sagargupta/re0-upgrade` — partial
621. `skills/intake/sagargupta/re0-watch` — partial
622. `skills/intake/sagargupta/re0-work` — partial
623. `skills/intake/sagargupta/re0-workflow` — partial
624. `skills/intake/sagargupta/readability-guidance` — partial
625. `skills/intake/sagargupta/readback` — partial
626. `skills/intake/sagargupta/recap0` — partial
627. `skills/intake/sagargupta/refactor` — partial
628. `skills/intake/sagargupta/research` — partial
629. `skills/intake/sagargupta/retro` — partial
630. `skills/intake/sagargupta/scaffold-exercises` — partial
631. `skills/intake/sagargupta/scopechk` — partial
632. `skills/intake/sagargupta/setup-matt-pocock-skills` — partial
633. `skills/intake/sagargupta/setup-ts-deep-modules` — partial
634. `skills/intake/sagargupta/shower` — partial
635. `skills/intake/sagargupta/sip` — partial
636. `skills/intake/sagargupta/skill-builder` — partial
637. `skills/intake/sagargupta/software-factory` — partial
638. `skills/intake/sagargupta/ssotize` — partial
639. `skills/intake/sagargupta/ssotize-local` — partial
640. `skills/intake/sagargupta/stakeholder-summary` — partial
641. `skills/intake/sagargupta/tdd` — partial
642. `skills/intake/sagargupta/teach` — partial
643. `skills/intake/sagargupta/to-questionnaire` — partial
644. `skills/intake/sagargupta/to-spec` — partial
645. `skills/intake/sagargupta/to-tickets` — partial
646. `skills/intake/sagargupta/triage` — partial
647. `skills/intake/sagargupta/update-pr-description` — partial
648. `skills/intake/sagargupta/wait-what` — partial
649. `skills/intake/sagargupta/wayfinder` — partial
650. `skills/intake/sagargupta/whychk` — partial
651. `skills/intake/sagargupta/wizard` — partial
652. `skills/intake/sagargupta/work-items-to-issues` — partial
653. `skills/intake/sagargupta/work-items-to-jira` — partial
654. `skills/intake/sagargupta/work-items-to-linear` — partial
655. `skills/intake/sagargupta/writing-beats` — partial
656. `skills/intake/sagargupta/writing-for-agents` — partial
657. `skills/intake/sagargupta/writing-fragments` — partial
658. `skills/intake/sagargupta/writing-shape` — partial
659. `skills/intake/sagargupta/add-aspire-to-blazor` — partial
660. `skills/intake/sagargupta/agents-installation` — partial
661. `skills/intake/sagargupta/agents-inventory` — partial
662. `skills/intake/sagargupta/agents-md` — partial
663. `skills/intake/sagargupta/agile-epic` — partial
664. `skills/intake/sagargupta/agile-feature` — partial
665. `skills/intake/sagargupta/agile-user-story` — partial
666. `skills/intake/sagargupta/analyzing-dotnet-performance` — partial
667. `skills/intake/sagargupta/android-tombstone-symbolication` — partial
668. `skills/intake/sagargupta/angular-architect` — partial
669. `skills/intake/sagargupta/api-designer` — partial
670. `skills/intake/sagargupta/apple-crash-symbolication` — partial
671. `skills/intake/sagargupta/architecture-adr-general` — partial
672. `skills/intake/sagargupta/architecture-designer` — partial
673. `skills/intake/sagargupta/architecture-diagrams` — partial
674. `skills/intake/sagargupta/arena` — partial
675. `skills/intake/sagargupta/assumption-analysis` — partial
676. `skills/intake/sagargupta/atlassian-mcp` — partial
677. `skills/intake/sagargupta/author-component` — partial
678. `skills/intake/sagargupta/automate-me` — partial
679. `skills/intake/sagargupta/autoplan` — partial
680. `skills/intake/sagargupta/benchmark` — partial
681. `skills/intake/sagargupta/benchmark-checklist` — partial
682. `skills/intake/sagargupta/benchmark-models` — partial
683. `skills/intake/sagargupta/binlog-failure-analysis` — partial
684. `skills/intake/sagargupta/binlog-generation` — partial
685. `skills/intake/sagargupta/blast-radius` — partial
686. `skills/intake/sagargupta/bro` — partial
687. `skills/intake/sagargupta/browse` — partial
688. `skills/intake/sagargupta/build-check` — partial
689. `skills/intake/sagargupta/build-parallelism` — partial
690. `skills/intake/sagargupta/build-perf-baseline` — partial
691. `skills/intake/sagargupta/build-perf-diagnostics` — partial
692. `skills/intake/sagargupta/canary` — partial
693. `skills/intake/sagargupta/captain` — partial
694. `skills/intake/sagargupta/careful` — partial
695. `skills/intake/sagargupta/chaos-engineer` — partial
696. `skills/intake/sagargupta/check-bin-obj-clash` — partial
697. `skills/intake/sagargupta/ci-audit` — partial
698. `skills/intake/sagargupta/cli-developer` — partial
699. `skills/intake/sagargupta/cloud-architect` — partial
700. `skills/intake/sagargupta/clr-activation-debugging` — partial
701. `skills/intake/sagargupta/code-documenter` — partial
702. `skills/intake/sagargupta/code-reviewer` — partial
703. `skills/intake/sagargupta/collect-user-input` — partial
704. `skills/intake/sagargupta/commands-installation` — partial
705. `skills/intake/sagargupta/commands-inventory` — partial
706. `skills/intake/sagargupta/configure-auth` — partial
707. `skills/intake/sagargupta/context-mapping` — partial
708. `skills/intake/sagargupta/context-restore` — partial
709. `skills/intake/sagargupta/context-save` — partial
710. `skills/intake/sagargupta/convert-blazor-server-to-webapp` — partial
711. `skills/intake/sagargupta/convert-to-cpm` — partial
712. `skills/intake/sagargupta/coordinate-components` — partial
713. `skills/intake/sagargupta/copy-to-output-directory` — partial
714. `skills/intake/sagargupta/correct` — partial
715. `skills/intake/sagargupta/cpp-pro` — partial
716. `skills/intake/sagargupta/create-blazor-project` — partial
717. `skills/intake/sagargupta/create-datadriven-aspnetcore` — partial
718. `skills/intake/sagargupta/create-formal-verification-skill` — partial
719. `skills/intake/sagargupta/create-verification-skill` — partial
720. `skills/intake/sagargupta/csharp-developer` — partial
721. `skills/intake/sagargupta/csharp-expert` — partial
722. `skills/intake/sagargupta/csharp-refactoring` — partial
723. `skills/intake/sagargupta/csharp-scripts` — partial
724. `skills/intake/sagargupta/database-optimizer` — partial
725. `skills/intake/sagargupta/debugging-wizard` — partial
726. `skills/intake/sagargupta/design-atdd` — partial
727. `skills/intake/sagargupta/design-avoid-breaking-changes` — partial
728. `skills/intake/sagargupta/design-bdd` — partial
729. `skills/intake/sagargupta/design-consultation` — partial
730. `skills/intake/sagargupta/design-feature-toggles` — partial
731. `skills/intake/sagargupta/design-hamburger-method` — partial
732. `skills/intake/sagargupta/design-html` — partial
733. `skills/intake/sagargupta/design-motion` — partial
734. `skills/intake/sagargupta/design-parallel-change` — partial
735. `skills/intake/sagargupta/design-review` — partial
736. `skills/intake/sagargupta/design-shotgun` — partial
737. `skills/intake/sagargupta/design-simple-rules` — partial
738. `skills/intake/sagargupta/design-taste` — partial
739. `skills/intake/sagargupta/design-tdd` — partial
740. `skills/intake/sagargupta/design-two-steps-methods` — partial
741. `skills/intake/sagargupta/deslop-shared-libs` — partial
742. `skills/intake/sagargupta/devex-review` — partial
743. `skills/intake/sagargupta/devops-engineer` — partial
744. `skills/intake/sagargupta/diagram` — partial
745. `skills/intake/sagargupta/digital-twin` — partial
746. `skills/intake/sagargupta/directory-build-organization` — partial
747. `skills/intake/sagargupta/django-expert` — partial
748. `skills/intake/sagargupta/django-storages-s3` — partial
749. `skills/intake/sagargupta/document-generate` — partial
750. `skills/intake/sagargupta/document-release` — partial
751. `skills/intake/sagargupta/dotnet-aot-compat` — partial
752. `skills/intake/sagargupta/dotnet-breaking-changes` — partial
753. `skills/intake/sagargupta/dotnet-core-expert` — partial
754. `skills/intake/sagargupta/dotnet-maui-doctor` — partial
755. `skills/intake/sagargupta/dotnet-pinvoke` — partial
756. `skills/intake/sagargupta/dotnet-test-runner` — partial
757. `skills/intake/sagargupta/dotnet-testability` — partial
758. `skills/intake/sagargupta/dotnet-trace-collect` — partial
759. `skills/intake/sagargupta/dotnet-webapi` — partial
760. `skills/intake/sagargupta/dump-collect` — partial
761. `skills/intake/sagargupta/eliminate-redundant-restores` — partial
762. `skills/intake/sagargupta/embedded-systems` — partial
763. `skills/intake/sagargupta/eval-performance` — partial
764. `skills/intake/sagargupta/eval-plan` — partial
765. `skills/intake/sagargupta/exp-mock-usage-analysis` — partial
766. `skills/intake/sagargupta/exp-test-maintainability` — partial
767. `skills/intake/sagargupta/extension-points` — partial
768. `skills/intake/sagargupta/fastapi-expert` — partial
769. `skills/intake/sagargupta/feature-forge` — partial
770. `skills/intake/sagargupta/fetch-and-send-data` — partial
771. `skills/intake/sagargupta/figure-it-out` — partial
772. `skills/intake/sagargupta/find-repeated-work-within-one-build` — partial
773. `skills/intake/sagargupta/fine-tuning-expert` — partial
774. `skills/intake/sagargupta/firebase-expert` — partial
775. `skills/intake/sagargupta/flask-expert` — partial
776. `skills/intake/sagargupta/flutter-expert` — partial
777. `skills/intake/sagargupta/frameworks-micronaut-core` — partial
778. `skills/intake/sagargupta/frameworks-micronaut-create-project` — partial
779. `skills/intake/sagargupta/frameworks-micronaut-data` — partial
780. `skills/intake/sagargupta/frameworks-micronaut-db-migrations-flyway` — partial
781. `skills/intake/sagargupta/frameworks-micronaut-jdbc` — partial
782. `skills/intake/sagargupta/frameworks-micronaut-kafka` — partial
783. `skills/intake/sagargupta/frameworks-micronaut-mongodb` — partial
784. `skills/intake/sagargupta/frameworks-micronaut-mongodb-migrations-mongock` — partial
785. `skills/intake/sagargupta/frameworks-micronaut-rest` — partial
786. `skills/intake/sagargupta/frameworks-micronaut-security` — partial
787. `skills/intake/sagargupta/frameworks-micronaut-testing-acceptance-tests` — partial
788. `skills/intake/sagargupta/frameworks-micronaut-testing-integration-tests` — partial
789. `skills/intake/sagargupta/frameworks-micronaut-testing-unit-tests` — partial
790. `skills/intake/sagargupta/frameworks-micronaut-validation` — partial
791. `skills/intake/sagargupta/frameworks-quarkus-core` — partial
792. `skills/intake/sagargupta/frameworks-quarkus-create-project` — partial
793. `skills/intake/sagargupta/frameworks-quarkus-db-migrations-flyway` — partial
794. `skills/intake/sagargupta/frameworks-quarkus-jdbc` — partial
795. `skills/intake/sagargupta/frameworks-quarkus-kafka` — partial
796. `skills/intake/sagargupta/frameworks-quarkus-mongodb` — partial
797. `skills/intake/sagargupta/frameworks-quarkus-mongodb-migrations-mongock` — partial
798. `skills/intake/sagargupta/frameworks-quarkus-panache` — partial
799. `skills/intake/sagargupta/frameworks-quarkus-rest` — partial
800. `skills/intake/sagargupta/frameworks-quarkus-security` — partial
801. `skills/intake/sagargupta/frameworks-quarkus-testing-acceptance-tests` — partial
802. `skills/intake/sagargupta/frameworks-quarkus-testing-integration-tests` — partial
803. `skills/intake/sagargupta/frameworks-quarkus-testing-unit-tests` — partial
804. `skills/intake/sagargupta/frameworks-quarkus-validation` — partial
805. `skills/intake/sagargupta/frameworks-spring-boot-core` — partial
806. `skills/intake/sagargupta/frameworks-spring-boot-create-project` — partial
807. `skills/intake/sagargupta/frameworks-spring-boot-modulith` — partial
808. `skills/intake/sagargupta/frameworks-spring-boot-rest` — partial
809. `skills/intake/sagargupta/frameworks-spring-boot-security` — partial
810. `skills/intake/sagargupta/frameworks-spring-boot-testing-acceptance-tests` — partial
811. `skills/intake/sagargupta/frameworks-spring-boot-testing-integration-tests` — partial
812. `skills/intake/sagargupta/frameworks-spring-boot-testing-unit-tests` — partial
813. `skills/intake/sagargupta/frameworks-spring-boot-validation` — partial
814. `skills/intake/sagargupta/frameworks-spring-data-jdbc` — partial
815. `skills/intake/sagargupta/frameworks-spring-db-migrations-flyway` — partial
816. `skills/intake/sagargupta/frameworks-spring-jdbc` — partial
817. `skills/intake/sagargupta/frameworks-spring-kafka` — partial
818. `skills/intake/sagargupta/frameworks-spring-mongodb` — partial
819. `skills/intake/sagargupta/frameworks-spring-mongodb-migrations-mongock` — partial
820. `skills/intake/sagargupta/freeze` — partial
821. `skills/intake/sagargupta/fullstack-guardian` — partial
822. `skills/intake/sagargupta/fullstack-security-reviewer` — partial
823. `skills/intake/sagargupta/game-developer` — partial
824. `skills/intake/sagargupta/golang-pro` — partial
825. `skills/intake/sagargupta/graphql-architect` — partial
826. `skills/intake/sagargupta/gstack` — partial
827. `skills/intake/sagargupta/gstack-codex` — partial
828. `skills/intake/sagargupta/gstack-qa` — partial
829. `skills/intake/sagargupta/gstack-retro` — partial
830. `skills/intake/sagargupta/gstack-ship` — partial
831. `skills/intake/sagargupta/gstack-upgrade` — partial
832. `skills/intake/sagargupta/guard` — partial
833. `skills/intake/sagargupta/hackernews-frontpage` — partial
834. `skills/intake/sagargupta/health` — partial
835. `skills/intake/sagargupta/how` — partial
836. `skills/intake/sagargupta/in-your-own-words` — partial
837. `skills/intake/sagargupta/including-generated-files` — partial
838. `skills/intake/sagargupta/incremental-build` — partial
839. `skills/intake/sagargupta/interrogate` — partial
840. `skills/intake/sagargupta/ios-clean` — partial
841. `skills/intake/sagargupta/ios-design-review` — partial
842. `skills/intake/sagargupta/ios-fix` — partial
843. `skills/intake/sagargupta/ios-qa` — partial
844. `skills/intake/sagargupta/ios-sync` — partial
845. `skills/intake/sagargupta/item-management` — partial
846. `skills/intake/sagargupta/java-architect` — partial
847. `skills/intake/sagargupta/java-concurrency` — partial
848. `skills/intake/sagargupta/java-data-oriented-programming` — partial
849. `skills/intake/sagargupta/java-design-patterns` — partial
850. `skills/intake/sagargupta/java-documentation` — partial
851. `skills/intake/sagargupta/java-exception-handling` — partial
852. `skills/intake/sagargupta/java-functional-exception-handling` — partial
853. `skills/intake/sagargupta/java-functional-programming` — partial
854. `skills/intake/sagargupta/java-generics` — partial
855. `skills/intake/sagargupta/java-maven-best-practices` — partial
856. `skills/intake/sagargupta/java-maven-dependencies` — partial
857. `skills/intake/sagargupta/java-maven-documentation` — partial
858. `skills/intake/sagargupta/java-maven-plugins` — partial
859. `skills/intake/sagargupta/java-maven-search` — partial
860. `skills/intake/sagargupta/java-object-oriented-design` — partial
861. `skills/intake/sagargupta/java-observability-logging` — partial
862. `skills/intake/sagargupta/java-observability-metrics-micrometer` — partial
863. `skills/intake/sagargupta/java-observability-tracing-opentelemetry` — partial
864. `skills/intake/sagargupta/java-performance-gatling` — partial
865. `skills/intake/sagargupta/java-performance-jmeter` — partial
866. `skills/intake/sagargupta/java-profiling-analyze` — partial
867. `skills/intake/sagargupta/java-profiling-detect` — partial
868. `skills/intake/sagargupta/java-profiling-refactor` — partial
869. `skills/intake/sagargupta/java-profiling-verify` — partial
870. `skills/intake/sagargupta/java-refactoring-high-performance` — partial
871. `skills/intake/sagargupta/java-refactoring-with-modern-features` — partial
872. `skills/intake/sagargupta/java-secure-coding` — partial
873. `skills/intake/sagargupta/java-testing-acceptance-tests` — partial
874. `skills/intake/sagargupta/java-testing-integration-testing` — partial
875. `skills/intake/sagargupta/java-testing-strategies` — partial
876. `skills/intake/sagargupta/java-testing-unit-testing` — partial
877. `skills/intake/sagargupta/java-type-design` — partial
878. `skills/intake/sagargupta/javascript-pro` — partial
879. `skills/intake/sagargupta/ketchup` — partial
880. `skills/intake/sagargupta/ketchup-video` — partial
881. `skills/intake/sagargupta/kotlin-specialist` — partial
882. `skills/intake/sagargupta/kubernetes-specialist` — partial
883. `skills/intake/sagargupta/land-and-deploy` — partial
884. `skills/intake/sagargupta/landing-report` — partial
885. `skills/intake/sagargupta/laravel-specialist` — partial
886. `skills/intake/sagargupta/learn` — partial
887. `skills/intake/sagargupta/legacy-modernizer` — partial
888. `skills/intake/sagargupta/maintain-formal-verification-skill` — partial
889. `skills/intake/sagargupta/maintain-verification-skill` — partial
890. `skills/intake/sagargupta/make-bot-ui` — partial
891. `skills/intake/sagargupta/make-pdf` — partial
892. `skills/intake/sagargupta/maui-app-lifecycle` — partial
893. `skills/intake/sagargupta/maui-collectionview` — partial
894. `skills/intake/sagargupta/maui-data-binding` — partial
895. `skills/intake/sagargupta/maui-dependency-injection` — partial
896. `skills/intake/sagargupta/maui-safe-area` — partial
897. `skills/intake/sagargupta/maui-shell-navigation` — partial
898. `skills/intake/sagargupta/maui-theming` — partial
899. `skills/intake/sagargupta/mcp-developer` — partial
900. `skills/intake/sagargupta/merge-queue` — partial
901. `skills/intake/sagargupta/microbenchmarking` — partial
902. `skills/intake/sagargupta/microservices-architect` — partial
903. `skills/intake/sagargupta/migrate-dotnet10-to-dotnet11` — partial
904. `skills/intake/sagargupta/migrate-dotnet8-to-dotnet9` — partial
905. `skills/intake/sagargupta/migrate-dotnet9-to-dotnet10` — partial
906. `skills/intake/sagargupta/migrate-mstest-v1v2-to-v3` — partial
907. `skills/intake/sagargupta/migrate-mstest-v3-to-v4` — partial
908. `skills/intake/sagargupta/migrate-nullable-references` — partial
909. `skills/intake/sagargupta/migrate-nunit-to-mstest` — partial
910. `skills/intake/sagargupta/migrate-runsettings-to-testconfig` — partial
911. `skills/intake/sagargupta/migrate-vstest-to-mtp` — partial
912. `skills/intake/sagargupta/migrate-xunit-to-mstest` — partial
913. `skills/intake/sagargupta/migrate-xunit-to-xunit-v3` — partial
914. `skills/intake/sagargupta/ml-pipeline` — partial
915. `skills/intake/sagargupta/modernize` — partial
916. `skills/intake/sagargupta/monitoring-expert` — partial
917. `skills/intake/sagargupta/msbuild` — partial
918. `skills/intake/sagargupta/msbuild-antipatterns` — partial
919. `skills/intake/sagargupta/msbuild-modernization` — partial
920. `skills/intake/sagargupta/nestjs-expert` — partial
921. `skills/intake/sagargupta/nextjs-developer` — partial
922. `skills/intake/sagargupta/no-comments` — partial
923. `skills/intake/sagargupta/no-prose` — partial
924. `skills/intake/sagargupta/nuget-trusted-publishing` — partial
925. `skills/intake/sagargupta/nuxt-expert` — partial
926. `skills/intake/sagargupta/office-hours` — partial
927. `skills/intake/sagargupta/open-gstack-browser` — partial
928. `skills/intake/sagargupta/optimizing-ef-core-queries` — partial
929. `skills/intake/sagargupta/pair-agent` — partial
930. `skills/intake/sagargupta/pandas-pro` — partial
931. `skills/intake/sagargupta/php-pro` — partial
932. `skills/intake/sagargupta/plan-ceo-review` — partial
933. `skills/intake/sagargupta/plan-design-review` — partial
934. `skills/intake/sagargupta/plan-devex-review` — partial
935. `skills/intake/sagargupta/plan-eng-review` — partial
936. `skills/intake/sagargupta/plan-tune` — partial
937. `skills/intake/sagargupta/plan-ui-change` — partial
938. `skills/intake/sagargupta/planning-azure-devops` — partial
939. `skills/intake/sagargupta/planning-github-issues` — partial
940. `skills/intake/sagargupta/planning-jira` — partial
941. `skills/intake/sagargupta/planning-openspec` — partial
942. `skills/intake/sagargupta/planning-plan-mode` — partial
943. `skills/intake/sagargupta/playwright-expert` — partial
944. `skills/intake/sagargupta/playwright-recording-processor` — partial
945. `skills/intake/sagargupta/port` — partial
946. `skills/intake/sagargupta/postgres-pro` — partial
947. `skills/intake/sagargupta/poteto-help` — partial
948. `skills/intake/sagargupta/poteto-mode` — partial
949. `skills/intake/sagargupta/principle-attack-the-premise` — partial
950. `skills/intake/sagargupta/principle-boundary-discipline` — partial
951. `skills/intake/sagargupta/principle-build-the-lever` — partial
952. `skills/intake/sagargupta/principle-encode-lessons-in-structure` — partial
953. `skills/intake/sagargupta/principle-exhaust-the-design-space` — partial
954. `skills/intake/sagargupta/principle-experience-first` — partial
955. `skills/intake/sagargupta/principle-explain-the-number` — partial
956. `skills/intake/sagargupta/principle-fix-root-causes` — partial
957. `skills/intake/sagargupta/principle-foundational-thinking` — partial
958. `skills/intake/sagargupta/principle-guard-the-context-window` — partial
959. `skills/intake/sagargupta/principle-laziness-protocol` — partial
960. `skills/intake/sagargupta/principle-make-operations-idempotent` — partial
961. `skills/intake/sagargupta/principle-migrate-callers-then-delete-legacy-apis` — partial
962. `skills/intake/sagargupta/principle-minimize-reader-load` — partial
963. `skills/intake/sagargupta/principle-model-the-domain` — partial
964. `skills/intake/sagargupta/principle-never-block-on-the-human` — partial
965. `skills/intake/sagargupta/principle-outcome-oriented-execution` — partial
966. `skills/intake/sagargupta/principle-prove-it-works` — partial
967. `skills/intake/sagargupta/principle-redesign-from-first-principles` — partial
968. `skills/intake/sagargupta/principle-separate-before-serializing-shared-state` — partial
969. `skills/intake/sagargupta/principle-sequence-verifiable-units` — partial
970. `skills/intake/sagargupta/principle-subtract-before-you-add` — partial
971. `skills/intake/sagargupta/principle-test-behavior-not-implementation` — partial
972. `skills/intake/sagargupta/principle-type-system-discipline` — partial
973. `skills/intake/sagargupta/problem-framing` — partial
974. `skills/intake/sagargupta/process-api-net11` — partial
975. `skills/intake/sagargupta/prompt-engineer` — partial
976. `skills/intake/sagargupta/property-patterns` — partial
977. `skills/intake/sagargupta/pstack-architect` — partial
978. `skills/intake/sagargupta/pstack-tdd` — partial
979. `skills/intake/sagargupta/pstack-teach` — partial
980. `skills/intake/sagargupta/python-pro` — partial
981. `skills/intake/sagargupta/qa-only` — partial
982. `skills/intake/sagargupta/quality-attribute-discovery` — partial
983. `skills/intake/sagargupta/rag-architect` — partial
984. `skills/intake/sagargupta/rails-expert` — partial
985. `skills/intake/sagargupta/react-expert` — partial
986. `skills/intake/sagargupta/react-native-expert` — partial
987. `skills/intake/sagargupta/recall` — partial
988. `skills/intake/sagargupta/reflect` — partial
989. `skills/intake/sagargupta/reframe` — partial
990. `skills/intake/sagargupta/regulations-dora` — partial
991. `skills/intake/sagargupta/regulations-eu-ai-act` — partial
992. `skills/intake/sagargupta/regulations-eu-cyber-resilience-act` — partial
993. `skills/intake/sagargupta/regulations-eu-data-act` — partial
994. `skills/intake/sagargupta/regulations-eu-digital-markets-act` — partial
995. `skills/intake/sagargupta/regulations-eu-digital-services-act` — partial
996. `skills/intake/sagargupta/regulations-eu-market-abuse-regulation` — partial
997. `skills/intake/sagargupta/regulations-eu-mifid-ii` — partial
998. `skills/intake/sagargupta/regulations-eu-nis2` — partial
999. `skills/intake/sagargupta/regulations-eu-product-liability-directive` — partial
1000. `skills/intake/sagargupta/regulations-gdpr` — partial
1001. `skills/intake/sagargupta/regulations-iso-25010` — partial
1002. `skills/intake/sagargupta/regulations-iso-42001` — partial
1003. `skills/intake/sagargupta/reproduce-and-fix-issues` — partial
1004. `skills/intake/sagargupta/resolve-project-references` — partial
1005. `skills/intake/sagargupta/review` — partial
1006. `skills/intake/sagargupta/root-cause-analysis` — partial
1007. `skills/intake/sagargupta/runaway-stopper` — partial
1008. `skills/intake/sagargupta/rust-engineer` — partial
1009. `skills/intake/sagargupta/salesforce-developer` — partial
1010. `skills/intake/sagargupta/scrape` — partial
1011. `skills/intake/sagargupta/secure-code-guardian` — partial
1012. `skills/intake/sagargupta/setup-benny` — partial
1013. `skills/intake/sagargupta/setup-browser-cookies` — partial
1014. `skills/intake/sagargupta/setup-deploy` — partial
1015. `skills/intake/sagargupta/setup-gbrain` — partial
1016. `skills/intake/sagargupta/setup-local-sdk` — partial
1017. `skills/intake/sagargupta/setup-pstack` — partial
1018. `skills/intake/sagargupta/sharpen` — partial
1019. `skills/intake/sagargupta/shopify-expert` — partial
1020. `skills/intake/sagargupta/show-me-your-work` — partial
1021. `skills/intake/sagargupta/skillify` — partial
1022. `skills/intake/sagargupta/skills-inventory` — partial
1023. `skills/intake/sagargupta/spark-engineer` — partial
1024. `skills/intake/sagargupta/spec` — partial
1025. `skills/intake/sagargupta/spec-miner` — partial
1026. `skills/intake/sagargupta/spring-boot-engineer` — partial
1027. `skills/intake/sagargupta/sql-pro` — partial
1028. `skills/intake/sagargupta/sre-engineer` — partial
1029. `skills/intake/sagargupta/statechart` — partial
1030. `skills/intake/sagargupta/support-prerendering` — partial
1031. `skills/intake/sagargupta/swarm` — partial
1032. `skills/intake/sagargupta/swift-expert` — partial
1033. `skills/intake/sagargupta/sync-gbrain` — partial
1034. `skills/intake/sagargupta/system-text-json-net11` — partial
1035. `skills/intake/sagargupta/target-authoring` — partial
1036. `skills/intake/sagargupta/technical-writing` — partial
1037. `skills/intake/sagargupta/technologies-containers-docker` — partial
1038. `skills/intake/sagargupta/technologies-fuzzing-testing` — partial
1039. `skills/intake/sagargupta/technologies-hexagonal-architecture` — partial
1040. `skills/intake/sagargupta/technologies-nosql-mongodb` — partial
1041. `skills/intake/sagargupta/technologies-openapi` — partial
1042. `skills/intake/sagargupta/technologies-sql` — partial
1043. `skills/intake/sagargupta/technologies-wiremock` — partial
1044. `skills/intake/sagargupta/technology-selection` — partial
1045. `skills/intake/sagargupta/template-authoring` — partial
1046. `skills/intake/sagargupta/template-comparison` — partial
1047. `skills/intake/sagargupta/template-discovery` — partial
1048. `skills/intake/sagargupta/template-instantiation` — partial
1049. `skills/intake/sagargupta/template-smart-defaults` — partial
1050. `skills/intake/sagargupta/template-validation` — partial
1051. `skills/intake/sagargupta/terraform-engineer` — partial
1052. `skills/intake/sagargupta/test-audit` — partial
1053. `skills/intake/sagargupta/test-authoring` — partial
1054. `skills/intake/sagargupta/test-evidence` — partial
1055. `skills/intake/sagargupta/test-master` — partial
1056. `skills/intake/sagargupta/test-review` — partial
1057. `skills/intake/sagargupta/the-fool` — partial
1058. `skills/intake/sagargupta/thread-abort-migration` — partial
1059. `skills/intake/sagargupta/ticket-guard` — partial
1060. `skills/intake/sagargupta/triage-issue-reports` — partial
1061. `skills/intake/sagargupta/troubleshoot-binlog-mcp` — partial
1062. `skills/intake/sagargupta/typescript-best-practices` — partial
1063. `skills/intake/sagargupta/typescript-pro` — partial
1064. `skills/intake/sagargupta/ubicloud` — partial
1065. `skills/intake/sagargupta/unfreeze` — partial
1066. `skills/intake/sagargupta/unslop` — partial
1067. `skills/intake/sagargupta/use-igniteui-blazor` — partial
1068. `skills/intake/sagargupta/use-js-interop` — partial
1069. `skills/intake/sagargupta/vectorization` — partial
1070. `skills/intake/sagargupta/vue-expert` — partial
1071. `skills/intake/sagargupta/vue-expert-js` — partial
1072. `skills/intake/sagargupta/websocket-engineer` — partial
1073. `skills/intake/sagargupta/why` — partial
1074. `skills/intake/sagargupta/winforms-expert` — partial
1075. `skills/intake/sagargupta/wordpress-pro` — partial
1076. `skills/intake/sagargupta/write-skill` — partial
1077. `skills/intake/sagargupta/a-philosophy-of-software-design` — partial
1078. `skills/intake/sagargupta/accessibility-engineering` — partial
1079. `skills/intake/sagargupta/accessibility-skill` — partial
1080. `skills/intake/sagargupta/addy-interview-me` — partial
1081. `skills/intake/sagargupta/addy-test-driven-development` — partial
1082. `skills/intake/sagargupta/aegis-brainstorming` — partial
1083. `skills/intake/sagargupta/aegis-dispatching-parallel-agents` — partial
1084. `skills/intake/sagargupta/aegis-executing-plans` — partial
1085. `skills/intake/sagargupta/aegis-finishing-a-development-branch` — partial
1086. `skills/intake/sagargupta/aegis-receiving-code-review` — partial
1087. `skills/intake/sagargupta/aegis-requesting-code-review` — partial
1088. `skills/intake/sagargupta/aegis-subagent-driven-development` — partial
1089. `skills/intake/sagargupta/aegis-systematic-debugging` — partial
1090. `skills/intake/sagargupta/aegis-test-driven-development` — partial
1091. `skills/intake/sagargupta/aegis-using-git-worktrees` — partial
1092. `skills/intake/sagargupta/aegis-verification-before-completion` — partial
1093. `skills/intake/sagargupta/aegis-writing-plans` — partial
1094. `skills/intake/sagargupta/aegis-writing-skills` — partial
1095. `skills/intake/sagargupta/agent-testing-checks-skill` — partial
1096. `skills/intake/sagargupta/ai-based-api` — partial
1097. `skills/intake/sagargupta/airunway-aks-setup` — partial
1098. `skills/intake/sagargupta/aks-cost-optimization` — partial
1099. `skills/intake/sagargupta/aks-gpu-inference` — partial
1100. `skills/intake/sagargupta/aks-known-issues` — partial
1101. `skills/intake/sagargupta/aks-network-capture` — partial
1102. `skills/intake/sagargupta/aks-troubleshooting` — partial
1103. `skills/intake/sagargupta/android-ui-check` — partial
1104. `skills/intake/sagargupta/anti-entropy-governance` — partial
1105. `skills/intake/sagargupta/api-analyzer` — partial
1106. `skills/intake/sagargupta/api-and-interface-design` — partial
1107. `skills/intake/sagargupta/api-compliance` — partial
1108. `skills/intake/sagargupta/api-documentation` — partial
1109. `skills/intake/sagargupta/api-gateway` — partial
1110. `skills/intake/sagargupta/api-health-monitoring` — partial
1111. `skills/intake/sagargupta/api-inference-from-files` — partial
1112. `skills/intake/sagargupta/api-integration-helper` — partial
1113. `skills/intake/sagargupta/api-mocking` — partial
1114. `skills/intake/sagargupta/api-ratelimit-helper` — partial
1115. `skills/intake/sagargupta/api-sdk-generator` — partial
1116. `skills/intake/sagargupta/api-security-patterns` — partial
1117. `skills/intake/sagargupta/api-to-testcase-generator` — partial
1118. `skills/intake/sagargupta/api-versioning-helper` — partial
1119. `skills/intake/sagargupta/appinsights-instrumentation` — partial
1120. `skills/intake/sagargupta/appium-skill` — partial
1121. `skills/intake/sagargupta/applitools-migration-skill` — partial
1122. `skills/intake/sagargupta/apply-findings` — partial
1123. `skills/intake/sagargupta/asc-ad-hoc-distribution` — partial
1124. `skills/intake/sagargupta/asc-analytics-reports` — partial
1125. `skills/intake/sagargupta/asc-app-create-ui` — partial
1126. `skills/intake/sagargupta/asc-apple-ads` — partial
1127. `skills/intake/sagargupta/asc-aso-audit` — partial
1128. `skills/intake/sagargupta/asc-build-lifecycle` — partial
1129. `skills/intake/sagargupta/asc-cli-usage` — partial
1130. `skills/intake/sagargupta/asc-crash-triage` — partial
1131. `skills/intake/sagargupta/asc-id-resolver` — partial
1132. `skills/intake/sagargupta/asc-in-app-events` — partial
1133. `skills/intake/sagargupta/asc-localize-metadata` — partial
1134. `skills/intake/sagargupta/asc-metadata-sync` — partial
1135. `skills/intake/sagargupta/asc-notarization` — partial
1136. `skills/intake/sagargupta/asc-ppp-pricing` — partial
1137. `skills/intake/sagargupta/asc-release-flow` — partial
1138. `skills/intake/sagargupta/asc-revenuecat-catalog-sync` — partial
1139. `skills/intake/sagargupta/asc-screenshot-resize` — partial
1140. `skills/intake/sagargupta/asc-shots-pipeline` — partial
1141. `skills/intake/sagargupta/asc-signing-setup` — partial
1142. `skills/intake/sagargupta/asc-submission-health` — partial
1143. `skills/intake/sagargupta/asc-subscription-localization` — partial
1144. `skills/intake/sagargupta/asc-testflight-orchestration` — partial
1145. `skills/intake/sagargupta/asc-wall-submit` — partial
1146. `skills/intake/sagargupta/asc-whats-new-writer` — partial
1147. `skills/intake/sagargupta/asc-workflow` — partial
1148. `skills/intake/sagargupta/asc-xcode-build` — partial
1149. `skills/intake/sagargupta/assess-observability-health` — partial
1150. `skills/intake/sagargupta/assess-technical-debt` — partial
1151. `skills/intake/sagargupta/aws-agentic-ai` — partial
1152. `skills/intake/sagargupta/aws-cdk-development` — partial
1153. `skills/intake/sagargupta/aws-cost-operations` — partial
1154. `skills/intake/sagargupta/aws-device-farm-migration-skill` — partial
1155. `skills/intake/sagargupta/aws-mcp-setup` — partial
1156. `skills/intake/sagargupta/aws-serverless-eda` — partial
1157. `skills/intake/sagargupta/aws-sst-development` — partial
1158. `skills/intake/sagargupta/azure-advisor` — partial
1159. `skills/intake/sagargupta/azure-advisor-actionability` — partial
1160. `skills/intake/sagargupta/azure-advisor-cost-optimization` — partial
1161. `skills/intake/sagargupta/azure-ai` — partial
1162. `skills/intake/sagargupta/azure-aigateway` — partial
1163. `skills/intake/sagargupta/azure-app-onboard` — partial
1164. `skills/intake/sagargupta/azure-app-onboard-prereq` — partial
1165. `skills/intake/sagargupta/azure-appservice-deploy` — partial
1166. `skills/intake/sagargupta/azure-cloud-migrate` — partial
1167. `skills/intake/sagargupta/azure-compliance` — partial
1168. `skills/intake/sagargupta/azure-compute` — partial
1169. `skills/intake/sagargupta/azure-deploy` — partial
1170. `skills/intake/sagargupta/azure-diagnostics` — partial
1171. `skills/intake/sagargupta/azure-enterprise-infra-planner` — partial
1172. `skills/intake/sagargupta/azure-kubernetes` — partial
1173. `skills/intake/sagargupta/azure-kubernetes-app-deploy` — partial
1174. `skills/intake/sagargupta/azure-kubernetes-automatic-readiness` — partial
1175. `skills/intake/sagargupta/azure-kusto` — partial
1176. `skills/intake/sagargupta/azure-kusto-graph` — partial
1177. `skills/intake/sagargupta/azure-kusto-irql` — partial
1178. `skills/intake/sagargupta/azure-kusto-irql-graph` — partial
1179. `skills/intake/sagargupta/azure-local` — partial
1180. `skills/intake/sagargupta/azure-local-multi-rack` — partial
1181. `skills/intake/sagargupta/azure-messaging` — partial
1182. `skills/intake/sagargupta/azure-playwright-migration-skill` — partial
1183. `skills/intake/sagargupta/azure-prepare` — partial
1184. `skills/intake/sagargupta/azure-quotas` — partial
1185. `skills/intake/sagargupta/azure-reliability` — partial
1186. `skills/intake/sagargupta/azure-resource-lookup` — partial
1187. `skills/intake/sagargupta/azure-resource-visualizer` — partial
1188. `skills/intake/sagargupta/azure-search-nav` — partial
1189. `skills/intake/sagargupta/azure-storage` — partial
1190. `skills/intake/sagargupta/azure-support` — partial
1191. `skills/intake/sagargupta/azure-upgrade` — partial
1192. `skills/intake/sagargupta/azure-validate` — partial
1193. `skills/intake/sagargupta/backlog` — partial
1194. `skills/intake/sagargupta/bedrock` — partial
1195. `skills/intake/sagargupta/behat-skill` — partial
1196. `skills/intake/sagargupta/behave-skill` — partial
1197. `skills/intake/sagargupta/best-practices` — partial
1198. `skills/intake/sagargupta/browser-testing-with-devtools` — partial
1199. `skills/intake/sagargupta/browserstack-migration-skill` — partial
1200. `skills/intake/sagargupta/capacity` — partial
1201. `skills/intake/sagargupta/capybara-skill` — partial
1202. `skills/intake/sagargupta/changelog-rules` — partial
1203. `skills/intake/sagargupta/check` — partial
1204. `skills/intake/sagargupta/ci-cd-and-automation` — partial
1205. `skills/intake/sagargupta/cicd-pipeline-skill` — partial
1206. `skills/intake/sagargupta/claude-print` — partial
1207. `skills/intake/sagargupta/clean-architecture` — partial
1208. `skills/intake/sagargupta/clean-code` — partial
1209. `skills/intake/sagargupta/cloudformation` — partial
1210. `skills/intake/sagargupta/cloudwatch` — partial
1211. `skills/intake/sagargupta/code-complete` — partial
1212. `skills/intake/sagargupta/code-review-and-quality` — partial
1213. `skills/intake/sagargupta/code-simplification` — partial
1214. `skills/intake/sagargupta/code-style` — partial
1215. `skills/intake/sagargupta/codeception-skill` — partial
1216. `skills/intake/sagargupta/codex-exec` — partial
1217. `skills/intake/sagargupta/cognito` — partial
1218. `skills/intake/sagargupta/commit-rules` — partial
1219. `skills/intake/sagargupta/commit-staged` — partial
1220. `skills/intake/sagargupta/commit-staged-push` — partial
1221. `skills/intake/sagargupta/communicating-concisely` — partial
1222. `skills/intake/sagargupta/connect-observability` — partial
1223. `skills/intake/sagargupta/constraint-driven-development` — partial
1224. `skills/intake/sagargupta/consult-claude` — partial
1225. `skills/intake/sagargupta/consult-codex` — partial
1226. `skills/intake/sagargupta/consult-oracle` — partial
1227. `skills/intake/sagargupta/context-engineering` — partial
1228. `skills/intake/sagargupta/context-level` — partial
1229. `skills/intake/sagargupta/contribute` — partial
1230. `skills/intake/sagargupta/core-web-vitals` — partial
1231. `skills/intake/sagargupta/cost-analysis` — partial
1232. `skills/intake/sagargupta/cost-estimation` — partial
1233. `skills/intake/sagargupta/cost-governance` — partial
1234. `skills/intake/sagargupta/cost-optimization` — partial
1235. `skills/intake/sagargupta/create-changelog` — partial
1236. `skills/intake/sagargupta/create-issue` — partial
1237. `skills/intake/sagargupta/create-project-skills` — partial
1238. `skills/intake/sagargupta/create-test-plan` — partial
1239. `skills/intake/sagargupta/create-threat-model` — partial
1240. `skills/intake/sagargupta/cucumber-skill` — partial
1241. `skills/intake/sagargupta/customize` — partial
1242. `skills/intake/sagargupta/cypress-cloud-migration-skill` — partial
1243. `skills/intake/sagargupta/cypress-skill` — partial
1244. `skills/intake/sagargupta/debugging-and-error-recovery` — partial
1245. `skills/intake/sagargupta/deploy-model` — partial
1246. `skills/intake/sagargupta/deprecation-and-migration` — partial
1247. `skills/intake/sagargupta/designing-data-intensive-applications` — partial
1248. `skills/intake/sagargupta/detox-skill` — partial
1249. `skills/intake/sagargupta/digitalai-migration-skill` — partial
1250. `skills/intake/sagargupta/discover-azure-skills` — partial
1251. `skills/intake/sagargupta/discuss-change` — partial
1252. `skills/intake/sagargupta/documentation-and-adrs` — partial
1253. `skills/intake/sagargupta/domain-driven-design` — partial
1254. `skills/intake/sagargupta/domain-driven-design-distilled` — partial
1255. `skills/intake/sagargupta/doubt-driven-development` — partial
1256. `skills/intake/sagargupta/draft-plan` — partial
1257. `skills/intake/sagargupta/dream` — partial
1258. `skills/intake/sagargupta/dynamodb` — partial
1259. `skills/intake/sagargupta/ec2` — partial
1260. `skills/intake/sagargupta/ecs` — partial
1261. `skills/intake/sagargupta/eks` — partial
1262. `skills/intake/sagargupta/entra-agent-id` — partial
1263. `skills/intake/sagargupta/entra-app-registration` — partial
1264. `skills/intake/sagargupta/espresso-skill` — partial
1265. `skills/intake/sagargupta/establishing-project-context` — partial
1266. `skills/intake/sagargupta/evaluate-findings` — partial
1267. `skills/intake/sagargupta/eventbridge` — partial
1268. `skills/intake/sagargupta/explain-this` — partial
1269. `skills/intake/sagargupta/exploratory-test` — partial
1270. `skills/intake/sagargupta/fetch-pr-comments` — partial
1271. `skills/intake/sagargupta/finalize` — partial
1272. `skills/intake/sagargupta/finetuning` — partial
1273. `skills/intake/sagargupta/firebase-test-lab-migration-skill` — partial
1274. `skills/intake/sagargupta/first-principles-review` — partial
1275. `skills/intake/sagargupta/flaky-test-fixes-skill` — partial
1276. `skills/intake/sagargupta/flutter-testing-skill` — partial
1277. `skills/intake/sagargupta/foundry-iq` — partial
1278. `skills/intake/sagargupta/frontend-ui-engineering` — partial
1279. `skills/intake/sagargupta/gauge-skill` — partial
1280. `skills/intake/sagargupta/geb-skill` — partial
1281. `skills/intake/sagargupta/git-sync` — partial
1282. `skills/intake/sagargupta/git-workflow-and-versioning` — partial
1283. `skills/intake/sagargupta/github-voice` — partial
1284. `skills/intake/sagargupta/goal-framing` — partial
1285. `skills/intake/sagargupta/graphql-grpc-helper` — partial
1286. `skills/intake/sagargupta/headspin-migration-skill` — partial
1287. `skills/intake/sagargupta/hunt` — partial
1288. `skills/intake/sagargupta/hyperexecute-skill` — partial
1289. `skills/intake/sagargupta/iam` — partial
1290. `skills/intake/sagargupta/idea-refine` — partial
1291. `skills/intake/sagargupta/implement-backlog` — partial
1292. `skills/intake/sagargupta/implement-findings` — partial
1293. `skills/intake/sagargupta/implement-plan` — partial
1294. `skills/intake/sagargupta/implementing-domain-driven-design` — partial
1295. `skills/intake/sagargupta/incremental-implementation` — partial
1296. `skills/intake/sagargupta/interpret-feedback` — partial
1297. `skills/intake/sagargupta/jasmine-skill` — partial
1298. `skills/intake/sagargupta/jest-skill` — partial
1299. `skills/intake/sagargupta/junit-5-skill` — partial
1300. `skills/intake/sagargupta/kanecli-skill` — partial
1301. `skills/intake/sagargupta/karma-skill` — partial
1302. `skills/intake/sagargupta/kobiton-migration-skill` — partial
1303. `skills/intake/sagargupta/lab-finding-duplicate-functions` — partial
1304. `skills/intake/sagargupta/lab-mcp-cli` — partial
1305. `skills/intake/sagargupta/lab-using-tmux-for-interactive-commands` — partial
1306. `skills/intake/sagargupta/lab-windows-vm` — partial
1307. `skills/intake/sagargupta/lambda` — partial
1308. `skills/intake/sagargupta/land-pr` — partial
1309. `skills/intake/sagargupta/laravel-dusk-skill` — partial
1310. `skills/intake/sagargupta/lettuce-skill` — partial
1311. `skills/intake/sagargupta/aegis-long-work-continuation` — partial
1312. `skills/intake/sagargupta/lowcode-tools-migration-skill` — partial
1313. `skills/intake/sagargupta/microsoft-foundry` — partial
1314. `skills/intake/sagargupta/mocha-skill` — partial
1315. `skills/intake/sagargupta/mstest-skill` — partial
1316. `skills/intake/sagargupta/nemojs-skill` — partial
1317. `skills/intake/sagargupta/newman-cicd-helper` — partial
1318. `skills/intake/sagargupta/newman-report-analyzer` — partial
1319. `skills/intake/sagargupta/newman-script-helper` — partial
1320. `skills/intake/sagargupta/nightwatchjs-skill` — partial
1321. `skills/intake/sagargupta/nunit-skill` — partial
1322. `skills/intake/sagargupta/observability-and-instrumentation` — partial
1323. `skills/intake/sagargupta/openapi-spec-generator` — partial
1324. `skills/intake/sagargupta/patterns-of-enterprise-application-architecture` — partial
1325. `skills/intake/sagargupta/percy-migration-skill` — partial
1326. `skills/intake/sagargupta/perfecto-migration-skill` — partial
1327. `skills/intake/sagargupta/performance` — partial
1328. `skills/intake/sagargupta/performance-optimization` — partial
1329. `skills/intake/sagargupta/phpunit-skill` — partial
1330. `skills/intake/sagargupta/pick-next-issue` — partial
1331. `skills/intake/sagargupta/planning-and-task-breakdown` — partial
1332. `skills/intake/sagargupta/playwright-patterns-skill` — partial
1333. `skills/intake/sagargupta/playwright-skill` — partial
1334. `skills/intake/sagargupta/polish-code` — partial
1335. `skills/intake/sagargupta/popular-api-fetcher` — partial
1336. `skills/intake/sagargupta/postman-collection-generator` — partial
1337. `skills/intake/sagargupta/postman-openapi-converter` — partial
1338. `skills/intake/sagargupta/postman-testcase-generator` — partial
1339. `skills/intake/sagargupta/postman-to-newman` — partial
1340. `skills/intake/sagargupta/pr-security-review` — partial
1341. `skills/intake/sagargupta/preset` — partial
1342. `skills/intake/sagargupta/preview` — partial
1343. `skills/intake/sagargupta/protractor-skill` — partial
1344. `skills/intake/sagargupta/puppeteer-skill` — partial
1345. `skills/intake/sagargupta/pytest-skill` — partial
1346. `skills/intake/sagargupta/quick-finalize` — partial
1347. `skills/intake/sagargupta/rds` — partial
1348. `skills/intake/sagargupta/read` — partial
1349. `skills/intake/sagargupta/recall-session` — partial
1350. `skills/intake/sagargupta/recording-architecture-decisions` — partial
1351. `skills/intake/sagargupta/refactoring` — partial
1352. `skills/intake/sagargupta/refactoring-guru` — partial
1353. `skills/intake/sagargupta/refine-plan` — partial
1354. `skills/intake/sagargupta/release-it` — partial
1355. `skills/intake/sagargupta/reply-to-pr-conversation` — partial
1356. `skills/intake/sagargupta/reply-to-pr-threads` — partial
1357. `skills/intake/sagargupta/reqnroll-skill` — partial
1358. `skills/intake/sagargupta/resolve-open-items` — partial
1359. `skills/intake/sagargupta/resolve-pr-feedback` — partial
1360. `skills/intake/sagargupta/review-code` — partial
1361. `skills/intake/sagargupta/review-dependencies` — partial
1362. `skills/intake/sagargupta/review-plan` — partial
1363. `skills/intake/sagargupta/review-pr` — partial
1364. `skills/intake/sagargupta/robot-framework-skill` — partial
1365. `skills/intake/sagargupta/rook-skill` — partial
1366. `skills/intake/sagargupta/route-lessons` — partial
1367. `skills/intake/sagargupta/rspec-skill` — partial
1368. `skills/intake/sagargupta/run-checks` — partial
1369. `skills/intake/sagargupta/s3` — partial
1370. `skills/intake/sagargupta/saucelabs-migration-skill` — partial
1371. `skills/intake/sagargupta/secrets-manager` — partial
1372. `skills/intake/sagargupta/security-and-hardening` — partial
1373. `skills/intake/sagargupta/selenide-skill` — partial
1374. `skills/intake/sagargupta/selenium-patterns-skill` — partial
1375. `skills/intake/sagargupta/selenium-skill` — partial
1376. `skills/intake/sagargupta/self-improve` — partial
1377. `skills/intake/sagargupta/selfhosted-grid-migration-skill` — partial
1378. `skills/intake/sagargupta/seo` — partial
1379. `skills/intake/sagargupta/serenity-bdd-skill` — partial
1380. `skills/intake/sagargupta/ship-together` — partial
1381. `skills/intake/sagargupta/shipping-and-launch` — partial
1382. `skills/intake/sagargupta/simplify-all` — partial
1383. `skills/intake/sagargupta/simplify-code` — partial
1384. `skills/intake/sagargupta/simplify-docs` — partial
1385. `skills/intake/sagargupta/smartui-skill` — partial
1386. `skills/intake/sagargupta/smoke-test` — partial
1387. `skills/intake/sagargupta/sns` — partial
1388. `skills/intake/sagargupta/source-driven-development` — partial
1389. `skills/intake/sagargupta/spec-driven-development` — partial
1390. `skills/intake/sagargupta/specflow-skill` — partial
1391. `skills/intake/sagargupta/split-and-ship` — partial
1392. `skills/intake/sagargupta/spm-build-analysis` — partial
1393. `skills/intake/sagargupta/spring-boot-3-agent-qa-browser-regression` — partial
1394. `skills/intake/sagargupta/spring-boot-3-ai-observability` — partial
1395. `skills/intake/sagargupta/spring-boot-3-api-contract-testing` — partial
1396. `skills/intake/sagargupta/spring-boot-3-api-versioning` — partial
1397. `skills/intake/sagargupta/spring-boot-3-async-execution` — partial
1398. `skills/intake/sagargupta/spring-boot-3-configuration-properties` — partial
1399. `skills/intake/sagargupta/spring-boot-3-container-native-deployment` — partial
1400. `skills/intake/sagargupta/spring-boot-3-domain-driven-design` — partial
1401. `skills/intake/sagargupta/spring-boot-3-event-driven-messaging` — partial
1402. `skills/intake/sagargupta/spring-boot-3-flyway-migrations` — partial
1403. `skills/intake/sagargupta/spring-boot-3-hateoas` — partial
1404. `skills/intake/sagargupta/spring-boot-3-hexagonal-architecture` — partial
1405. `skills/intake/sagargupta/spring-boot-3-http-interface-clients` — partial
1406. `skills/intake/sagargupta/spring-boot-3-idempotency-patterns` — partial
1407. `skills/intake/sagargupta/spring-boot-3-java-supply-chain-security` — partial
1408. `skills/intake/sagargupta/spring-boot-3-jvm-diagnostics` — partial
1409. `skills/intake/sagargupta/spring-boot-3-layered-architecture` — partial
1410. `skills/intake/sagargupta/spring-boot-3-mcp-server` — partial
1411. `skills/intake/sagargupta/spring-boot-3-multi-module-maven` — partial
1412. `skills/intake/sagargupta/spring-boot-3-multi-tenancy` — partial
1413. `skills/intake/sagargupta/spring-boot-3-null-safety` — partial
1414. `skills/intake/sagargupta/spring-boot-3-oauth2-resource-server` — partial
1415. `skills/intake/sagargupta/spring-boot-3-openapi-first` — partial
1416. `skills/intake/sagargupta/spring-boot-3-problem-details-rfc9457` — partial
1417. `skills/intake/sagargupta/spring-boot-3-production-observability` — partial
1418. `skills/intake/sagargupta/spring-boot-3-resilience-retry` — partial
1419. `skills/intake/sagargupta/spring-boot-3-rest-api-conventions` — partial
1420. `skills/intake/sagargupta/spring-boot-3-scheduled-tasks` — partial
1421. `skills/intake/sagargupta/spring-boot-3-secure-file-storage` — partial
1422. `skills/intake/sagargupta/spring-boot-3-security-audit-logging` — partial
1423. `skills/intake/sagargupta/spring-boot-3-spring-ai-integration` — partial
1424. `skills/intake/sagargupta/spring-boot-3-spring-ai-security` — partial
1425. `skills/intake/sagargupta/spring-boot-3-spring-batch` — partial
1426. `skills/intake/sagargupta/spring-boot-3-spring-boot-migration` — partial
1427. `skills/intake/sagargupta/spring-boot-3-spring-boot-scaffolding` — partial
1428. `skills/intake/sagargupta/spring-boot-3-spring-boot-verification` — partial
1429. `skills/intake/sagargupta/spring-boot-3-spring-cloud-gateway` — partial
1430. `skills/intake/sagargupta/spring-boot-3-spring-data-jpa` — partial
1431. `skills/intake/sagargupta/spring-boot-3-spring-data-redis` — partial
1432. `skills/intake/sagargupta/spring-boot-3-spring-incident-response` — partial
1433. `skills/intake/sagargupta/spring-boot-3-spring-modulith` — partial
1434. `skills/intake/sagargupta/spring-boot-3-spring-security-jwt` — partial
1435. `skills/intake/sagargupta/spring-boot-3-spring-security-review` — partial
1436. `skills/intake/sagargupta/spring-boot-3-testing-pyramid` — partial
1437. `skills/intake/sagargupta/spring-boot-3-transactional-patterns` — partial
1438. `skills/intake/sagargupta/spring-boot-3-webflux-reactive-patterns` — partial
1439. `skills/intake/sagargupta/spring-boot-4-agent-qa-browser-regression` — partial
1440. `skills/intake/sagargupta/spring-boot-4-ai-observability` — partial
1441. `skills/intake/sagargupta/spring-boot-4-api-contract-testing` — partial
1442. `skills/intake/sagargupta/spring-boot-4-api-versioning` — partial
1443. `skills/intake/sagargupta/spring-boot-4-async-execution` — partial
1444. `skills/intake/sagargupta/spring-boot-4-configuration-properties` — partial
1445. `skills/intake/sagargupta/spring-boot-4-container-native-deployment` — partial
1446. `skills/intake/sagargupta/spring-boot-4-domain-driven-design` — partial
1447. `skills/intake/sagargupta/spring-boot-4-event-driven-messaging` — partial
1448. `skills/intake/sagargupta/spring-boot-4-flyway-migrations` — partial
1449. `skills/intake/sagargupta/spring-boot-4-hexagonal-architecture` — partial
1450. `skills/intake/sagargupta/spring-boot-4-http-interface-clients` — partial
1451. `skills/intake/sagargupta/spring-boot-4-idempotency-patterns` — partial
1452. `skills/intake/sagargupta/spring-boot-4-java-supply-chain-security` — partial
1453. `skills/intake/sagargupta/spring-boot-4-jvm-diagnostics` — partial
1454. `skills/intake/sagargupta/spring-boot-4-layered-architecture` — partial
1455. `skills/intake/sagargupta/spring-boot-4-mcp-server` — partial
1456. `skills/intake/sagargupta/spring-boot-4-multi-module-maven` — partial
1457. `skills/intake/sagargupta/spring-boot-4-multi-tenancy` — partial
1458. `skills/intake/sagargupta/spring-boot-4-null-safety` — partial
1459. `skills/intake/sagargupta/spring-boot-4-oauth2-resource-server` — partial
1460. `skills/intake/sagargupta/spring-boot-4-openapi-first` — partial
1461. `skills/intake/sagargupta/spring-boot-4-problem-details-rfc9457` — partial
1462. `skills/intake/sagargupta/spring-boot-4-production-observability` — partial
1463. `skills/intake/sagargupta/spring-boot-4-resilience-retry` — partial
1464. `skills/intake/sagargupta/spring-boot-4-rest-api-conventions` — partial
1465. `skills/intake/sagargupta/spring-boot-4-scheduled-tasks` — partial
1466. `skills/intake/sagargupta/spring-boot-4-secure-file-storage` — partial
1467. `skills/intake/sagargupta/spring-boot-4-security-audit-logging` — partial
1468. `skills/intake/sagargupta/spring-boot-4-spring-ai-integration` — partial
1469. `skills/intake/sagargupta/spring-boot-4-spring-ai-security` — partial
1470. `skills/intake/sagargupta/spring-boot-4-spring-batch` — partial
1471. `skills/intake/sagargupta/spring-boot-4-spring-boot-migration` — partial
1472. `skills/intake/sagargupta/spring-boot-4-spring-boot-scaffolding` — partial
1473. `skills/intake/sagargupta/spring-boot-4-spring-boot-verification` — partial
1474. `skills/intake/sagargupta/spring-boot-4-spring-cloud-gateway` — partial
1475. `skills/intake/sagargupta/spring-boot-4-spring-data-jpa` — partial
1476. `skills/intake/sagargupta/spring-boot-4-spring-data-redis` — partial
1477. `skills/intake/sagargupta/spring-boot-4-spring-incident-response` — partial
1478. `skills/intake/sagargupta/spring-boot-4-spring-modulith` — partial
1479. `skills/intake/sagargupta/spring-boot-4-spring-security-jwt` — partial
1480. `skills/intake/sagargupta/spring-boot-4-spring-security-review` — partial
1481. `skills/intake/sagargupta/spring-boot-4-testing-pyramid` — partial
1482. `skills/intake/sagargupta/spring-boot-4-transactional-patterns` — partial
1483. `skills/intake/sagargupta/spring-boot-4-webflux-reactive-patterns` — partial
1484. `skills/intake/sagargupta/sqs` — partial
1485. `skills/intake/sagargupta/stage` — partial
1486. `skills/intake/sagargupta/stage-commit` — partial
1487. `skills/intake/sagargupta/stage-commit-push` — partial
1488. `skills/intake/sagargupta/step-functions` — partial
1489. `skills/intake/sagargupta/stop-that-shit` — partial
1490. `skills/intake/sagargupta/stss` — partial
1491. `skills/intake/sagargupta/super-board` — partial
1492. `skills/intake/sagargupta/super-build` — partial
1493. `skills/intake/sagargupta/super-collect` — partial
1494. `skills/intake/sagargupta/super-qa` — partial
1495. `skills/intake/sagargupta/super-review` — partial
1496. `skills/intake/sagargupta/survey-patterns` — partial
1497. `skills/intake/sagargupta/swift-concurrency` — partial
1498. `skills/intake/sagargupta/swiftui-expert-skill` — partial
1499. `skills/intake/sagargupta/tabretake` — partial
1500. `skills/intake/sagargupta/teach-change` — partial
1501. `skills/intake/sagargupta/test-framework-migration-skill` — partial
1502. `skills/intake/sagargupta/test-run-rules` — partial
1503. `skills/intake/sagargupta/testcafe-skill` — partial
1504. `skills/intake/sagargupta/testmu-api-designer` — partial
1505. `skills/intake/sagargupta/testng-skill` — partial
1506. `skills/intake/sagargupta/testunit-skill` — partial
1507. `skills/intake/sagargupta/the-pragmatic-programmer` — partial
1508. `skills/intake/sagargupta/think` — partial
1509. `skills/intake/sagargupta/triage-backlog` — partial
1510. `skills/intake/sagargupta/troubleshoot-observability` — partial
1511. `skills/intake/sagargupta/turbo-handoff` — partial
1512. `skills/intake/sagargupta/turbo-implement` — partial
1513. `skills/intake/sagargupta/turbo-investigate` — partial
1514. `skills/intake/sagargupta/turbo-peer-review` — partial
1515. `skills/intake/sagargupta/turbo-plan` — partial
1516. `skills/intake/sagargupta/turbo-pr` — partial
1517. `skills/intake/sagargupta/turbo-prototype` — partial
1518. `skills/intake/sagargupta/turbo-ship` — partial
1519. `skills/intake/sagargupta/turbo-write-skill` — partial
1520. `skills/intake/sagargupta/ui` — partial
1521. `skills/intake/sagargupta/ui-refine-loop` — partial
1522. `skills/intake/sagargupta/ui-ux-governance` — partial
1523. `skills/intake/sagargupta/understand` — partial
1524. `skills/intake/sagargupta/understand-chat` — partial
1525. `skills/intake/sagargupta/understand-dashboard` — partial
1526. `skills/intake/sagargupta/understand-diff` — partial
1527. `skills/intake/sagargupta/understand-domain` — partial
1528. `skills/intake/sagargupta/understand-explain` — partial
1529. `skills/intake/sagargupta/understand-figma` — partial
1530. `skills/intake/sagargupta/understand-knowledge` — partial
1531. `skills/intake/sagargupta/understand-onboard` — partial
1532. `skills/intake/sagargupta/understand-publish` — partial
1533. `skills/intake/sagargupta/unittest-skill` — partial
1534. `skills/intake/sagargupta/update-changelog` — partial
1535. `skills/intake/sagargupta/update-dependencies` — partial
1536. `skills/intake/sagargupta/user-experience` — partial
1537. `skills/intake/sagargupta/using-agent-skills` — partial
1538. `skills/intake/sagargupta/verified-engineering-audit-lite` — partial
1539. `skills/intake/sagargupta/verify-observability-fix` — partial
1540. `skills/intake/sagargupta/visual` — partial
1541. `skills/intake/sagargupta/vitest-skill` — partial
1542. `skills/intake/sagargupta/waza-health` — partial
1543. `skills/intake/sagargupta/waza-learn` — partial
1544. `skills/intake/sagargupta/web-quality-audit` — partial
1545. `skills/intake/sagargupta/webdriverio-skill` — partial
1546. `skills/intake/sagargupta/webperf` — partial
1547. `skills/intake/sagargupta/webperf-core-web-vitals` — partial
1548. `skills/intake/sagargupta/webperf-interaction` — partial
1549. `skills/intake/sagargupta/webperf-loading` — partial
1550. `skills/intake/sagargupta/webperf-media` — partial
1551. `skills/intake/sagargupta/webperf-resources` — partial
1552. `skills/intake/sagargupta/webq-accessibility` — partial
1553. `skills/intake/sagargupta/working-effectively-with-legacy-code` — partial
1554. `skills/intake/sagargupta/write` — partial
1555. `skills/intake/sagargupta/xcode-build-benchmark` — partial
1556. `skills/intake/sagargupta/xcode-build-fixer` — partial
1557. `skills/intake/sagargupta/xcode-build-orchestrator` — partial
1558. `skills/intake/sagargupta/xcode-compilation-analyzer` — partial
1559. `skills/intake/sagargupta/xcode-project-analyzer` — partial
1560. `skills/intake/sagargupta/xcuitest-skill` — partial
1561. `skills/intake/sagargupta/xunit-skill` — partial
1562. `skills/intake/sagargupta/3dviz-pro-max` — partial
1563. `skills/intake/sagargupta/adaptive-metrics` — partial
1564. `skills/intake/sagargupta/add-agent-memory` — partial
1565. `skills/intake/sagargupta/add-agent-playbooks` — partial
1566. `skills/intake/sagargupta/add-context-gateway` — partial
1567. `skills/intake/sagargupta/add-intent-router` — partial
1568. `skills/intake/sagargupta/add-lens` — partial
1569. `skills/intake/sagargupta/add-redis-iris` — partial
1570. `skills/intake/sagargupta/adding-dbt-unit-test` — partial
1571. `skills/intake/sagargupta/admin` — partial
1572. `skills/intake/sagargupta/admission-control` — partial
1573. `skills/intake/sagargupta/ai-promo-video-maker` — partial
1574. `skills/intake/sagargupta/alerting-irm` — partial
1575. `skills/intake/sagargupta/alloy` — partial
1576. `skills/intake/sagargupta/ansible-generator` — partial
1577. `skills/intake/sagargupta/ansible-validator` — partial
1578. `skills/intake/sagargupta/answering-natural-language-questions-with-dbt` — partial
1579. `skills/intake/sagargupta/app-observability` — partial
1580. `skills/intake/sagargupta/app-sdk-concepts` — partial
1581. `skills/intake/sagargupta/assistant-mcp` — partial
1582. `skills/intake/sagargupta/audit-and-reduce-dependencies` — partial
1583. `skills/intake/sagargupta/aws-ami-builder` — partial
1584. `skills/intake/sagargupta/azure-image-builder` — partial
1585. `skills/intake/sagargupta/azure-pipelines-generator` — partial
1586. `skills/intake/sagargupta/azure-pipelines-validator` — partial
1587. `skills/intake/sagargupta/azure-verified-modules` — partial
1588. `skills/intake/sagargupta/bash-script-generator` — partial
1589. `skills/intake/sagargupta/bash-script-validator` — partial
1590. `skills/intake/sagargupta/beyla` — partial
1591. `skills/intake/sagargupta/building-dbt-semantic-layer` — partial
1592. `skills/intake/sagargupta/calendar` — partial
1593. `skills/intake/sagargupta/change-scope` — partial
1594. `skills/intake/sagargupta/chart-ema-rsi` — partial
1595. `skills/intake/sagargupta/chdb-datastore` — partial
1596. `skills/intake/sagargupta/chdb-sql` — partial
1597. `skills/intake/sagargupta/check-npm` — partial
1598. `skills/intake/sagargupta/clickhouse-architecture-advisor` — partial
1599. `skills/intake/sagargupta/clickhouse-best-practices` — partial
1600. `skills/intake/sagargupta/clickhouse-js-node-coding` — partial
1601. `skills/intake/sagargupta/clickhouse-js-node-rowbinary` — partial
1602. `skills/intake/sagargupta/clickhouse-js-node-troubleshooting` — partial
1603. `skills/intake/sagargupta/clickhouse-managed-postgres-rca` — partial
1604. `skills/intake/sagargupta/clickstack-otel-collector` — partial
1605. `skills/intake/sagargupta/cloud-integrations` — partial
1606. `skills/intake/sagargupta/codeart2d` — partial
1607. `skills/intake/sagargupta/codex-ppt` — partial
1608. `skills/intake/sagargupta/company-valuation` — partial
1609. `skills/intake/sagargupta/configuring-dbt-mcp-server` — partial
1610. `skills/intake/sagargupta/cost-management` — partial
1611. `skills/intake/sagargupta/creating-mermaid-dbt-dag` — partial
1612. `skills/intake/sagargupta/cue-kind-definition` — partial
1613. `skills/intake/sagargupta/dashboarding` — partial
1614. `skills/intake/sagargupta/database-observability` — partial
1615. `skills/intake/sagargupta/datacircle` — partial
1616. `skills/intake/sagargupta/datasources-provisioning` — partial
1617. `skills/intake/sagargupta/design-postgis-tables` — partial
1618. `skills/intake/sagargupta/design-postgres-tables` — partial
1619. `skills/intake/sagargupta/discord-reader` — partial
1620. `skills/intake/sagargupta/dockerfile-generator` — partial
1621. `skills/intake/sagargupta/dockerfile-validator` — partial
1622. `skills/intake/sagargupta/dpm-finder` — partial
1623. `skills/intake/sagargupta/earnings-calendar` — partial
1624. `skills/intake/sagargupta/earnings-preview` — partial
1625. `skills/intake/sagargupta/earnings-recap` — partial
1626. `skills/intake/sagargupta/estimate-analysis` — partial
1627. `skills/intake/sagargupta/etf-premium` — partial
1628. `skills/intake/sagargupta/fetching-dbt-docs` — partial
1629. `skills/intake/sagargupta/finance-sentiment` — partial
1630. `skills/intake/sagargupta/find-hypertable-candidates` — partial
1631. `skills/intake/sagargupta/fintel-data` — partial
1632. `skills/intake/sagargupta/fleet-management` — partial
1633. `skills/intake/sagargupta/fluentbit-generator` — partial
1634. `skills/intake/sagargupta/fluentbit-validator` — partial
1635. `skills/intake/sagargupta/frontend-session-rca` — partial
1636. `skills/intake/sagargupta/frontend-slides` — partial
1637. `skills/intake/sagargupta/fundamentals` — partial
1638. `skills/intake/sagargupta/generate2dmap` — partial
1639. `skills/intake/sagargupta/generate2dmedia` — partial
1640. `skills/intake/sagargupta/generate2dsprite` — partial
1641. `skills/intake/sagargupta/generative-ui` — partial
1642. `skills/intake/sagargupta/github-actions-generator` — partial
1643. `skills/intake/sagargupta/github-actions-validator` — partial
1644. `skills/intake/sagargupta/gitlab-ci-generator` — partial
1645. `skills/intake/sagargupta/gitlab-ci-validator` — partial
1646. `skills/intake/sagargupta/grafana-cloud-testing` — partial
1647. `skills/intake/sagargupta/grafana-oss` — partial
1648. `skills/intake/sagargupta/grafana-scenes` — partial
1649. `skills/intake/sagargupta/greeks` — partial
1650. `skills/intake/sagargupta/helm-generator` — partial
1651. `skills/intake/sagargupta/helm-validator` — partial
1652. `skills/intake/sagargupta/home-assistant-manager` — partial
1653. `skills/intake/sagargupta/hormuz-strait` — partial
1654. `skills/intake/sagargupta/huashu-md-html` — partial
1655. `skills/intake/sagargupta/hyperliquid-reader` — partial
1656. `skills/intake/sagargupta/ib-account` — partial
1657. `skills/intake/sagargupta/ib-collar` — partial
1658. `skills/intake/sagargupta/ib-create-consolidated-report` — partial
1659. `skills/intake/sagargupta/ib-find-short-roll` — partial
1660. `skills/intake/sagargupta/ib-option-chain` — partial
1661. `skills/intake/sagargupta/ib-pmcc-advisor` — partial
1662. `skills/intake/sagargupta/ib-portfolio` — partial
1663. `skills/intake/sagargupta/ib-portfolio-action-report` — partial
1664. `skills/intake/sagargupta/ib-report-delta-adjusted-notional-exposure` — partial
1665. `skills/intake/sagargupta/ib-stop-loss` — partial
1666. `skills/intake/sagargupta/ib-trades-history` — partial
1667. `skills/intake/sagargupta/ib-trailing-stop` — partial
1668. `skills/intake/sagargupta/infra-clickhouse` — partial
1669. `skills/intake/sagargupta/infra-postgres` — partial
1670. `skills/intake/sagargupta/infrastructure` — partial
1671. `skills/intake/sagargupta/insider-trading` — partial
1672. `skills/intake/sagargupta/jenkinsfile-generator` — partial
1673. `skills/intake/sagargupta/jenkinsfile-validator` — partial
1674. `skills/intake/sagargupta/k6` — partial
1675. `skills/intake/sagargupta/k6-browser-test` — partial
1676. `skills/intake/sagargupta/k6-cloud-investigate-test` — partial
1677. `skills/intake/sagargupta/k6-docs` — partial
1678. `skills/intake/sagargupta/k6-manage` — partial
1679. `skills/intake/sagargupta/k6-perf-test-website` — partial
1680. `skills/intake/sagargupta/k6-test-maintenance` — partial
1681. `skills/intake/sagargupta/k6-trend-analysis` — partial
1682. `skills/intake/sagargupta/k8s-debug` — partial
1683. `skills/intake/sagargupta/k8s-yaml-generator` — partial
1684. `skills/intake/sagargupta/k8s-yaml-validator` — partial
1685. `skills/intake/sagargupta/kami` — partial
1686. `skills/intake/sagargupta/kubeshark-kubernetes-skill` — partial
1687. `skills/intake/sagargupta/linkedin-reader` — partial
1688. `skills/intake/sagargupta/logql-generator` — partial
1689. `skills/intake/sagargupta/loki` — partial
1690. `skills/intake/sagargupta/loki-config-generator` — partial
1691. `skills/intake/sagargupta/loki-label-analyzer` — partial
1692. `skills/intake/sagargupta/maintaining-dbt-documentation` — partial
1693. `skills/intake/sagargupta/makefile-generator` — partial
1694. `skills/intake/sagargupta/makefile-validator` — partial
1695. `skills/intake/sagargupta/markdown-to-pdf` — partial
1696. `skills/intake/sagargupta/mck-ppt-design` — partial
1697. `skills/intake/sagargupta/migrate-postgres-tables-to-hypertables` — partial
1698. `skills/intake/sagargupta/migrating-dbt-core-to-v2` — partial
1699. `skills/intake/sagargupta/migrating-dbt-project-across-platforms` — partial
1700. `skills/intake/sagargupta/mimir` — partial
1701. `skills/intake/sagargupta/ml-ai` — partial
1702. `skills/intake/sagargupta/morph-ppt` — partial
1703. `skills/intake/sagargupta/morph-ppt-3d` — partial
1704. `skills/intake/sagargupta/new-terraform-provider` — partial
1705. `skills/intake/sagargupta/news-sentiment` — partial
1706. `skills/intake/sagargupta/officecli` — partial
1707. `skills/intake/sagargupta/officecli-academic-paper` — partial
1708. `skills/intake/sagargupta/officecli-data-dashboard` — partial
1709. `skills/intake/sagargupta/officecli-docx` — partial
1710. `skills/intake/sagargupta/officecli-financial-model` — partial
1711. `skills/intake/sagargupta/officecli-pitch-deck` — partial
1712. `skills/intake/sagargupta/officecli-pptx` — partial
1713. `skills/intake/sagargupta/officecli-word-form` — partial
1714. `skills/intake/sagargupta/officecli-xlsx` — partial
1715. `skills/intake/sagargupta/oncall-irm` — partial
1716. `skills/intake/sagargupta/opencli-reader` — partial
1717. `skills/intake/sagargupta/opentelemetry` — partial
1718. `skills/intake/sagargupta/option-chain` — partial
1719. `skills/intake/sagargupta/options-payoff` — partial
1720. `skills/intake/sagargupta/performance-rca` — partial
1721. `skills/intake/sagargupta/pg-aiguide-postgres` — partial
1722. `skills/intake/sagargupta/pgvector-semantic-search` — partial
1723. `skills/intake/sagargupta/plugin-bundle-size` — partial
1724. `skills/intake/sagargupta/postgres-database-migration` — partial
1725. `skills/intake/sagargupta/postgres-hybrid-text-search` — partial
1726. `skills/intake/sagargupta/price-history` — partial
1727. `skills/intake/sagargupta/private-connectivity` — partial
1728. `skills/intake/sagargupta/profilecli-insights` — partial
1729. `skills/intake/sagargupta/prometheus` — partial
1730. `skills/intake/sagargupta/prometheus-cardinality-troubleshooter` — partial
1731. `skills/intake/sagargupta/prometheus-label-strategy` — partial
1732. `skills/intake/sagargupta/promql` — partial
1733. `skills/intake/sagargupta/promql-generator` — partial
1734. `skills/intake/sagargupta/promql-validator` — partial
1735. `skills/intake/sagargupta/provider-actions` — partial
1736. `skills/intake/sagargupta/provider-configuration` — partial
1737. `skills/intake/sagargupta/provider-docs` — partial
1738. `skills/intake/sagargupta/provider-ephemeral-resources` — partial
1739. `skills/intake/sagargupta/provider-framework-migration` — partial
1740. `skills/intake/sagargupta/provider-resources` — partial
1741. `skills/intake/sagargupta/provider-test-patterns` — partial
1742. `skills/intake/sagargupta/push-to-registry` — partial
1743. `skills/intake/sagargupta/pyroscope` — partial
1744. `skills/intake/sagargupta/querying-the-dbt-information-schema` — partial
1745. `skills/intake/sagargupta/react-19-plugin-migration` — partial
1746. `skills/intake/sagargupta/reconciler-logic` — partial
1747. `skills/intake/sagargupta/redis-clustering` — partial
1748. `skills/intake/sagargupta/redis-connections` — partial
1749. `skills/intake/sagargupta/redis-core` — partial
1750. `skills/intake/sagargupta/redis-docs-mcp` — partial
1751. `skills/intake/sagargupta/redis-observability` — partial
1752. `skills/intake/sagargupta/redis-search` — partial
1753. `skills/intake/sagargupta/redis-security` — partial
1754. `skills/intake/sagargupta/redis-semantic-cache` — partial
1755. `skills/intake/sagargupta/refactor-module` — partial
1756. `skills/intake/sagargupta/report-stock` — partial
1757. `skills/intake/sagargupta/trading-riskreview` — partial
1758. `skills/intake/sagargupta/run-acceptance-tests` — partial
1759. `skills/intake/sagargupta/running-dbt-commands` — partial
1760. `skills/intake/sagargupta/saas-valuation-compression` — partial
1761. `skills/intake/sagargupta/scanner-bullish` — partial
1762. `skills/intake/sagargupta/scanner-pmcc` — partial
1763. `skills/intake/sagargupta/schema-exploration` — partial
1764. `skills/intake/sagargupta/send-data` — partial
1765. `skills/intake/sagargupta/sepa-strategy` — partial
1766. `skills/intake/sagargupta/setup-timescaledb-hypertables` — partial
1767. `skills/intake/sagargupta/skill-authoring` — partial
1768. `skills/intake/sagargupta/spread-analysis` — partial
1769. `skills/intake/sagargupta/startup-analysis` — partial
1770. `skills/intake/sagargupta/stock-correlation` — partial
1771. `skills/intake/sagargupta/stock-liquidity` — partial
1772. `skills/intake/sagargupta/stock-quote` — partial
1773. `skills/intake/sagargupta/synthetic-monitoring-checks` — partial
1774. `skills/intake/sagargupta/technical-analysis` — partial
1775. `skills/intake/sagargupta/telegram-reader` — partial
1776. `skills/intake/sagargupta/tempo` — partial
1777. `skills/intake/sagargupta/terraform-generator` — partial
1778. `skills/intake/sagargupta/terraform-module-create` — partial
1779. `skills/intake/sagargupta/terraform-module-issue` — partial
1780. `skills/intake/sagargupta/terraform-module-maintainer` — partial
1781. `skills/intake/sagargupta/terraform-module-pr-fix` — partial
1782. `skills/intake/sagargupta/terraform-module-pr-merge` — partial
1783. `skills/intake/sagargupta/terraform-module-pr-review` — partial
1784. `skills/intake/sagargupta/terraform-module-reviewer` — partial
1785. `skills/intake/sagargupta/terraform-policy` — partial
1786. `skills/intake/sagargupta/terraform-search-import` — partial
1787. `skills/intake/sagargupta/terraform-stacks` — partial
1788. `skills/intake/sagargupta/terraform-style-guide` — partial
1789. `skills/intake/sagargupta/terraform-test` — partial
1790. `skills/intake/sagargupta/terraform-validator` — partial
1791. `skills/intake/sagargupta/terragrunt-generator` — partial
1792. `skills/intake/sagargupta/terragrunt-validator` — partial
1793. `skills/intake/sagargupta/terrashark` — partial
1794. `skills/intake/sagargupta/timescaledb-hyperfunctions` — partial
1795. `skills/intake/sagargupta/tradingview-mcp` — partial
1796. `skills/intake/sagargupta/tradingview-reader` — partial
1797. `skills/intake/sagargupta/translate-book` — partial
1798. `skills/intake/sagargupta/troubleshooting-dbt-job-errors` — partial
1799. `skills/intake/sagargupta/twitter-reader` — partial
1800. `skills/intake/sagargupta/upgrading-dbt` — partial
1801. `skills/intake/sagargupta/using-dbt-for-analytics-engineering` — partial
1802. `skills/intake/sagargupta/using-dbt-state` — partial
1803. `skills/intake/sagargupta/video2dsprite` — partial
1804. `skills/intake/sagargupta/whale-hunting` — partial
1805. `skills/intake/sagargupta/windows-builder` — partial
1806. `skills/intake/sagargupta/working-with-dbt-mesh` — partial
1807. `skills/intake/sagargupta/yc-reader` — partial
1808. `skills/intake/sagargupta/yfinance-data` — partial
1809. `skills/intake/sagargupta/anatomy` — partial
1810. `skills/intake/sagargupta/anidoodle` — partial
1811. `skills/intake/sagargupta/anidoodle-directory` — partial
1812. `skills/intake/sagargupta/app-store-screenshots` — partial
1813. `skills/intake/sagargupta/appllama-app-design-skill` — partial
1814. `skills/intake/sagargupta/appllama-usage` — partial
1815. `skills/intake/sagargupta/arabic-landing-page-kit-lite` — partial
1816. `skills/intake/sagargupta/archify` — partial
1817. `skills/intake/sagargupta/archify-pr` — partial
1818. `skills/intake/sagargupta/archify-review` — partial
1819. `skills/intake/sagargupta/archify-tuning` — partial
1820. `skills/intake/sagargupta/auteur` — partial
1821. `skills/intake/sagargupta/awwwards` — partial
1822. `skills/intake/sagargupta/awwwards-jury` — partial
1823. `skills/intake/sagargupta/bitwize-about` — partial
1824. `skills/intake/sagargupta/bitwize-album-art-director` — partial
1825. `skills/intake/sagargupta/bitwize-album-conceptualizer` — partial
1826. `skills/intake/sagargupta/bitwize-album-dashboard` — partial
1827. `skills/intake/sagargupta/bitwize-album-ideas` — partial
1828. `skills/intake/sagargupta/bitwize-check-take` — partial
1829. `skills/intake/sagargupta/bitwize-clipboard` — partial
1830. `skills/intake/sagargupta/bitwize-cloud-uploader` — partial
1831. `skills/intake/sagargupta/bitwize-configure` — partial
1832. `skills/intake/sagargupta/bitwize-document-hunter` — partial
1833. `skills/intake/sagargupta/bitwize-edit-take` — partial
1834. `skills/intake/sagargupta/bitwize-explicit-checker` — partial
1835. `skills/intake/sagargupta/bitwize-extend-take` — partial
1836. `skills/intake/sagargupta/bitwize-generate` — partial
1837. `skills/intake/sagargupta/bitwize-genre-creator` — partial
1838. `skills/intake/sagargupta/bitwize-health-check` — partial
1839. `skills/intake/sagargupta/bitwize-help` — partial
1840. `skills/intake/sagargupta/bitwize-import-art` — partial
1841. `skills/intake/sagargupta/bitwize-import-audio` — partial
1842. `skills/intake/sagargupta/bitwize-import-track` — partial
1843. `skills/intake/sagargupta/bitwize-listen` — partial
1844. `skills/intake/sagargupta/bitwize-lyric-refiner` — partial
1845. `skills/intake/sagargupta/bitwize-lyric-reviewer` — partial
1846. `skills/intake/sagargupta/bitwize-lyric-video` — partial
1847. `skills/intake/sagargupta/bitwize-lyric-writer` — partial
1848. `skills/intake/sagargupta/bitwize-mastering-engineer` — partial
1849. `skills/intake/sagargupta/bitwize-mix-engineer` — partial
1850. `skills/intake/sagargupta/bitwize-music-video` — partial
1851. `skills/intake/sagargupta/bitwize-new-album` — partial
1852. `skills/intake/sagargupta/bitwize-next-step` — partial
1853. `skills/intake/sagargupta/bitwize-plagiarism-checker` — partial
1854. `skills/intake/sagargupta/bitwize-pre-generation-check` — partial
1855. `skills/intake/sagargupta/bitwize-promo-director` — partial
1856. `skills/intake/sagargupta/bitwize-promo-reviewer` — partial
1857. `skills/intake/sagargupta/bitwize-promo-writer` — partial
1858. `skills/intake/sagargupta/bitwize-promote-idea` — partial
1859. `skills/intake/sagargupta/bitwize-pronunciation-specialist` — partial
1860. `skills/intake/sagargupta/bitwize-release-director` — partial
1861. `skills/intake/sagargupta/bitwize-release-kit` — partial
1862. `skills/intake/sagargupta/bitwize-rename` — partial
1863. `skills/intake/sagargupta/bitwize-researcher` — partial
1864. `skills/intake/sagargupta/bitwize-researchers-biographical` — partial
1865. `skills/intake/sagargupta/bitwize-researchers-financial` — partial
1866. `skills/intake/sagargupta/bitwize-researchers-gov` — partial
1867. `skills/intake/sagargupta/bitwize-researchers-historical` — partial
1868. `skills/intake/sagargupta/bitwize-researchers-journalism` — partial
1869. `skills/intake/sagargupta/bitwize-researchers-legal` — partial
1870. `skills/intake/sagargupta/bitwize-researchers-primary-source` — partial
1871. `skills/intake/sagargupta/bitwize-researchers-security` — partial
1872. `skills/intake/sagargupta/bitwize-researchers-tech` — partial
1873. `skills/intake/sagargupta/bitwize-researchers-verifier` — partial
1874. `skills/intake/sagargupta/bitwize-resume` — partial
1875. `skills/intake/sagargupta/bitwize-session-start` — partial
1876. `skills/intake/sagargupta/bitwize-setup` — partial
1877. `skills/intake/sagargupta/bitwize-sheet-music-publisher` — partial
1878. `skills/intake/sagargupta/bitwize-sound-effects` — partial
1879. `skills/intake/sagargupta/bitwize-suno-engineer` — partial
1880. `skills/intake/sagargupta/bitwize-suno-voice` — partial
1881. `skills/intake/sagargupta/bitwize-test` — partial
1882. `skills/intake/sagargupta/bitwize-tutorial` — partial
1883. `skills/intake/sagargupta/bitwize-validate-album` — partial
1884. `skills/intake/sagargupta/bitwize-verify-sources` — partial
1885. `skills/intake/sagargupta/bitwize-voice-checker` — partial
1886. `skills/intake/sagargupta/blender-addon-development` — partial
1887. `skills/intake/sagargupta/blender-analog-found-footage-horror` — partial
1888. `skills/intake/sagargupta/blender-animation` — partial
1889. `skills/intake/sagargupta/blender-animation-el4cteo` — partial
1890. `skills/intake/sagargupta/blender-anime-style` — partial
1891. `skills/intake/sagargupta/blender-apocalypse-worlds` — partial
1892. `skills/intake/sagargupta/blender-archviz` — partial
1893. `skills/intake/sagargupta/blender-asset-optimization` — partial
1894. `skills/intake/sagargupta/blender-asset-qa` — partial
1895. `skills/intake/sagargupta/blender-biome-worlds` — partial
1896. `skills/intake/sagargupta/blender-body-horror-style` — partial
1897. `skills/intake/sagargupta/blender-brutalist-mood` — partial
1898. `skills/intake/sagargupta/blender-camera-cinematography` — partial
1899. `skills/intake/sagargupta/blender-camera-framing` — partial
1900. `skills/intake/sagargupta/blender-cartoon-style` — partial
1901. `skills/intake/sagargupta/blender-character-archetypes` — partial
1902. `skills/intake/sagargupta/blender-character-artist` — partial
1903. `skills/intake/sagargupta/blender-character-rigging` — partial
1904. `skills/intake/sagargupta/blender-chibi-style` — partial
1905. `skills/intake/sagargupta/blender-cloth-sim` — partial
1906. `skills/intake/sagargupta/blender-clothing` — partial
1907. `skills/intake/sagargupta/blender-collision-proxy` — partial
1908. `skills/intake/sagargupta/blender-comic-book-style` — partial
1909. `skills/intake/sagargupta/blender-compositing` — partial
1910. `skills/intake/sagargupta/blender-compositing-el4cteo` — partial
1911. `skills/intake/sagargupta/blender-core` — partial
1912. `skills/intake/sagargupta/blender-cosmic-eldritch-horror` — partial
1913. `skills/intake/sagargupta/blender-cozy-wholesome-mood` — partial
1914. `skills/intake/sagargupta/blender-creature-artist` — partial
1915. `skills/intake/sagargupta/blender-dark-gritty-mood` — partial
1916. `skills/intake/sagargupta/blender-director` — partial
1917. `skills/intake/sagargupta/blender-dream-surreal-mood` — partial
1918. `skills/intake/sagargupta/blender-dream-weirdcore-style` — partial
1919. `skills/intake/sagargupta/blender-environment-artist` — partial
1920. `skills/intake/sagargupta/blender-environment-kits` — partial
1921. `skills/intake/sagargupta/blender-export-pipeline` — partial
1922. `skills/intake/sagargupta/blender-export-pipelines` — partial
1923. `skills/intake/sagargupta/blender-facial-shapekeys` — partial
1924. `skills/intake/sagargupta/blender-fantasy-worlds` — partial
1925. `skills/intake/sagargupta/blender-folk-horror-style` — partial
1926. `skills/intake/sagargupta/blender-frutiger-aero-style` — partial
1927. `skills/intake/sagargupta/blender-game-optimization` — partial
1928. `skills/intake/sagargupta/blender-gaussian-splats` — partial
1929. `skills/intake/sagargupta/blender-genre-action-combat` — partial
1930. `skills/intake/sagargupta/blender-genre-card-party-idle` — partial
1931. `skills/intake/sagargupta/blender-genre-metroidvania-roguelike` — partial
1932. `skills/intake/sagargupta/blender-genre-narrative-vn` — partial
1933. `skills/intake/sagargupta/blender-genre-open-world-sandbox` — partial
1934. `skills/intake/sagargupta/blender-genre-puzzle-platformer` — partial
1935. `skills/intake/sagargupta/blender-genre-racing-sports` — partial
1936. `skills/intake/sagargupta/blender-genre-rpg` — partial
1937. `skills/intake/sagargupta/blender-genre-shooter` — partial
1938. `skills/intake/sagargupta/blender-genre-soulslike` — partial
1939. `skills/intake/sagargupta/blender-genre-stealth` — partial
1940. `skills/intake/sagargupta/blender-genre-strategy-sim` — partial
1941. `skills/intake/sagargupta/blender-genre-survival` — partial
1942. `skills/intake/sagargupta/blender-geometry-nodes` — partial
1943. `skills/intake/sagargupta/blender-geometry-nodes-el4cteo` — partial
1944. `skills/intake/sagargupta/blender-godot-export` — partial
1945. `skills/intake/sagargupta/blender-hair-groom` — partial
1946. `skills/intake/sagargupta/blender-hair-grooming` — partial
1947. `skills/intake/sagargupta/blender-hand-painted-style` — partial
1948. `skills/intake/sagargupta/blender-hard-surface` — partial
1949. `skills/intake/sagargupta/blender-hardsurface-modeling` — partial
1950. `skills/intake/sagargupta/blender-hd-2d-style` — partial
1951. `skills/intake/sagargupta/blender-historical-worlds` — partial
1952. `skills/intake/sagargupta/blender-horror-style` — partial
1953. `skills/intake/sagargupta/blender-indie-horror-aesthetics` — partial
1954. `skills/intake/sagargupta/blender-isometric-style` — partial
1955. `skills/intake/sagargupta/blender-lighting` — partial
1956. `skills/intake/sagargupta/blender-lighting-lookdev` — partial
1957. `skills/intake/sagargupta/blender-liminal-space-style` — partial
1958. `skills/intake/sagargupta/blender-lod-pipeline` — partial
1959. `skills/intake/sagargupta/blender-lookdev` — partial
1960. `skills/intake/sagargupta/blender-lowpoly-style` — partial
1961. `skills/intake/sagargupta/blender-manga-style` — partial
1962. `skills/intake/sagargupta/blender-mascot-puppet-horror` — partial
1963. `skills/intake/sagargupta/blender-materials` — partial
1964. `skills/intake/sagargupta/blender-meshy-3d` — partial
1965. `skills/intake/sagargupta/blender-minimalist-style` — partial
1966. `skills/intake/sagargupta/blender-modeler` — partial
1967. `skills/intake/sagargupta/blender-neon-retrofuturism` — partial
1968. `skills/intake/sagargupta/blender-noir-style` — partial
1969. `skills/intake/sagargupta/blender-painterly-style` — partial
1970. `skills/intake/sagargupta/blender-pbr-materials` — partial
1971. `skills/intake/sagargupta/blender-physics-sim` — partial
1972. `skills/intake/sagargupta/blender-pipeline-automation` — partial
1973. `skills/intake/sagargupta/blender-pixel-art-style` — partial
1974. `skills/intake/sagargupta/blender-procedural-modeling` — partial
1975. `skills/intake/sagargupta/blender-prop-artist` — partial
1976. `skills/intake/sagargupta/blender-psx-horror-style` — partial
1977. `skills/intake/sagargupta/blender-qa-review` — partial
1978. `skills/intake/sagargupta/blender-realistic-style` — partial
1979. `skills/intake/sagargupta/blender-rendering` — partial
1980. `skills/intake/sagargupta/blender-rendering-arjun988` — partial
1981. `skills/intake/sagargupta/blender-retopology` — partial
1982. `skills/intake/sagargupta/blender-retopology-uv` — partial
1983. `skills/intake/sagargupta/blender-retro-16bit-style` — partial
1984. `skills/intake/sagargupta/blender-retro-8bit-style` — partial
1985. `skills/intake/sagargupta/blender-rigging` — partial
1986. `skills/intake/sagargupta/blender-scene-assembly` — partial
1987. `skills/intake/sagargupta/blender-scene-setup` — partial
1988. `skills/intake/sagargupta/blender-sci-fi-punk-worlds` — partial
1989. `skills/intake/sagargupta/blender-sculpting` — partial
1990. `skills/intake/sagargupta/blender-sculpting-arjun988` — partial
1991. `skills/intake/sagargupta/blender-set-dressing` — partial
1992. `skills/intake/sagargupta/blender-simulation` — partial
1993. `skills/intake/sagargupta/blender-stop-motion-craft-style` — partial
1994. `skills/intake/sagargupta/blender-stylized-npr` — partial
1995. `skills/intake/sagargupta/blender-stylized-style` — partial
1996. `skills/intake/sagargupta/blender-texture-baking` — partial
1997. `skills/intake/sagargupta/blender-texture-workflow` — partial
1998. `skills/intake/sagargupta/blender-unity-export` — partial
1999. `skills/intake/sagargupta/blender-unreal-export` — partial
2000. `skills/intake/sagargupta/blender-uv-workflow` — partial
2001. `skills/intake/sagargupta/blender-vector-style` — partial
2002. `skills/intake/sagargupta/blender-vegetation-artist` — partial
2003. `skills/intake/sagargupta/blender-vehicle-artist` — partial
2004. `skills/intake/sagargupta/blender-vfx-fx` — partial
2005. `skills/intake/sagargupta/blender-video-editing` — partial
2006. `skills/intake/sagargupta/blender-visual-console-eras` — partial
2007. `skills/intake/sagargupta/blender-voxel-style` — partial
2008. `skills/intake/sagargupta/blender-weather-fx` — partial
2009. `skills/intake/sagargupta/brag` — partial
2010. `skills/intake/sagargupta/brag-slim` — partial
2011. `skills/intake/sagargupta/brand-identity` — partial
2012. `skills/intake/sagargupta/capcut-edit` — partial
2013. `skills/intake/sagargupta/cinematic-director` — partial
2014. `skills/intake/sagargupta/cinetic` — partial
2015. `skills/intake/sagargupta/classical-poem-silk-video` — partial
2016. `skills/intake/sagargupta/dashboard-design` — partial
2017. `skills/intake/sagargupta/design-dna` — partial
2018. `skills/intake/sagargupta/designlang-extract-design` — partial
2019. `skills/intake/sagargupta/diagram-design` — partial
2020. `skills/intake/sagargupta/diorama` — partial
2021. `skills/intake/sagargupta/draw-your-font` — partial
2022. `skills/intake/sagargupta/remotion-motion-graphics` — partial
2023. `skills/intake/sagargupta/shortfilm-prompt` — partial
2024. `skills/intake/sagargupta/agent-wrapped` — partial
2025. `skills/intake/sagargupta/animated-chart` — partial
2026. `skills/intake/sagargupta/apple-launch-film` — partial
2027. `skills/intake/sagargupta/big-pics-little-words` — partial
2028. `skills/intake/sagargupta/brand-intake` — partial
2029. `skills/intake/sagargupta/canopy-part-title` — partial
2030. `skills/intake/sagargupta/captions-overlay` — partial
2031. `skills/intake/sagargupta/changelog-video` — partial
2032. `skills/intake/sagargupta/code-slice-hero` — partial
2033. `skills/intake/sagargupta/cuboid-carousel` — partial
2034. `skills/intake/sagargupta/cut-the-curve` — partial
2035. `skills/intake/sagargupta/design-artifact` — partial
2036. `skills/intake/sagargupta/drawio-skill` — partial
2037. `skills/intake/sagargupta/effective-html` — partial
2038. `skills/intake/sagargupta/ffmpeg-skill` — partial
2039. `skills/intake/sagargupta/frost-sequence-camera-orbit` — partial
2040. `skills/intake/sagargupta/get-prompt-from-image` — partial
2041. `skills/intake/sagargupta/ghost-editor` — partial
2042. `skills/intake/sagargupta/glass-shard-title` — partial
2043. `skills/intake/sagargupta/gpt-image` — partial
2044. `skills/intake/sagargupta/gsap-core` — partial
2045. `skills/intake/sagargupta/gsap-frameworks` — partial
2046. `skills/intake/sagargupta/gsap-performance` — partial
2047. `skills/intake/sagargupta/gsap-plugins` — partial
2048. `skills/intake/sagargupta/gsap-react` — partial
2049. `skills/intake/sagargupta/gsap-scrolltrigger` — partial
2050. `skills/intake/sagargupta/gsap-timeline` — partial
2051. `skills/intake/sagargupta/gsap-utils` — partial
2052. `skills/intake/sagargupta/gtrk-ai-drama` — partial
2053. `skills/intake/sagargupta/gtrk-composite` — partial
2054. `skills/intake/sagargupta/gtrk-cover` — partial
2055. `skills/intake/sagargupta/gtrk-food-recap` — partial
2056. `skills/intake/sagargupta/gtrk-live-slicing` — partial
2057. `skills/intake/sagargupta/gtrk-long2short` — partial
2058. `skills/intake/sagargupta/gtrk-matrix` — partial
2059. `skills/intake/sagargupta/gtrk-mg` — partial
2060. `skills/intake/sagargupta/gtrk-music-visualizer` — partial
2061. `skills/intake/sagargupta/gtrk-narration` — partial
2062. `skills/intake/sagargupta/gtrk-oralcut` — partial
2063. `skills/intake/sagargupta/gtrk-ref-reading` — partial
2064. `skills/intake/sagargupta/gtrk-splitter` — partial
2065. `skills/intake/sagargupta/gtrk-style-maker` — partial
2066. `skills/intake/sagargupta/gtrk-talking-head` — partial
2067. `skills/intake/sagargupta/gtrk-tools` — partial
2068. `skills/intake/sagargupta/gtrk-transcript` — partial
2069. `skills/intake/sagargupta/gtrk-travel-recap` — partial
2070. `skills/intake/sagargupta/gtrk-vlog-docu` — partial
2071. `skills/intake/sagargupta/gtrk-voiceover` — partial
2072. `skills/intake/sagargupta/html-diagram` — partial
2073. `skills/intake/sagargupta/html-plan` — partial
2074. `skills/intake/sagargupta/html-prototype` — partial
2075. `skills/intake/sagargupta/html-wireframe` — partial
2076. `skills/intake/sagargupta/huashu-art-motion` — partial
2077. `skills/intake/sagargupta/huashu-design` — partial
2078. `skills/intake/sagargupta/huashu-motion` — partial
2079. `skills/intake/sagargupta/hue` — partial
2080. `skills/intake/sagargupta/hyperframes` — partial
2081. `skills/intake/sagargupta/hyperframes-cli` — partial
2082. `skills/intake/sagargupta/hyperframes-figma` — partial
2083. `skills/intake/sagargupta/hyperframes-registry` — partial
2084. `skills/intake/sagargupta/hyperframes-slideshow` — partial
2085. `skills/intake/sagargupta/impeccable` — partial
2086. `skills/intake/sagargupta/launch-video` — partial
2087. `skills/intake/sagargupta/logo-design` — partial
2088. `skills/intake/sagargupta/loop-cover` — partial
2089. `skills/intake/sagargupta/machine` — partial
2090. `skills/intake/sagargupta/media-use` — partial
2091. `skills/intake/sagargupta/milestone-reveal` — partial
2092. `skills/intake/sagargupta/model-showdown` — partial
2093. `skills/intake/sagargupta/motion-brief-writer` — partial
2094. `skills/intake/sagargupta/motion-design` — partial
2095. `skills/intake/sagargupta/motion-doctrine` — partial
2096. `skills/intake/sagargupta/motion-effects` — partial
2097. `skills/intake/sagargupta/motion-prompt-writer` — partial
2098. `skills/intake/sagargupta/motionmaxxing` — partial
2099. `skills/intake/sagargupta/narrator-ai-cli` — partial
2100. `skills/intake/sagargupta/native-subtitle-quote-image` — partial
2101. `skills/intake/sagargupta/newsletter-promo` — partial
2102. `skills/intake/sagargupta/oil-motion` — partial
2103. `skills/intake/sagargupta/oil-motion-effect` — partial
2104. `skills/intake/sagargupta/oil-ui` — partial
2105. `skills/intake/sagargupta/oil-ux` — partial
2106. `skills/intake/sagargupta/one-pager` — partial
2107. `skills/intake/sagargupta/orbit-card` — partial
2108. `skills/intake/sagargupta/oversized-cursor` — partial
2109. `skills/intake/sagargupta/reel-export` — partial
2110. `skills/intake/sagargupta/reference-to-motion` — partial
2111. `skills/intake/sagargupta/remotion-to-hyperframes` — partial
2112. `skills/intake/sagargupta/reverse-any-video` — partial
2113. `skills/intake/sagargupta/seam-craft` — partial
2114. `skills/intake/sagargupta/style-sampling` — partial
2115. `skills/intake/sagargupta/title-sequence-3d` — partial
2116. `skills/intake/sagargupta/vox-explainer` — partial
2117. `skills/intake/sagargupta/wireframe-portal-title` — partial
2118. `skills/intake/sagargupta/zernio-publish` — partial
2119. `skills/intake/sagargupta/3d-object` — partial
2120. `skills/intake/sagargupta/3d-scene` — partial
2121. `skills/intake/sagargupta/a11y-audit` — partial
2122. `skills/intake/sagargupta/animated-svg` — partial
2123. `skills/intake/sagargupta/app-detail` — partial
2124. `skills/intake/sagargupta/app-form` — partial
2125. `skills/intake/sagargupta/app-search` — partial
2126. `skills/intake/sagargupta/app-settings` — partial
2127. `skills/intake/sagargupta/app-shell` — partial
2128. `skills/intake/sagargupta/app-table` — partial
2129. `skills/intake/sagargupta/apply-aesthetic` — partial
2130. `skills/intake/sagargupta/article-magazine` — partial
2131. `skills/intake/sagargupta/article-sketchnote-editorial` — partial
2132. `skills/intake/sagargupta/brandkit` — partial
2133. `skills/intake/sagargupta/card-set` — partial
2134. `skills/intake/sagargupta/card-twitter` — partial
2135. `skills/intake/sagargupta/card-xiaohongshu` — partial
2136. `skills/intake/sagargupta/changelog-page` — partial
2137. `skills/intake/sagargupta/competitive-teardown` — partial
2138. `skills/intake/sagargupta/composition-design-review` — partial
2139. `skills/intake/sagargupta/data-dashboard` — partial
2140. `skills/intake/sagargupta/deck-guizang-editorial` — partial
2141. `skills/intake/sagargupta/deck-open-slide-canvas` — partial
2142. `skills/intake/sagargupta/deck-swiss-international` — partial
2143. `skills/intake/sagargupta/design-code` — partial
2144. `skills/intake/sagargupta/design-component` — partial
2145. `skills/intake/sagargupta/design-doctrine` — partial
2146. `skills/intake/sagargupta/design-qa` — partial
2147. `skills/intake/sagargupta/design-screen` — partial
2148. `skills/intake/sagargupta/design-system-importer` — partial
2149. `skills/intake/sagargupta/design-tokens` — partial
2150. `skills/intake/sagargupta/directing-stickman-videos` — partial
2151. `skills/intake/sagargupta/doc-kami-parchment` — partial
2152. `skills/intake/sagargupta/email-campaign` — partial
2153. `skills/intake/sagargupta/exec-briefing-memo` — partial
2154. `skills/intake/sagargupta/experiment-readout` — partial
2155. `skills/intake/sagargupta/feima-adr` — partial
2156. `skills/intake/sagargupta/feima-data-report` — partial
2157. `skills/intake/sagargupta/feima-design` — partial
2158. `skills/intake/sagargupta/feima-design-board` — partial
2159. `skills/intake/sagargupta/feima-design-campaign` — partial
2160. `skills/intake/sagargupta/feima-design-critique` — partial
2161. `skills/intake/sagargupta/feima-design-dashboard` — partial
2162. `skills/intake/sagargupta/feima-design-deck-from-source` — partial
2163. `skills/intake/sagargupta/feima-design-design-system-from-url` — partial
2164. `skills/intake/sagargupta/feima-design-docs` — partial
2165. `skills/intake/sagargupta/feima-design-edit` — partial
2166. `skills/intake/sagargupta/feima-design-explore` — partial
2167. `skills/intake/sagargupta/feima-design-icons` — partial
2168. `skills/intake/sagargupta/feima-design-integrations` — partial
2169. `skills/intake/sagargupta/feima-design-logo` — partial
2170. `skills/intake/sagargupta/feima-design-menu` — partial
2171. `skills/intake/sagargupta/feima-design-new` — partial
2172. `skills/intake/sagargupta/feima-design-photo-book` — partial
2173. `skills/intake/sagargupta/feima-design-portfolio` — partial
2174. `skills/intake/sagargupta/feima-design-poster` — partial
2175. `skills/intake/sagargupta/feima-design-preview` — partial
2176. `skills/intake/sagargupta/feima-design-publish` — partial
2177. `skills/intake/sagargupta/feima-design-recurring` — partial
2178. `skills/intake/sagargupta/feima-design-redesign` — partial
2179. `skills/intake/sagargupta/feima-design-showcase` — partial
2180. `skills/intake/sagargupta/feima-design-site-audit` — partial
2181. `skills/intake/sagargupta/feima-design-social-post` — partial
2182. `skills/intake/sagargupta/feima-diagram` — partial
2183. `skills/intake/sagargupta/feima-postmortem` — partial
2184. `skills/intake/sagargupta/feima-rfc` — partial
2185. `skills/intake/sagargupta/figma-integration` — partial
2186. `skills/intake/sagargupta/flow-ai-chat` — partial
2187. `skills/intake/sagargupta/flow-onboarding` — partial
2188. `skills/intake/sagargupta/flow-paywall` — partial
2189. `skills/intake/sagargupta/flow-settings` — partial
2190. `skills/intake/sagargupta/flow-sign-in` — partial
2191. `skills/intake/sagargupta/frame-data-chart-nyt` — partial
2192. `skills/intake/sagargupta/frame-flowchart-sticky` — partial
2193. `skills/intake/sagargupta/frame-glitch-title` — partial
2194. `skills/intake/sagargupta/frame-light-leak-cinema` — partial
2195. `skills/intake/sagargupta/frame-liquid-bg-hero` — partial
2196. `skills/intake/sagargupta/frame-logo-outro` — partial
2197. `skills/intake/sagargupta/frame-macos-notification` — partial
2198. `skills/intake/sagargupta/frontend-design` — partial
2199. `skills/intake/sagargupta/gate-control` — partial
2200. `skills/intake/sagargupta/guizang-ppt` — partial
2201. `skills/intake/sagargupta/icon-set` — partial
2202. `skills/intake/sagargupta/ideagram` — partial
2203. `skills/intake/sagargupta/image-to-code` — partial
2204. `skills/intake/sagargupta/info-funnel` — partial
2205. `skills/intake/sagargupta/logo-pack` — partial
2206. `skills/intake/sagargupta/migrate-design-system` — partial
2207. `skills/intake/sagargupta/mockup-device-3d` — partial
2208. `skills/intake/sagargupta/motion-scene` — partial
2209. `skills/intake/sagargupta/onlyshot` — partial
2210. `skills/intake/sagargupta/orchestration` — partial
2211. `skills/intake/sagargupta/orrery` — partial
2212. `skills/intake/sagargupta/papermorph` — partial
2213. `skills/intake/sagargupta/pixel2motion` — partial
2214. `skills/intake/sagargupta/portfolio-interview-deck` — partial
2215. `skills/intake/sagargupta/portfolio-pdf` — partial
2216. `skills/intake/sagargupta/portfolio-review-round` — partial
2217. `skills/intake/sagargupta/portfolio-share-pack` — partial
2218. `skills/intake/sagargupta/portfolio-site` — partial
2219. `skills/intake/sagargupta/poster-hero` — partial
2220. `skills/intake/sagargupta/ppt-keynote` — partial
2221. `skills/intake/sagargupta/pr-explainer` — partial
2222. `skills/intake/sagargupta/pretty-mermaid` — partial
2223. `skills/intake/sagargupta/qiaomu-design` — partial
2224. `skills/intake/sagargupta/rea-video` — partial
2225. `skills/intake/sagargupta/resume-modern` — partial
2226. `skills/intake/sagargupta/scaffold-project` — partial
2227. `skills/intake/sagargupta/scroll-craft` — partial
2228. `skills/intake/sagargupta/seecode` — partial
2229. `skills/intake/sagargupta/shop-pack` — partial
2230. `skills/intake/sagargupta/shorts-editing` — partial
2231. `skills/intake/sagargupta/smart-illustrator` — partial
2232. `skills/intake/sagargupta/social-carousel` — partial
2233. `skills/intake/sagargupta/social-reddit-card` — partial
2234. `skills/intake/sagargupta/social-spotify-card` — partial
2235. `skills/intake/sagargupta/social-x-post-card` — partial
2236. `skills/intake/sagargupta/social-youtube-thumbnail` — partial
2237. `skills/intake/sagargupta/ss-learn` — partial
2238. `skills/intake/sagargupta/stage-assemble` — partial
2239. `skills/intake/sagargupta/stage-compose` — partial
2240. `skills/intake/sagargupta/stage-consistency` — partial
2241. `skills/intake/sagargupta/stage-decide` — partial
2242. `skills/intake/sagargupta/stage-edit` — partial
2243. `skills/intake/sagargupta/stage-generate` — partial
2244. `skills/intake/sagargupta/stage-plan` — partial
2245. `skills/intake/sagargupta/style-tile` — partial
2246. `skills/intake/sagargupta/styleseed` — partial
2247. `skills/intake/sagargupta/superdesign` — partial
2248. `skills/intake/sagargupta/svg-audit` — partial
2249. `skills/intake/sagargupta/svg-diagram` — partial
2250. `skills/intake/sagargupta/taste-skill` — partial
2251. `skills/intake/sagargupta/tastemaker` — partial
2252. `skills/intake/sagargupta/threejs-animation` — partial
2253. `skills/intake/sagargupta/threejs-asset-pipeline` — partial
2254. `skills/intake/sagargupta/threejs-fundamentals` — partial
2255. `skills/intake/sagargupta/threejs-geometry` — partial
2256. `skills/intake/sagargupta/threejs-interaction` — partial
2257. `skills/intake/sagargupta/threejs-lighting` — partial
2258. `skills/intake/sagargupta/threejs-loaders` — partial
2259. `skills/intake/sagargupta/threejs-materials` — partial
2260. `skills/intake/sagargupta/threejs-performance` — partial
2261. `skills/intake/sagargupta/threejs-postprocessing` — partial
2262. `skills/intake/sagargupta/threejs-react-three-fiber` — partial
2263. `skills/intake/sagargupta/threejs-shaders` — partial
2264. `skills/intake/sagargupta/threejs-textures` — partial
2265. `skills/intake/sagargupta/token-build` — partial
2266. `skills/intake/sagargupta/ui-craft` — partial
2267. `skills/intake/sagargupta/ui-craft-adapt` — partial
2268. `skills/intake/sagargupta/ui-craft-animate` — partial
2269. `skills/intake/sagargupta/ui-craft-audit` — partial
2270. `skills/intake/sagargupta/ui-craft-bolder` — partial
2271. `skills/intake/sagargupta/ui-craft-brief` — partial
2272. `skills/intake/sagargupta/ui-craft-clarify` — partial
2273. `skills/intake/sagargupta/ui-craft-colorize` — partial
2274. `skills/intake/sagargupta/ui-craft-craft` — partial
2275. `skills/intake/sagargupta/ui-craft-critique` — partial
2276. `skills/intake/sagargupta/ui-craft-delight` — partial
2277. `skills/intake/sagargupta/ui-craft-dense-dashboard` — partial
2278. `skills/intake/sagargupta/ui-craft-distill` — partial
2279. `skills/intake/sagargupta/ui-craft-editorial` — partial
2280. `skills/intake/sagargupta/ui-craft-extract` — partial
2281. `skills/intake/sagargupta/ui-craft-finalize` — partial
2282. `skills/intake/sagargupta/ui-craft-harden` — partial
2283. `skills/intake/sagargupta/ui-craft-heuristic` — partial
2284. `skills/intake/sagargupta/ui-craft-minimal` — partial
2285. `skills/intake/sagargupta/ui-craft-polish` — partial
2286. `skills/intake/sagargupta/ui-craft-quieter` — partial
2287. `skills/intake/sagargupta/ui-craft-redesign` — partial
2288. `skills/intake/sagargupta/ui-craft-remember` — partial
2289. `skills/intake/sagargupta/ui-craft-sddesign` — partial
2290. `skills/intake/sagargupta/ui-craft-shape` — partial
2291. `skills/intake/sagargupta/ui-craft-start` — partial
2292. `skills/intake/sagargupta/ui-craft-tokens` — partial
2293. `skills/intake/sagargupta/ui-craft-typeset` — partial
2294. `skills/intake/sagargupta/ui-craft-unhappy` — partial
2295. `skills/intake/sagargupta/ux-ui-critique` — partial
2296. `skills/intake/sagargupta/ux-ui-design-review` — partial
2297. `skills/intake/sagargupta/ux-ui-gate` — partial
2298. `skills/intake/sagargupta/ux-ui-governance` — partial
2299. `skills/intake/sagargupta/ux-ui-grill-me` — partial
2300. `skills/intake/sagargupta/ux-ui-observe` — partial
2301. `skills/intake/sagargupta/ux-ui-performance` — partial
2302. `skills/intake/sagargupta/ux-ui-prototype` — partial
2303. `skills/intake/sagargupta/ux-ui-redesign` — partial
2304. `skills/intake/sagargupta/ux-ui-ship` — partial
2305. `skills/intake/sagargupta/ux-writing` — partial
2306. `skills/intake/sagargupta/vfx-text-cursor` — partial
2307. `skills/intake/sagargupta/vibex` — partial
2308. `skills/intake/sagargupta/video-craft` — partial
2309. `skills/intake/sagargupta/video-hyperframes` — partial
2310. `skills/intake/sagargupta/video-router` — partial
2311. `skills/intake/sagargupta/video-scrub` — partial
2312. `skills/intake/sagargupta/video-shots` — partial
2313. `skills/intake/sagargupta/video-studio` — partial
2314. `skills/intake/sagargupta/video-sync` — partial

## Appendix B — every Matrix test file (manual)

1. `tests/acceptance.test.js` — manual
2. `tests/adaptive-scheduler.test.js` — manual
3. `tests/admission-controller.test.js` — manual
4. `tests/admission-persistence.test.js` — manual
5. `tests/authorization-research.test.js` — manual
6. `tests/benchmark-suite.test.js` — manual
7. `tests/cli-skills.test.js` — manual
8. `tests/completion-and-intelligence.test.js` — manual
9. `tests/completion-gate-analysis.test.js` — manual
10. `tests/continuation-3-honesty.test.js` — manual
11. `tests/durable-queue.test.js` — manual
12. `tests/evidence-collection.test.js` — manual
13. `tests/fanout-scale.test.js` — manual
14. `tests/feature-002.test.js` — manual
15. `tests/feature-004.test.js` — manual
16. `tests/harness-conformance.test.js` — manual
17. `tests/host-adapter.test.js` — manual
18. `tests/host-discovery.test.js` — manual
19. `tests/installer-host-lifecycle.test.js` — manual
20. `tests/intelligence.test.js` — manual
21. `tests/isolation-evidence.test.js` — manual
22. `tests/isolation-strict.test.js` — manual
23. `tests/matrix-intake-aider.test.js` — manual
24. `tests/matrix-intake-e2b.test.js` — manual
25. `tests/matrix-intake-mcp-live.test.js` — manual
26. `tests/matrix-intake-mcp.test.js` — manual
27. `tests/matrix-intake-superpowers.test.js` — manual
28. `tests/matrix-intake-truthgate.test.js` — manual
29. `tests/mcp-client.test.js` — manual
30. `tests/mcp-unified.test.js` — manual
31. `tests/model-gateway-providers.test.js` — manual
32. `tests/native-budget.test.js` — manual
33. `tests/native-evidence.test.js` — manual
34. `tests/native-live-path.test.js` — manual
35. `tests/native-provider.test.js` — manual
36. `tests/phase-0-live.test.js` — manual
37. `tests/phase-c.test.js` — manual
38. `tests/phase-d-infrastructure.test.js` — manual
39. `tests/phase-d.test.js` — manual
40. `tests/phase-e.test.js` — manual
41. `tests/phase-f-lean-live.test.js` — manual
42. `tests/phase-f-mathlib-live.test.js` — manual
43. `tests/phase-f.test.js` — manual
44. `tests/phase-h.test.js` — manual
45. `tests/phase-i.test.js` — manual
46. `tests/phase-j.test.js` — manual
47. `tests/phase-k.test.js` — manual
48. `tests/remaining-capabilities.test.js` — manual
49. `tests/repository-intelligence-lsp.test.js` — manual
50. `tests/repository-intelligence-native.test.js` — manual
51. `tests/scale-logical-queue.test.js` — manual
52. `tests/security-regression.test.js` — manual
53. `tests/skill-manifest.test.js` — manual
54. `tests/skill-real-inventory.test.js` — manual
55. `tests/skill-registry.test.js` — manual
56. `tests/skill-runner-union-types.test.js` — manual
57. `tests/skill-runner.test.js` — manual
58. `tests/skill-wave4-orchestration.test.js` — manual
59. `tests/skill-wave4-proof-quality.test.js` — manual
60. `tests/skill-wave4-repo.test.js` — manual
61. `tests/skill-wave4-security-ops.test.js` — manual
62. `tests/task-dag-persistence.test.js` — manual
63. `tests/throughput-bench.test.js` — manual
64. `tests/tool-parameters-standard-form.test.js` — manual
65. `tests/unit.test.js` — manual
66. `tests/upgrade-phases.test.js` — manual
67. `tests/version-lock.test.js` — manual
68. `tests/workforce-intelligence.test.js` — manual
69. `tests/fixtures/` (lsp-repo, mcp-echo-server, skills) — manual
70. `tests/support/stub-openai.mjs` — manual

