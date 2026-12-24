# Orchestration Patterns — Research Lane R2

> Scope: what to learn (not copy) from LangGraph, AutoGen, CrewAI, OpenAI
> Agents SDK / Swarm, DSPy, Temporal-style durable execution, and MCP agent
> patterns, for our native Rust orchestration crate
> (`crates/orchestration`: DAG, agent factory, verifier, checkpoint,
> provenance memory; gateway + website models + media tools via MCP).
> All implementation sketches below are original designs for our own code.
> No source code was copied from any project named here.

## خلاصهٔ فارسی

ارکستراسیون ما از قبل چند ستون محکم دارد: DAG با شاخه/اتصال (branch/join)،
کارخانهٔ ایجنت با پروفایل قابلیت، حلقهٔ ایجنت با سقف فراخوانی مدل و تعمیر
(repair) پس از ردّ وریفایر، چک‌پوینت اتمیک با checksum و ازسرگیری، حافظهٔ
منشأدار (provenance) با تشخیص تناقض، و مانیتور یکپارچه. کمبودهای اصلی نسبت
به فریم‌ورک‌های بالغ این‌هاست: (۱) توقف برای تأیید انسان (human-in-the-loop)
به‌صورت interrupt قابل‌ازسرگیری، (۲) گاردریل ورودی/ابزار/خروجی، (۳) بودجهٔ
واقعی توکن/هزینه/زمان به‌جای فقط شمارش فراخوانی، (۴) هارنس ارزیابی
(evaluation) با سناریو و نمرهٔ مسیر (trajectory)، و (۵) حافظهٔ اپیزودیک/معنایی
با بازیابی و تحکیم (consolidation). این پنج‌تا بالاترین ارزش نسبت به تلاش را
دارند و همه با معماری فعلی و بدون وابستگی خارجی قابل پیاده‌سازی‌اند. جزئیات و
رتبه‌بندی کامل در ادامه است.

---

## 1. Where we already stand (verified in our code, 2026-12-21)

Present today in `crates/orchestration` (~9,900 lines across
`agent_loop.rs`, `assurance.rs`, `checkpoint.rs`, `lib.rs`, `monitor.rs`):

- **DAG execution**: `Dag`/`run_dag` with workers; `DagNode` with
  `BranchCondition`, `JoinMode`, `chain` / `fan_out` / `fan_in` builders,
  `NodePolicy`, `RetryPolicy` with recorded backoff, bounded parallelism
  (`max_parallel`), per-node checkpoint directory.
- **Agent factory**: `AgentFactory`, `AgentSpec`, `AgentRole` (incl. planner,
  reviewer), `CapabilityProfile`, `FilteredToolRegistry` (per-agent tool
  allow-listing), built-in Matrix-style roster.
- **Agent loop**: `run_agent_loop` over `ModelProvider` + `ToolRegistry`
  traits, `GatewayProvider`, `MockProvider` for tests, tool-call rounds,
  verifier-rejection repair attempts, transient provider retries,
  `CancellationToken`, dispatch records persisted in the checkpoint.
- **Budgets (partial)**: hard cap on model *calls* (`max_model_calls`,
  shared atomic counter across DAG nodes, ends as resumable
  `BudgetExhausted`), `max_steps_per_run` bounded slices. No token, cost,
  or wall-clock accounting — `ModelResponse` carries no usage.
- **Verifier**: layered assurance (`verify_layers` / `verify_with`:
  non-empty, criteria, JSON shape, secret scan + redaction), claim/evidence
  verification, contradiction detection, `reverify_loop` with a
  `VerifierHook`, "needs human review" outcomes (but no way to actually
  pause for that human — see §4.1).
- **Checkpoint / resume**: atomic writes, checksum + integrity report,
  rotation of last valid checkpoint, `CheckpointStore`, `EventLog`,
  `resume_dag` / `resume_checkpoint_full`, plan fingerprint so a checkpoint
  for a different plan is an error, never mixed.
- **Provenance memory**: `ProvenanceMemory`, `MemoryRecord` with source and
  confidence, supersede chains with fork/dangling validation,
  `CompactionPolicy`, contradiction detection over JSONL memory.
- **Monitor**: one shared bug-monitor sink, correlation ids, parent links,
  structured-facts-only events.

Not present (grep-verified absence): human-in-the-loop interrupt/approval,
agent handoffs, input/tool/output guardrails as a pipeline, token/cost
budgets, evaluation harness, episodic/semantic retrieval, typed shared
state with reducers, time-travel/fork of checkpoints, durable timers or
signals, MCP client/server primitives beyond MCP-style tool-name
sanitisation in the gateway.

## 2. Licences — what we may learn from, and the rule we follow

| Project | Licence (library) | Status note |
|---|---|---|
| LangGraph | MIT (paid server package is Elastic License 2.0 — avoid) | Active |
| AutoGen | MIT code / CC-BY-4.0 docs | Maintenance mode; successor is Microsoft Agent Framework (MIT) |
| CrewAI | MIT | Active |
| OpenAI Agents SDK | MIT | Active, pre-1.0; successor to Swarm |
| OpenAI Swarm | MIT | Replaced by Agents SDK |
| DSPy | MIT | Active |
| Temporal (server + SDKs) | MIT | Active |
| MCP specification / SDKs | Open spec; SDKs MIT/Apache-2.0 | Spec revision 2026-07-28 deprecated sampling, roots, logging |

Rule for this project regardless of licence: **patterns yes, code no.**
Every sketch below is written from the pattern description, in our own
Rust idioms, against our own traits. MIT would permit copying with
attribution, but native reimplementation keeps the single-binary,
no-dependency design and avoids licence-notice bookkeeping. The one
hard exclusion: LangGraph's Elastic-licensed server package — do not
study or mimic its server-specific features; the MIT library patterns
below are the reference.

## 3. Patterns extracted, by source

### 3.1 LangGraph — explicit state machine

- **Typed shared state + reducers**: nodes receive state, return *partial
  updates*; each field has a reducer deciding merge semantics (overwrite
  vs append). Parallel branches merge through reducers instead of racing.
- **Conditional edges**: router function `state -> next node`; cycles are
  first-class (retry loops), bounded by a recursion/step limit.
- **Checkpoint per super-step**, keyed by thread id: persistence, resume,
  and interrupts are the same mechanism.
- **Interrupts**: static (`interrupt_before/after` a node) or dynamic
  (`interrupt(payload)` inside a node); run returns the payload, later
  `Command(resume=value)` continues. Requires a checkpointer.
- **Time travel**: replay from a prior checkpoint (nodes after it
  re-execute, including LLM calls and interrupts) or fork via
  `update_state` on a prior checkpoint, leaving original history intact.
- **Subgraphs** as composable nodes, optionally with their own checkpointer.

Lesson for us: our DAG is acyclic and node results are strings passed to
dependents. Reducers + typed state are the missing generalisation; cycles
we already emulate via repair/reverify loops, so full cyclic graphs are
lower priority than interrupts and fork.

### 3.2 AutoGen — conversation as coordination

- **Teams**: `RoundRobinGroupChat`, `SelectorGroupChat` (model picks next
  speaker), `Swarm` (explicit handoff messages), `MagenticOneGroupChat`
  (orchestrator with task ledger + progress ledger).
- **Termination conditions** as composable predicates (max turns, text
  mention, token usage, timeout) — a clean, reusable idea.
- **Event-driven actor core** underneath AgentChat; stateful teams keep
  full history until reset. Weak long-term memory story.
- Magentic-One's **two ledgers** (task ledger: facts/guesses/plan;
  progress ledger: is it done, who acts next, are we looping) are a
  strong planning/reflection pattern worth adapting.

Lesson: selector/round-robin group chat is mostly a cost multiplier for
our use case; termination-condition composition and the progress-ledger
"are we looping?" check are cheap wins. AutoGen is in maintenance mode —
treat as pattern source only.

### 3.3 CrewAI — roles, tasks, flows

- **Agent = role + goal + backstory**, **Task = description +
  expected_output**, **Crew** runs `sequential` or `hierarchical`
  (manager agent plans, delegates, validates). `max_iter` caps per-agent
  reasoning steps.
- **Flows**: event-driven control (`@start`, `@listen`, `@router`), typed
  state, `@persist` state saving, `@human_feedback` review steps.
- **Memory**: unified `Memory` (formerly short-term / long-term / entity)
  with scoped paths, private entries, and read-only memory slices across
  scopes; vector-backed recall.
- **Guardrails per task** and structured task outputs.

Lesson: `expected_output` per task is our verifier criteria by another
name — already covered. Scoped memory with private entries and read-only
slices maps well onto our provenance memory and multi-section tool
(news/scanner/media should not all write everywhere). Hierarchical
manager = our planner role + DAG; already covered in spirit.

### 3.4 OpenAI Agents SDK / Swarm — few primitives, handoffs

- **Agent** (instructions + tools + handoffs + output type), **Runner**
  loop, **Handoff** exposed to the model as a tool
  (`transfer_to_<agent>`), optionally with input data and history
  filtering/collapsing. **Agents-as-tools** keeps control with the caller
  (our DAG node calling a sub-agent is closer to this).
- **Guardrails**: input (first agent), output (final agent), and tool
  input/output guardrails; a tripwire stops the run. Blocking vs parallel
  execution matters when tools have side effects.
- **Human-in-the-loop**: approval-gated tools (`needsApproval`) pause the
  run until the app approves/rejects; run state is serialisable.
- **Sessions**: automatic history load/append across runs (SQLite/Redis/…).
- **Tracing**: spans for generations, tool calls, handoffs, guardrails;
  sensitive-data inclusion is a switch — and default export to a vendor
  is exactly what we must *not* do; our local monitor is the right sink.
- **Structured output** via output type + schema validation.

Lesson: handoffs, guardrail tripwires, and tool approval are the three
primitives we lack. Sessions ≈ our checkpoint + memory, already covered.

### 3.5 DSPy — signatures, metrics, optimisers

- **Signature** = typed input/output contract for a step (what, not how);
  **Module** = strategy (`Predict`, `ChainOfThought`, `ReAct`) over a
  signature; same signature, different strategy.
- **Metric** = plain scoring function over (example, prediction);
  **Evaluate** runs a devset and reports aggregate score — measure the
  un-optimised baseline first.
- **Optimisers** (`BootstrapFewShot`, `MIPROv2`, `GEPA`) compile a
  program: search instruction wording + few-shot demos that maximise the
  metric, using traces the metric scored as correct. Cache can fool
  evaluation; the metric *is* the spec — the optimiser selects for
  whatever it rewards.

Lesson: we don't need prompt auto-optimisation soon, but signature-typed
steps + metric + devset evaluation is exactly the eval harness we lack,
and "keep traces the verifier scored correct as few-shot demos" is a
natural fit for our verifier + provenance memory (procedural memory).

### 3.6 Temporal — durable execution

- **Workflow vs Activity split**: workflow code is deterministic
  orchestration (no I/O, no clock, no randomness); every side effect —
  LLM call, tool call, DB query — is an Activity with its own timeout
  and retry policy.
- **Event history + replay**: every consequential step is appended to a
  durable history; after a crash the workflow replays against history,
  recorded activity results are returned without re-executing side
  effects; divergence raises a non-determinism error instead of
  corrupting state.
- **Signals** (fire-and-forget external messages), **updates**
  (validated request/response), **queries** (read-only state inspection),
  **durable timers** (parked workflows consume no worker), **heartbeats**
  with progress details so a retry resumes mid-activity,
  **continue-as-new** to bound history size by compacting state.
- **Idempotency is the caller's job**: an activity may run more than
  once; at-most-once needs explicit configuration.

Lesson: we should *not* adopt a Temporal server (operational weight,
single-binary goal). Adopt the discipline: deterministic orchestration
core, side effects only through recorded dispatch, idempotency keys on
tool calls (we have dispatch records — extend them), signals/timers as
checkpointed state rather than held threads, continue-as-new ≈ our
compaction policy applied to event logs.

### 3.7 MCP agent patterns

- **Control hierarchy is the design rule**: tools are model-controlled,
  resources are application-controlled, prompts are user-controlled.
  Choose the primitive by who decides, not by data shape.
- **Tools**: name/description/`inputSchema` (JSON Schema), optional
  `outputSchema`, annotations as *untrusted* hints unless the server is
  trusted; discovery via `tools/list` (paginated).
- **Resources**: URI-identified data the host attaches; **prompts**:
  user-invoked templates returning structured messages.
- **Elicitation**: server asks the user for structured input mid-task
  (accept/decline/cancel) — the MCP-native HITL channel.
- **Sampling and roots are deprecated** (spec 2026-07-28): call the model
  provider directly instead of borrowing the host's model; pass
  directories via tool parameters/resource URIs and enforce sandboxing at
  OS level, never via roots.
- Long-running work belongs in a **tasks** pattern (create, poll, cancel)
  rather than a held-open request.

Lesson for our gateway/media/website tools exposed via MCP: publish
media/news/scanner capabilities as tools with strict input/output
schemas and side-effect annotations we treat as untrusted on the client
side; expose provenance memory and monitor summaries as resources
(application-controlled, read-only); expose section workflows as prompts
(user-controlled); route approvals through elicitation where the host
supports it, falling back to our own interrupt state (§4.1). Do not build
on sampling/roots.

### 3.8 Cross-cutting: planning/reflection, memory, evaluation, budgets

- **Planning loops**: ReAct (interleave reason/act — our loop today),
  Plan-and-Execute (plan first, cheaper executors, replan on failure),
  Reflexion (evaluator + verbal self-critique stored in episodic memory,
  retry with the lesson in context). Default: ReAct with hard caps; add
  planning for long horizons, reflection only where a real evaluator
  exists — ours does (verifier), which makes Reflexion unusually viable.
- **Memory taxonomy** (CoALA): working (current state/context),
  episodic (what happened — timestamped trajectories), semantic (what is
  true — distilled facts), procedural (how — skills/prompts/playbooks),
  plus forgetting as a production control layer. Retrieval scored by
  relevance + recency + importance; consolidation distils episodes into
  semantic facts; memory poisoning/staleness are first-class risks.
- **Evaluation**: trajectory-level, not just final answer — end-task
  success, step/tool-selection precision and recall, argument
  correctness, ordering/duplicate/termination, guardrail and approval
  safety, cost/latency per task. Real model against a faked deterministic
  world; never average away a safety dimension. Golden sets from real
  failures; guardrail metrics must not regress.
- **Cost budgets**: correctness alongside latency/cost/compute under
  declared budgets; cost per *resolved* task, not raw tokens; reasoning
  tokens are billed and often under-counted by observability tools —
  price from our own rate table.

## 4. Missing capabilities, ranked by value / effort

Effort: S ≈ days, M ≈ 1–2 weeks, L ≈ month+. Value judged for *our*
tool: single binary, website models (slow, flaky, no usage reporting),
gateway models, media/news/scanner sections, one user who approves.

### Tier 1 — do next

**4.1 Human-in-the-loop interrupts (value ★★★★★, effort S–M)**
LangGraph `interrupt()` + OpenAI tool approval + MCP elicitation, one
mechanism. Today the verifier can say "needs human review" and the loop
can pause between steps, but nothing can pause *for a decision* and
resume with the answer.

```rust
pub enum Interrupt {
    Approval { action: String, detail: serde_json::Value }, // approve/reject/edit
    Input    { prompt: String, schema: serde_json::Value }, // elicitation-style
}
pub enum Resume { Approved, Rejected(String), Edited(serde_json::Value),
                  Input(serde_json::Value) }
// LoopStatus::Interrupted(Interrupt) — checkpointed like Paused today.
// ToolSpec gains `needs_approval: bool` + side-effect class (see 4.2);
// dispatch intent is persisted BEFORE asking, so resume never re-asks
// for an already-approved call (idempotency key = dispatch_key).
```

Resume entry point mirrors `resume_checkpoint_full`: load, check plan
fingerprint, apply `Resume`, continue. CLI/console surface: list pending
interrupts, approve/reject from the unified binary. This also unblocks
safe write-tools in media/scanner sections.

**4.2 Guardrail pipeline (★★★★★, S)**
Input / tool-input / tool-output / output checks as composable tripwires,
generalising today's secret scan and `CapabilityProfile` allow-list.

```rust
pub enum GuardrailVerdict { Pass, Tripwire(String), Redact(String) }
pub trait Guardrail: Send + Sync {
    fn check_input(&self, text: &str) -> GuardrailVerdict { Pass }
    fn check_tool_call(&self, call: &ToolCall) -> GuardrailVerdict { Pass }
    fn check_tool_result(&self, tool: &str, out: &str) -> GuardrailVerdict { Pass }
    fn check_output(&self, text: &str) -> GuardrailVerdict { Pass }
}
// Built-ins: SecretGuardrail (exists in assurance.rs), ArgSchemaGuardrail
// (validate ToolCall args against ToolSpec JSON Schema before dispatch),
// SideEffectGuardrail (ReadOnly|Write|Destructive per tool; destructive
// requires interrupt approval), InjectionGuardrail (tool results are data,
// never instructions — strip/flag instruction-like content, esp. from
// website models and news fetch).
```

Blocking, deterministic, local — no extra model call by default; an
optional model-based guardrail can be a `ModelProvider` call charged to
the budget (4.3).

**4.3 Token / cost / time budget ledger (★★★★★, S–M)**
Extend call-count budget to a ledger. Website models report no usage, so
estimate tokens locally (chars/4 heuristic, marked `estimated: true`)
and price gateway models from a local rate table.

```rust
pub struct Usage { pub input_tokens: u64, pub output_tokens: u64,
                   pub estimated: bool }
pub struct Budget { pub max_calls: usize, pub max_tokens: u64,
                    pub max_cost_micro_usd: u64, pub deadline: Option<Instant> }
// ModelResponse gains `usage: Option<Usage>`; BudgetLedger is shared
// (atomic) across DAG nodes like today's call counter, persisted in the
// checkpoint, reported per node/agent/section in the monitor.
// Soft limit (80%) -> warn + prefer cheaper model via gateway routing;
// hard limit -> BudgetExhausted, resumable with a larger budget.
```

**4.4 Evaluation harness (★★★★☆, M)**
DSPy metric/devset discipline + trajectory scoring, reusing
`MockProvider` and the monitor. This is also our live-proof rule made
repeatable.

```rust
pub struct EvalCase { pub id: String, pub goal: String,
                      pub allowed_tools: Vec<String>, pub forbidden_tools: Vec<String>,
                      pub criteria: Vec<String>, pub max_calls: usize }
pub struct EvalScore { pub task_pass: bool, pub tool_precision: f64,
                       pub tool_recall: f64, pub trajectory_ok: bool,
                       pub guardrail_ok: bool, pub approval_ok: bool,
                       pub calls: usize, pub tokens: u64, pub cost_micro_usd: u64 }
// Runner: real provider (gateway/website) against faked tool registry
// (deterministic fixtures); safety dimensions are gates, never averaged.
// Cases stored as JSONL beside evidence/; every real failure becomes a case.
```

**4.5 Episodic + semantic memory with consolidation (★★★★☆, M)**
Our provenance memory is semantic-leaning (facts, supersede, confidence)
but has no episodes and no retrieval ranking.

```rust
pub struct Episode { pub id: String, pub at: u64, pub section: String,
                     pub goal: String, pub outcome: String,
                     pub lesson: Option<String>, /* Reflexion */
                     pub trajectory_ref: String /* event-log id */ }
// Recall: score = relevance (token overlap now; embeddings later only if
// a local model is available) + recency decay + importance; scoped by
// section with read-only slices across sections (CrewAI pattern).
// Consolidation job: episodes -> candidate semantic facts -> verifier
// contradiction check -> ProvenanceMemory write with source=episode id.
// Forgetting: decay unused episodes; retire contradicted facts (exists).
```

### Tier 2 — soon after

**4.6 Agent handoffs + agents-as-tools (★★★★☆, S–M)**
Handoff as a synthetic tool `transfer_to_<agent>` resolved by the loop,
with history filter (full / summary / last-N) and a handoff budget to
prevent ping-pong; agents-as-tools already approximated by DAG nodes —
formalise as `SubAgentTool` wrapping `AgentInstance`. Record handoffs in
evidence/monitor like tool calls.

**4.7 Typed shared state with reducers (★★★☆☆, M)**
Generalise node string results into a `StateBag` of named channels, each
with `Reducer::{Overwrite, Append, MergeJson, Max}`; fan-in merges via
reducers instead of string concatenation; branch conditions read state.
Keep the string path as the default channel for compatibility.

**4.8 Checkpoint fork / time-travel (★★★☆☆, S–M)**
`CheckpointStore` already keeps history; add `fork(checkpoint_id,
state_patch) -> new_run_id` (original untouched) and `replay_from(id)`
with the explicit warning that model/tool calls after the point
re-execute. Invaluable for debugging website-model flakiness and for
"try the other branch" without re-running the whole DAG.

**4.9 Durable timers + signals, local edition (★★★☆☆, M)**
No server: a `pending/` directory of checkpointed waits
(`WaitUntil(timestamp)`, `WaitSignal(name)`) scanned by the unified
binary on start / by a lightweight watcher; signals delivered as files
or CLI commands (`signal <run-id> approve|input ...`), which is also the
transport for 4.1 approvals. Heartbeat detail: long tool calls record
progress in the dispatch record so a retry resumes instead of restarting
(media renders benefit most).

**4.10 Reflexion loop on verifier failure (★★★☆☆, S)**
We have repair attempts; add a stored lesson: on final verifier
rejection, one model call writes "what went wrong / what to do
differently" into episodic memory (4.5), injected into the next attempt
or next run of the same goal. Bounded: max lessons per goal, lessons
expire, never injected across sections without scope check.

**4.11 Structured step signatures (★★★☆☆, S–M)**
DSPy-lite: `StepSignature { inputs, outputs: Vec<Field{name, type,
description}> }` on `PlanStep`; prompt is generated from the signature,
output parsed + schema-validated, one bounded format-repair retry.
Makes planner output and verifier criteria machine-checkable instead of
prose. Full prompt optimisation (BootstrapFewShot-style demo selection
from verifier-passed traces) is Tier 3.

### Tier 3 — later / only if needed

- **4.12 Selector group chat / debate** (★★☆☆☆, M): model picks next
  speaker among factory agents with termination conditions. High token
  cost on website models; only for open-ended research tasks, hard-capped.
- **4.13 Prompt/demo optimisation** (★★☆☆☆, L): DSPy-style compile over
  eval cases (4.4) once the harness and signatures exist; optimise
  instructions + few-shot demos per role, ship as versioned procedural
  memory. Never auto-deploy without eval gate + human approval.
- **4.14 Full deterministic replay** (★★☆☆☆, L): Temporal-grade replay
  requires the whole orchestration core to be deterministic and every
  effect journaled. Our checkpoint+dispatch records get 80% of the
  value; revisit only if runs must survive across machines.
- **4.15 Embedding-based recall** (★★☆☆☆, M): only with a local embedding
  model; token-overlap + metadata ranking first (4.5). No cloud vector DB.
- **4.16 Subgraph composition** (★★☆☆☆, M): DAG-as-node once typed state
  (4.7) exists; until then fan-out/fan-in covers the real cases.

### Explicitly not adopting

- A Temporal/LangGraph **server** or any external orchestration service —
  breaks single-binary, offline-first design.
- Vendor tracing export (OpenAI/LangSmith-style) — monitor stays local,
  structured-facts-only.
- MCP **sampling/roots** — deprecated; direct provider calls + explicit
  path parameters + OS-level sandboxing instead.
- Unbounded group chat / hierarchical manager loops without termination
  conditions and budget ledger — cost and loop risk on website models.
- Copying code from any framework above, MIT or not — patterns only,
  implemented natively (see §2).

## 5. Suggested sequence

1. **4.2 guardrails + 4.3 budget ledger** (foundations; small, testable
   with `MockProvider`, protect every later feature).
2. **4.1 interrupts** on top of guardrail side-effect classes; CLI
   approve/reject; elicitation mapping for MCP hosts.
3. **4.4 eval harness** with cases harvested from real failures; gate
   releases on safety dimensions.
4. **4.5 episodic memory + 4.10 reflexion**, then **4.6 handoffs**.
5. **4.7 typed state → 4.8 fork → 4.9 timers/signals → 4.11 signatures**,
   Tier 3 only on demonstrated need.

Each step: native Rust, no new external dependency by default, monitor
events for every new decision point, checkpoint format versioned so old
checkpoints fail closed rather than mis-resume.

## 6. Sources consulted (2026-12-21)

- LangGraph time-travel / interrupts / reducers:
  https://docs.langchain.com/oss/python/langgraph/use-time-travel
- OpenAI Agents SDK handoffs, guardrails, sessions, tracing (summaries of
  official docs): https://resources.rework.com/libraries/ai-terms/what-is-the-openai-agents-sdk ,
  https://agentscamp.com/tools/openai-agents-sdk
- Temporal durable execution, replay, determinism, signals/timers:
  https://github.com/az-said/interlock/blob/HEAD/research/temporal-bar.md ,
  https://docs.agentarea.ai/concepts/execution/durable-execution
- CrewAI vs AutoGen patterns, memory, flows, maintenance status:
  https://dev.to/devtoaaron/crewai-vs-langgraph-vs-autogen-multi-agent-compared-f4o ,
  https://www.aiagre.com/blog/crewai-vs-autogen
- DSPy signatures/modules/optimisers/evaluation:
  https://hub.gazar.dev/tools/dspy/ ,
  https://dev.to/m_t_ramkrushna/dspy-stop-hand-tuning-prompts-write-signatures-and-let-a-metric-pick-the-prompt-448e
- MCP primitives, control hierarchy, elicitation, sampling/roots
  deprecation: https://cli-agent-spec.github.io/research/mcp/ ,
  https://www.ajayk.sh/blog/mcp-resources-prompts-sampling-elicitation-explained/
- Memory taxonomy (CoALA working/episodic/semantic/procedural):
  https://www.syntharatechnologies.com/blog/agent-memory-architectures ,
  https://www.arpitgoliya.com/intelligence-hub/knowledge-base/agent-memory-architecture
- Evaluation harness / trajectory scoring / cost budgets:
  https://dev.to/cybiqon/six-of-our-agents-seventeen-tools-had-never-run-14op ,
  https://yubol-bobo.github.io/ace-the-system-design-interview/pages/guide/llm/llm-evaluation.html
- Planning/reflection loops (ReAct, Plan-and-Execute, Reflexion):
  https://careerstack.dev/agent-planning-reasoning-guide ,
  https://modernaiguide.dev/docs/foundations/planning-and-reflection
- Licences / project status cross-check:
  https://www.opsware.co/blog/langgraph-alternatives/ ,
  https://omega.build/blog/best-ai-agent-orchestration-platforms-2026/ ,
  https://output.ai/blog/choose-open-source-ai-agent-framework
- Our own code: `crates/orchestration/src/{lib,agent_loop,assurance,checkpoint,monitor}.rs`,
  `crates/gateway/src/tools.rs` (read 2026-12-21; not modified).
