# Agent behavior inventory — wave 19 (research only)

Ali's target: an agent that copies the *behaviors and planning* of
**Skydive** exactly, is all-doing like Muse, and meets a stronger
standard. This document is the row-by-row inventory for that work.
It is research/inventory only: no code was changed for it.

## Source hierarchy and licence rule

1. **Primary — OpenAI Skydive** (proprietary product; public behavior
   only, no code, prompts, or assets copied).
2. **Secondary — Skyvern** (AGPL-3.0; behavior ideas only, **no code
   copy** — AGPL code cannot merge into this MIT OR Apache-2.0
   workspace).
3. **Tertiary — OpenAI Operator / CUA / ChatGPT agent** (proprietary;
   public behavior only), used where Skydive's public record is thin
   (takeover/watch/confirm, prompt-injection defenses, tool suite).

"Exact copy" in this document means exact *observable behavior*
(loop shape, controls, pauses, stops, outputs), reimplemented
clean-room in native Rust. It never means copying proprietary or
AGPL implementation, prompts, or model weights. Where Ali's
stronger standard conflicts with a source behavior (for example
exactly-once dispatch, verified Done, proven/unproven reporting),
the stronger behavior wins and the row says so.

## Verified Skydive facts (official OpenAI sources)

- **Launch:** December 14, 2026, in the ChatGPT desktop app for
  macOS, to Pro users outside the EEA/UK/Switzerland and Business
  Premium users globally. OpenAI's product index lists "Meet
  Skydive" as Product, Dec 14, 2026.
  <https://openai.com/index/meet-skydive/> and
  <https://openai.com/news/product-releases/>
- **Windows:** update on the same launch page dated **December 18,
  2026**: "Skydive is now available in the ChatGPT desktop app for
  Windows." <https://openai.com/index/meet-skydive/>
- **Model:** GPT-6.1 Terra (Skydive appendix of the GPT-6.1 Terra
  system card addendum).
  <https://deploymentsafety.openai.com/gpt-6-1-terra>
- **Perception:** a live video feed of the entire desktop, seen
  continuously including while actions run — explicitly replacing
  the screenshot → act → screenshot loop. Voice goes in as a stream
  of audio tokens. Images/video/audio are stated never stored or
  retained, and not trained on.
  <https://openai.com/index/meet-skydive/>
- **Input:** speak or type, switch mid-session, often starts the
  first step while the user is still describing the request; new
  instructions can be given while it works (steering).
  <https://openai.com/index/meet-skydive/> and
  <https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows>
- **Overlay communication:** text, drawings, and annotations on an
  overlay on top of the screen (for example circling where to
  click when teaching); overlay text/background color customizable
  by asking; user can ask to clear a pointer/drawing/note or hover
  and select its X. Same two sources as above.
- **Guide vs do:** can guide the user through a task (point/explain)
  or carry it out with its own cursor.
  <https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows>
- **Stop/takeover:** on-screen stop button, **Escape twice** (Help
  Center: on Mac, Esc twice within 1 second; if a blinking cursor
  is in the text field, use Stop instead), or the session shortcut.
  User inputs are prioritized over agent inputs; moving the mouse
  takes control. Help Center adds the honest caveat: moving the
  mouse or typing *can pause* Skydive but some actions may
  continue, and when the user stops moving the mouse Skydive may
  take the pointer again. Same two sources as above.
- **Sensitive review:** asks for review and pauses a few seconds
  before certain actions, e.g. sending a message or permanently
  deleting files. Real-time safeguards check what it is about to
  say or do and can block the response or stop the action before
  it happens. <https://openai.com/index/meet-skydive/>
- **Speed:** over 10x faster than ChatGPT's existing computer use;
  response time 17x faster on Default, 26x on Fastest (Pro 500),
  versus GPT-6.1 Terra Fast in existing computer use; OSWorld 2.1
  about 2 min/task versus 11 min before at similar accuracy
  (reported median human time 1.6 h/task). Cursor/action speed is
  user-adjustable: Help Center **Action speed** Deliberate /
  Balanced (default) / Fast, independent of **Model speed**
  Default / Fastest. Same two sources as above.
- **Entry/setup:** Skydive icon at bottom-left of the ChatGPT
  desktop app next to the profile; then icon, dock/taskbar, or
  keyboard shortcut (Mac default Control+Space; Mac Command+D
  toggles Voice/Typing). Mac setup asks Screen Recording, then a
  separate Accessibility / Device Control permission to click and
  type, optional microphone. Windows: select Skydive in the
  sidebar, follow setup prompts, optional microphone; settings
  from the Skydive menu on the Windows taskbar. Mac requires
  macOS 26 or later. Help Center source above.
- **Custom instructions:** persistent "how I like to work"
  instructions in Skydive settings (example: prefer Apple Mail).
  Help Center source above.
- **Usage/budget behavior:** shares ChatGPT Work/Codex allowance;
  background listening counts; usage notices at 10–90%; first time
  at 50% or more of the 5-hour or weekly allowance it pauses,
  stops listening, and asks to continue; credits charged per
  second (50/min Default, 500/min Fastest). Help Center source
  above and
  <https://help.openai.com/en/articles/12642688-chatgpt-rate-card-for-plus-pro-and-business>

### Unknowns in the public Skydive record (do not invent)

- Exact action vocabulary (drag? scroll deltas? key chords?
  multi-monitor? clipboard?) — public pages say click, type,
  navigate apps; no driver contract is published for Skydive.
- Whether DOM/accessibility-tree data supplements the video feed,
  frame rate/resolution, and grounding method.
- Decomposition/planning internals, subagents, memory across
  sessions, scheduling, workflow blocks, extraction schema,
  downloads/uploads as first-class operations, artifacts/reporting
  format, and parallel tasks — none documented for Skydive; rows
  below mark these "not documented" and take the behavior from
  Skyvern (secondary) or Operator/ChatGPT agent (tertiary) or
  Ali's all-doing standard instead.
- Full sensitive-action list beyond send-message/permanent-delete
  examples; prompt-injection specifics for Skydive (system-card
  appendix fetched here covers alignment/monitorability evals, not
  an injection score).
- Windows minimum version and full Windows region list were not in
  the official pages fetched; macOS 26+ is documented.

## Current unified equivalent — audit basis (wave 18)

- `docs/agent-core-wave18.md` + `crates/orchestration/src/agent_core.rs`:
  goal intake, cited local research, plan DAG, parallel subagents
  on scoped threads, workspace-confined file tools, allowlisted
  argv commands, approvals, checkpoint/resume, one repair retry,
  acceptance verification, run memory, scheduling store,
  proven/unproven report. Browser/computer/GitHub connectors fail
  closed there.
- `crates/orchestration/src/planner.rs`: deterministic rule-based
  decomposition of explicitly structured requests; free-form
  decomposition is a model job.
- `crates/orchestration/src/agent_loop.rs`: DAG patterns (chain,
  fan-out/in, map-reduce, conditional, bounded loop), join modes,
  sub-workflows, per-node retry with recorded backoff,
  exactly-once tool dispatch, cancellation, shared budget.
- `crates/orchestration/src/hitl.rs`: approval/input/step-review
  interrupts, side-effect classes, timeout policy (destructive
  never auto-approves).
- `crates/orchestration/src/{mission,assurance,checkpoint,episodic,vector_memory,monitor,templates,control_plane}.rs`:
  mission runner, claim-evidence verification, checkpoints,
  provenance/episodic/vector memory, monitor timeline audit, role
  templates, capability catalog with honest live tiers.
- `docs/browser-use.md` + `crates/website/src/browser_use.rs`:
  fused screenshot + DOM + accessibility perception, indexed
  elements, grounding, fixed action vocabulary, safety gates,
  human-only refusals (sign-in/CAPTCHA/secret typing), exactly-once
  retry rules, stuck/step caps, timeline/monitor. Fixture-proven;
  real-tab proof pending. No download/upload/eval action by design.
- `docs/computer-use.md` + `crates/core/src/computer_use.rs`:
  screenshot-metadata + accessibility observation, deterministic
  grounding with ambiguity refusal, fixed actions incl. launch-app
  (off by default), risk classification, approval modes,
  idempotent-only retry, verified Done, redacted JSONL timeline.
  Dry-run proven; Linux executor command plans only (no live
  desktop proof); Windows executor is a fail-closed stub; no
  AT-SPI collector; planner is a trait with a scripted proof, no
  live vision model wired.
- `crates/gateway/src/guardrails.rs`: prompt-injection heuristics,
  secret/PII masking (injection action log-only by default).
- No voice input, no overlay/annotation surface, no live video
  perception, no cursor-speed control, no Esc-twice stop, no
  guide-mode pointing in the agent surfaces audited.

## Status legend

- **exact** — behavior present with the same observable contract.
- **better** — present and stronger than the source behavior.
- **partial** — present in part, fixture/scripted only, or not
  wired to the live surface.
- **missing** — not present.
- **manual** — human-only by design or provable only on Ali's
  machine/account; the agent must hand off, never simulate.

Wave 19 target priority: **P0** = Skydive-defining behavior,
**P1** = all-doing completeness, **P2** = production hardening.

## A. Skydive primary inventory

| # | Behavior (source) | Current unified equivalent | Status | Wave 19 target |
| --- | --- | --- | --- | --- |
| A1 | Words into actions on the real desktop: click, type, navigate across apps in real time [S1] | Computer-use loop + dry-run executor; Linux plans only, Windows stub; no live desktop proof | partial | P0: real Windows `SendInput` + UIAutomation backend and live proof on Ali's machine; Linux live proof where a desktop exists |
| A2 | Live video feed of entire desktop, seen continuously incl. during actions; replaces screenshot loop [S1] | Discrete screenshot metadata per step (computer) / screenshot+DOM+AX per step (browser) | missing | P0: continuous frame stream perception with frame timestamps, change detection, and action-while-watching; keep DOM/AX fusion as the stronger layer |
| A3 | Voice input as streamed audio tokens; start before user finishes speaking [S1][S2] | No voice input in agent surfaces | missing | P0: streaming speech input with partial-intent start (first step may begin, side effects still gated) |
| A4 | Type or speak, switch mid-session (Mac Command+D Voice/Typing) [S1][S2] | Text goals only | partial | P0: one session, voice/text toggle without losing state |
| A5 | Steering while working: new instructions mid-task, change direction, feedback [S1][S2] | HITL interrupts and approval pause/resume; no mid-action steering channel | partial | P0: interruptible steering queue applied at next safe action boundary, acknowledged in overlay/timeline |
| A6 | Overlay text, drawings, annotations; circle where to click; customizable colors [S1] | No overlay surface | missing | P0: overlay renderer (text, pointer, circle, arrow, highlight) with clear-on-request and hover-X |
| A7 | Guide mode vs do mode: point/explain, then "do it for me" with own cursor [S2] | ReadOnly/ObserveOnly modes exist; no pointing/teaching behavior | partial | P0: explicit Guide / Do / Watch modes sharing one perception |
| A8 | Stop immediately: stop button, Esc twice, session shortcut [S1][S2] | Cancellation token (DAG/loop); no global Esc-twice or stop-button surface | partial | P0: global stop (button + Esc twice within 1 s + shortcut) that halts dispatch and proves no further action |
| A9 | User input prioritized; take control by moving mouse; may resume after [S1][S2] | Human approver gates actions; no live pointer arbitration | missing | P0: pointer/keyboard arbitration — user movement pauses agent, explicit resume, never fight the user |
| A10 | Sensitive review: pause a few seconds + ask review before send/delete-type actions [S1] | Approval gates for destructive/sensitive/payment/send/submit; destructive always confirms | better | P0: keep stronger gate; add Skydive-style timed review pause as the UX, with exact action preview |
| A11 | Real-time safeguards check about-to-say/do, can block/stop before it happens [S1] | Pre-dispatch safety classification + policy + approver; gateway guardrails | partial | P0: synchronous pre-action safeguard stage in the live loop with block/stop verdicts in timeline |
| A12 | Fast cursor: adjustable mouse/action speed Deliberate/Balanced/Fast, separate from model speed [S1][S2] | No cursor-speed control; actions are discrete | missing | P0: action-speed setting controlling cursor path speed, click/type cadence; model-speed separate |
| A13 | Speed standard: 17x/26x response, ~2 min vs 11 min OSWorld 2.1 at similar accuracy [S1] | No latency benchmark; step loop is model-latency bound | missing | P0: measure see-to-act latency and task time on a local desktop benchmark; report honestly, never claim Skydive numbers |
| A14 | Entry: sidebar icon, dock/taskbar icon, keyboard shortcut from any app [S1][S2] | CLI/MCP probes + webchat; no global desktop entry | missing | P1: global shortcut + tray/dock entry opening the agent overlay |
| A15 | Setup permissions: screen see vs click/type as separate grants, optional mic [S2] | Policy modes + allowlists; no OS permission flow | partial | P1: staged permission setup (see, control, mic) each revocable, fail closed when missing |
| A16 | Custom instructions persist across sessions [S2] | Memory stores exist; no user custom-instruction surface for the desktop agent | partial | P1: custom instructions applied to planner, shown/editable, never overriding safety |
| A17 | Privacy: video/audio never stored or trained on; possible transcript/summary/action record only if flagged [S1][S2] | Screenshot bytes never in timeline/logs; typed text length-only; redaction | better | P0: keep; extend to video/voice: no retention by default, flagged-only transcript/summary |
| A18 | Usage budget: listening counts, notices, 50% pause-and-ask, per-second credits [S2] | Shared call/token/cost/wall-time budget with reservations | partial | P1: time-based budget for live sessions with notices and pause-and-ask thresholds |
| A19 | Works alongside user; creative decisions stay human, execution delegated [S1] | Approval + HITL design matches intent | exact | Keep; make it visible in overlay (what/why/next) |
| A20 | Waits for apps/sites like a human; app rate limits bound speed [S1] | Wait action, verify-after-act, stuck detection | partial | P1: adaptive wait on visual/DOM settle signals instead of fixed sleeps |
| A21 | Decomposition/planning internals | Not documented for Skydive | missing (unknown) | Use B/C rows: planner DAG + model decomposition; do not claim Skydive parity here |
| A22 | Parallel tasks/subagents | Not documented for Skydive (Operator had parallel tasks, C-row) | partial | Keep DAG parallelism; one desktop pointer means desktop actions serialize (see C) |
| A23 | Memory across sessions | Not documented for Skydive beyond custom instructions | better | Keep provenance/episodic/vector memory with supersede + recall |
| A24 | Scheduling, workflow blocks, extraction schema, downloads/uploads, artifacts | Not documented for Skydive | partial | Take from Skyvern rows (B) under Ali's all-doing standard |

[S1] <https://openai.com/index/meet-skydive/>
[S2] <https://help.openai.com/en/articles/20001745-using-skydive-on-mac-and-windows>

## B. Skyvern secondary inventory (behavior ideas only, AGPL-3.0)

Sources: <https://www.skyvern.com/docs/concepts>,
<https://www.skyvern.com/docs/reference/blocks>,
<https://github.com/skyvern-ai/skyvern> (AGPL-3.0 licence).

| # | Behavior (source) | Current unified equivalent | Status | Wave 19 target |
| --- | --- | --- | --- | --- |
| B1 | Loop: screenshot + interactive elements → LLM picks click/type/select/scroll/upload/extract → Playwright acts → goal check → repeat | Browser-use loop observe→plan→ground→gate→act→re-observe→verify; fixture-proven | partial | P0: live-tab proof in the one already-open browser; add select/upload actions (gated) |
| B2 | Planner–Agent–Validator separation; validator failure feeds planner retry | Planner + agent loop + assurance/verifier + repair retry | better | Keep; name the three roles explicitly in the live loop timeline |
| B3 | Saved reusable agents/workflows: sequence of blocks + typed inputs, run by hand/schedule/code | DAG + sub-workflows + templates; no saved block-workflow surface | partial | P1: saved workflow definitions with typed inputs (`string/integer/float/boolean/json/file/credential-ref`) |
| B4 | Block catalog: Browser Task/Action, Extraction, Login, Go to URL, Print Page | Navigate/click/type/scroll/drag/key/wait/screenshot; no login/print blocks | partial | P1: Go-to-URL exact, Print-to-PDF/PNG artifact; Login stays manual (A/C safety), never credential typing by agent |
| B5 | Control flow blocks: Loop (for-each/while), Conditional, AI Validation, Code, Agent/Agent Trigger, Wait, Terminate | DAG conditional/loop patterns, verifier gate, sub-workflows | partial | P1: block-level loop/conditional/terminate with per-iteration failure policy (stop/continue/skip) |
| B6 | Data blocks: Web Search, Text Prompt, File Parser, Sheets Read/Write | Research (local files), model connector, media/document tools elsewhere in the tool | partial | P1: text-prompt + file-parser blocks wired to existing native parsers; web search via connector, fail closed |
| B7 | File blocks: File Download, Cloud Storage, PDF Fill, Split PDF; complete-on-download | No browser download/upload action by design | missing | P1: gated download-to-workspace (checksum, size cap, quarantine) and upload-from-workspace (approval, exact file) |
| B8 | Communication blocks: Send Email, HTTP Request, Human Interaction, Email Inbox | HITL interrupts; external sends refused in agent core | partial | P1: HTTP request block (allowlist, no secrets in logs); email/human blocks only as approved external steps |
| B9 | Block outputs referenced downstream (`{{ label_output }}`) | DAG node outputs feed dependents; no template reference language | partial | P1: typed output references with validation before run |
| B10 | Extraction with JSON Schema (`data_schema`), generate-schema help, Parquet export | Assurance JSON-shape criteria; no extraction block | missing | P1: extraction action returning schema-validated JSON, retry once on invalid, then fail honestly |
| B11 | Run record: recording, screenshot per action, reasoning per action, output, downloaded files; statuses created/queued/running/paused/completed/failed/terminated/timed_out/canceled | AgentReport + timeline + monitor; no video recording or per-action screenshots stored | partial | P1: run artifacts bundle (timeline, screenshots where permitted, outputs, files, hashes) with the same status vocabulary |
| B12 | Human Interaction block pauses run (`paused`) for a person | HITL approval/input/step-review interrupts | exact | Keep; surface as a named block/step in workflows |
| B13 | Browser sessions/profiles persist login between runs | One-browser rule: attach to already-open tab, profile preserved, never launch/reset | better | Keep one-browser rule; no profile copying or cookie access |
| B14 | Credentials stored encrypted, LLM sees placeholder, real value typed by system; 2FA methods; secret scrubbing | Agent never types secrets; sign-in/CAPTCHA/secret fields are human-only refusals | manual | Keep manual: Ali signs in / solves checks; never store or type his credentials or codes |
| B15 | Schedules: repeat pattern + timezone or cron/interval, min 5 min apart | ScheduleStore one-shot/recurring, due computation, no catch-up storm; host loop calls `due` | partial | P1: timezone-aware cron + host runner wiring + run history |
| B16 | Webhooks: signed (HMAC) run-result callback | No webhook surface in agent core | missing | P2: signed completion webhook, opt-in, no secret payloads |
| B17 | Engines per block (Skyvern 3.0/1.0/2.0, OpenAI/Anthropic CUA enterprise), max-steps override, error-code mapping | Model provider seam + step caps; no per-block engine choice | partial | P2: per-node model/engine choice from connected providers only; custom error codes |
| B18 | Studio: Ember chat builds/edits blocks, live browser pane, run timeline pane | Webchat + console; no workflow studio | missing | P2: studio surface (build by chat, editor, live view, run timeline) after P0/P1 loop proof |
| B19 | Continue-on-failure per block; loop failure policies | Dependents of failed nodes block; joins Any/AtLeast/AnySettled | partial | P1: explicit continue-on-failure flag per node with evidence |
| B20 | MCP/API/SDK access to tasks and workflows | MCP probes only for browser/computer; `run_goal` not exposed via web API/MCP (wave 18 limit) | partial | P1: expose run/status/report via MCP + API with approval binding |

## C. Operator / CUA / ChatGPT agent tertiary inventory

Sources: <https://openai.com/index/introducing-operator/>,
<https://openai.com/index/introducing-chatgpt-agent/>,
<https://developers.openai.com/api/docs/guides/tools-computer-use-sdk-drivers>,
<https://openai.com/index/operator-system-card/>

| # | Behavior (source) | Current unified equivalent | Status | Wave 19 target |
| --- | --- | --- | --- | --- |
| C1 | CUA loop: screenshot perception → reasoning over current+past → mouse/keyboard action, until done or input needed | Computer/browser loops with history + verified Done | partial | P0: live model planner wired (connected model), history compaction for long runs |
| C2 | Self-correct on challenges/mistakes; hand control back when stuck | Replan on verify failure, stuck detection, NeedsHuman status | better | Keep; add stuck-reason taxonomy in report |
| C3 | Takeover mode: user enters login/payment/CAPTCHA; not collected/screenshot during takeover | Human-only refusals hand same tab/desktop to Ali | manual | P0: formal takeover state: perception paused/redacted during takeover, resume re-perceives |
| C4 | User confirmations before significant actions (submit order, send email) | Approval gates incl. payment/send/submit/destructive | better | Keep |
| C5 | Task limitations: decline banking/high-stakes decision tasks | Refused external/destructive paths; no explicit decline taxonomy | partial | P1: explicit decline list with reason + safe alternative offered |
| C6 | Watch mode: close supervision required on sensitive sites (email, finance) | ConfirmAll/ApproveEach modes; no site-class watch mode | partial | P0: Watch mode auto-required on sensitive app/site classes; user presence heartbeat |
| C7 | Prompt-injection defenses: cautious navigation, monitor model pauses task, detection pipeline | Untrusted-content marking, screen text can only raise risk, gateway heuristics (log-only default) | partial | P0: injection monitor stage in live loop: suspicious instruction in content pauses + asks; never obey page/screen orders |
| C8 | Parallel tasks in separate conversations/tabs with notifications | DAG parallel subagents; desktop pointer is single | partial | P1: parallel research/code/browser-tab tasks; serialize single-pointer desktop actions with queue + status |
| C9 | Custom instructions per site / saved prompts for repeated tasks | Templates + memory; no per-site instructions | partial | P1: per-app/site instruction profiles (see A16) |
| C10 | ChatGPT agent tool suite: visual browser, text browser, terminal, direct API, connectors; virtual computer preserves context across tools; download → terminal → view output | Files/code/model connectors real; browser/computer fail closed in agent core; no unified virtual workspace | partial | P1: one workspace context across browser/desktop/files/code; download→process→verify chain (B7) |
| C11 | Interrupt/steer/stop at any point; agent proactively asks for details | HITL input interrupts; steering missing (A5) | partial | P0 with A5/A8 |
| C12 | Computer-use driver contract: fixed actions click/double-click/drag/keypress/move/scroll/type/wait/screenshot, batched actions, final screenshot, no driver retries | Fixed vocabularies in both loops; model-JSON shape mirrored; exactly-once rules | better | Keep; add double-click/move parity check + batched-action atomicity rules |
| C13 | `pending_safety_checks` must be acknowledged exactly before any action; before-action callback can refuse each action; model cannot grant approval | Safety checks analogue + HumanApprover; denial = zero dispatch | exact | Keep; bind approval to exact target (re-ground after approval delay) |
| C14 | Browser driver: read_page/find/get_page_text structured reads, select_option, hover, zoom, tab management, URL policy + confirm | DOM+AX perception, indexed elements; no hover/select/zoom/tab actions; one-tab rule | partial | P1: hover/select/zoom/read actions; tab actions only inside the one browser with approval |
| C15 | Bounded runs (max steps), usage diagnostics per request, cancellation signal, session ownership/close semantics | Step caps, shared budget, cancellation token, checkpoint/resume | partial | P1: per-run usage/latency diagnostics in report; close/drain semantics for live sessions |
| C16 | Privacy controls: delete browsing data/log out everywhere, training opt-out | No stored browsing data by design; memory is local + inspectable | better | P2: one-action purge of run artifacts/memory with proof |

## D. All-doing standard (Ali: like Muse, stronger) — cross-cutting rows

These rows are the composition standard from wave 18
(`docs/agent-core-wave18.md`) applied to A+B+C. They are where
"stronger" is defined; a source behavior never lowers them.

| # | Capability | Current state | Status | Wave 19 target |
| --- | --- | --- | --- | --- |
| D1 | Decomposition: unstructured goal → plan DAG with acceptance criteria | Rule planner for structured text; canonical research→implement→verify→report; model decomposition not wired end-to-end | partial | P0: model decomposition into typed DAG, validated (deps, bounds, side effects) before any action; plan shown in overlay/report |
| D2 | Planner judgment: route to files/code/browser/desktop/connectors, state whether a model was used | Deterministic router + connector catalog, honest availability | partial | P1: routing covers live browser/desktop once proven; never silently substitute |
| D3 | Perception fusion: video + screenshot + DOM + AX, redacted, bounded | Browser fusion fixture-proven; desktop screenshot-meta + AX types, no live collector | partial | P0: fused live perception on desktop (video frames + UIA/AT-SPI) and browser (real tab) |
| D4 | Grounding: ref/role+name/point → coordinates; ambiguity/off-screen refuse, never guess | Implemented both loops with recoverable codes | exact | Keep; add visual grounding fallback only with ambiguity refusal |
| D5 | Action space: one fixed vocabulary across desktop/browser/files/code, validated + bounded | Separate vocabularies per loop; agent-core actions limited | partial | P1: unified action registry with side-effect class per action |
| D6 | State/memory: checkpoint every level, resume skips done, provenance/episodic/vector recall | Implemented; resume proven in wave 18 scenario | better | Keep; checkpoint live desktop/browser runs too |
| D7 | Retries/recovery: exactly-once, retry only provably-not-dispatched, unknown outcome never resent, repair retry, blocked dependents | Implemented across loops/DAG | better | Keep as non-negotiable; prove in live runs |
| D8 | Verification: acceptance criteria over real outputs; unverified Done replans; claim-evidence binding | Implemented (assurance + Expectation) | better | Keep; every Skydive-style task ends verified or honestly failed |
| D9 | Human handoff: takeover/watch/confirm/ask, denial = zero dispatch | Gates + refusals; takeover/watch formalization missing (C3/C6) | partial | P0: one handoff state machine: Confirm / Watch / Takeover / Ask / Stop |
| D10 | Parallel subagents with bounded pool, joins, shared budget | Implemented in DAG/agent core | exact | Keep; desktop pointer serialization (C8) |
| D11 | Tools: files/code real; browser/computer/connectors honest | Files/code proven; browser/computer fixture/stub; GitHub/external fail closed | partial | P0/P1: live browser + desktop proof; connectors only with Ali's connected accounts + approval |
| D12 | Workflow blocks + extraction/schema + downloads/uploads | B3–B10 gaps | missing/partial | P1 per B rows |
| D13 | Scheduling + artifacts/reporting: proven/unproven always | Schedule store + AgentReport; no artifacts bundle/host runner | partial | P1 per B11/B15 |
| D14 | Safety/prompt-injection: untrusted content is data, screen text only raises risk, secrets never typed/logged | Implemented in loops; gateway injection log-only; live monitor missing | partial | P0 per C7; injection default action reviewed for live loop |
| D15 | Monitor: one timeline, counts/codes only, no goal/page/typed text | Implemented; timeline audit exists | better | Keep; add latency/action-speed/safeguard events |
| D16 | Live proof standard: install in real host, click through live, then Ali tests; never complete on tests alone | Fixture/scripted proof only for browser/desktop/model planner | manual | P0: live proof sequence on Ali's Windows + open browser before any "exact copy" claim |

## Wave 19 build order implied by this inventory

1. **P0 live desktop core (Skydive-defining):** Windows backend +
   live video perception + voice/text session + overlay/guide +
   stop/takeover/watch/confirm state machine + action speed +
   synchronous safeguards + injection monitor + latency measure.
2. **P0 live browser proof:** real tab in the one already-open
   browser, model planner, verified Done, timeline vs reality.
3. **P1 all-doing completion:** unified action registry, workflow
   blocks, extraction schema, gated download/upload, scheduling
   host runner, artifacts bundle, MCP/API run surface.
4. **P2 hardening:** studio surface, webhooks, per-node engines,
   purge controls, eval corpus for desktop/browser tasks.

## Honest summary

- Already exact/better: approval/sensitive gates, exactly-once
  recovery, verified Done, memory/checkpoint/resume, parallel
  DAG subagents, redacted monitor, one-browser rule, human-only
  sign-in/CAPTCHA/secret handling.
- Partial (built, not live-proven): browser loop, computer loop,
  planner, HITL, scheduling store, budget, guardrails.
- Missing (Skydive-defining): live desktop control on Windows,
  live video perception, voice session, overlay annotations,
  guide mode, Esc-twice stop, pointer arbitration, cursor/action
  speed, steering mid-task.
- Manual by design: sign-in, CAPTCHA/human verification, payment
  entry, secret typing, and final live proof on Ali's machine.

No row above claims Skydive parity today. Parity is claimable only
after the P0 live proof in D16, row by row, with evidence.
