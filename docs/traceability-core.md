# Traceability — core / brain / skills / frontend (wave 17)

Local only, v0.1, no GitHub, no dist. Scope read: `crates/core`,
`crates/agent-brain`, `crates/skills`, `crates/unified`, `webchat`.
Edits in this lane: `crates/skills` only (plus this document).
Counts below were re-derived from source on 2026-12-23, not copied
from earlier wave documents; where a number is a claim, the
counting method is named.

Completion rule (owner clarification, wave 17): a capability is
complete when it exists exactly **or** as a summarized
better/stronger compatible equivalent with test/live proof,
documented in this matrix. Equivalents never claim the engine
step happened (no fake rendering, launching, recognition or
network work).

## Headline counts

| Surface | Count | How counted | Exact / equivalent / gap |
|---|---:|---|---|
| CLI top-level commands | 34 registered (32 dispatch + help + version), 53 subcommands | `wave10::CLI_COMMANDS`; dispatch match in `main.rs` | Dispatch 34/34. Help text lists 28 by name, 2 more in a combined line (`studio\|news\|scanner`), and omits `embed`, `memory`, `verify`, `templates` — gap, in `crates/unified` (outside this lane's edit scope) |
| MCP tools listed (profile `all`) | 33 = 18 core + 3 meta + 1 `website_snapshot` + 11 telegram | `CORE_TOOL_NAMES`, `META_TOOL_NAMES`, `TELEGRAM_TOOL_NAMES`, snapshot insertion in `mcp_tools_list` | All 33 dispatch. Profiles: core 25, website 28, media 30, all 33 |
| MCP deferred catalogue | 179 `ali-studio/*` media tools | `ali_studio::mcp::TOOL_NAMES`, reached via `unified_tool_search/describe/call` | Not listed by design; dispatchable count asserted 179 in `crates/media` tests |
| MCP resources / templates / prompts | 5 / 2 / 3 | `resources_list`, `resource_templates_list`, `prompts_list` in `mcp_hygiene.rs` | Exact |
| Admin routes (registry) | 38 (28 GET, 10 POST) | `ADMIN_ROUTES` in `main.rs`; every path also present in dispatch | 38/38 dispatched. Plus non-registry surfaces: gateway `/health`, `/status`, `/v1/*`, `/admin/virtual-keys*`, `/chat/*` assets |
| Screen APIs | 18 GET `/api/v1/*` | `ROUTES` in `wave11_api.rs` (test asserts 18) | 18/18 dispatched |
| Web pages/sections | 8 sections (chat, console, studio, telegram, news, scanner, pipeline, skills) + settings/shortcuts dialogs | `SECTIONS` in `webchat/logic.js`; 8 `panel-*` in `index.html` | Exact; assets 245,573 raw / 63,294 gzip-9 bytes (4 files) |
| Web endpoints called | 39, 0 assumed | `ENDPOINTS` in `logic.js`, diffed against admin registry + `/api/v1` + gateway | 39/39 exist in backend. Backend routes deliberately not surfaced: token rotation, companion open/list, `/metrics`, virtual keys, plus `/admin/monitor`, `/admin/media/jobs`, `/admin/news`, `/admin/scan/history` and 8 `/api/v1/*` reads the UI covers via admin routes |
| Monitor capabilities | 65 | `monitor_faults::MONITOR_CAPABILITIES` (28 pre-wave-11 + 22 + 1 + 5 + 3 + 1 + 5); uniqueness + count test-enforced | Exact. 9 adversarial suites wired into `run_monitor_cycle` (fault injection, missing-event, classification, leak, grouping, wave13–16) |
| Core crate | 8 modules, 251 public functions, 114 unit tests | `crates/core/src/*.rs` (alerts, bug_monitor, encoded_text, monitor_faults, monitor_issues, prompt_versions, trace, validate + lib) | Exact; no hardcoded 65/skill counts in core |
| Brain parameters | 137,279 | 4096×32 embedding + 32×64 hidden + heads 10/26/27, from constants in `agent-brain/src/lib.rs` | Own native parametric router/planner; no external model embedded. Not a language model |
| Brain data | train 17,100 (English-only shipped 16,140); held-out v6 600 (560 English) | `data::train_set`, wave-16 protocol doc; leakage test-enforced | Synthetic templates — measures generalisation to unseen phrasing/topics of known sub-intents, not real user language |
| Brain accuracy | held-out v6 section accuracy 0.9767, tool F1 0.8185, skill F1 0.8156 | `agent-brain compare16 14`, seed 42, re-run live wave 17 | Frozen held-out v6 (n=600), disjoint from training; shipped-sim English-only 0.9696 (n=560) |
| Skills total | 12,227 | `Registry::count_report()` over `seed::default_registry()`, `skills-count --json` | See split below |

## Skills: honest split (after wave 17)

| Measure | Wave 16 | Wave 17 | Note |
|---|---:|---:|---|
| Total | 12,227 | 12,227 | No skill added/removed |
| Native (runs standalone) | 12,194 | **12,209** | +15 conversions |
| Engine-driven | 33 | **18** | |
| Descriptor-only, no adapters | 33 | **18** | Now named in `count_report().descriptor_only_ids` |
| Descriptor-only in shipped binary | 10 | 10 | Binary binds only the media adapter (`wave11_cli::bound_registry`); the 8 remaining media seeds become executable through it, the 10 non-media stay descriptor-only |
| Executable in shipped binary | 12,217 | 12,217 | 99.92% of registry |
| Tested by skills suite | 12,194 | 12,209 | Every native skill executed on its `example_input` |
| Hand-written native | 423 | **438** | 254 originally native + 184 converted |
| Converted-native (subset) | 169 | **184** | Now counted explicitly (`converted_native`): 29+24+31+45+40+15 |
| Templated variants | 11,771 | 11,771 | 40 variant families; 96.3% of the registry is templated, 3.6% hand-written — the headline 12,227 must never be quoted without this split |

Wave-17 conversions (15, `crates/skills/src/depth17.rs`) are
summarized compatible equivalents, each `rendered: false` /
`launched: false` with the remaining engine step stated:
editor-interop authoring (`media.davinci-resolve` conform package
FCPXML+EDL+OTIO, `media.avid` bin/sequence+EDL, `media.vsdc`
project), editing planning (`media.oxframe` frame-accurate cut
list, `media.picasso-suite` selects assembly), animation
authoring (`media.lottie-render` Lottie document, `media.rive`
state-machine plan with validation, `media.tupitube`,
`media.tahoma2d` exposure sheets, `media.wick` frame timeline,
`media.enve` property-track sampling, `media.libresprite`
sprite-sheet + tags, `media.anim-studio` storyboard timing),
`media.eyes-index` over supplied detections (`detected: false`),
`media.vawe-render` render queue plan (heuristic labelled).

Still descriptor-only without an adapter (18): speech
recognition/TTS (`media.transcribe-cpp`, `media.transcribe-fast`,
`media.whisperx`, `media.musetalk`, `media.kokoro-tts`), generic
renderer (`media.render`), licence-gated `media.remotion-render`,
network `media.ingest`, and the 10 non-media seeds
(`gateway.chat`, `gateway.models`, `website.chat`,
`website.sites`, `website.snapshot`, `news.fetch`,
`scanner.scan`, `telegram.status`, `telegram.chats`,
`core.status`). These need a model, pixels, a licence, network,
an account/browser or stored state; a planning equivalent would
be a fake, so they stay labelled and refuse clearly. In the
shipped binary the 8 media ones route through the bound media
adapter; whether each succeeds depends on the media section and
installed engines, which this lane did not re-prove.

Registration honesty guards added (wave 17): `Registry::register`
now refuses a skill claiming `tested` without an `example_input`,
an engine-driven skill claiming `tested` in this crate, and an
engine-driven skill claiming a variant family — the three ways
the counts above could silently lie.

## Cross-surface drift found (not fixed here: outside edit scope)

1. **CLI help omits 4 commands** (`embed`, `memory`, `verify`,
   `templates`) and only combined-lines `news`/`scanner`, despite
   the registry comment claiming help/completion/docs cannot
   drift. Completions and `about` use the registry and are exact.
   Fix belongs in `crates/unified/src/main.rs` `print_help`.
2. **Brain tool names drift from MCP**: 7 of the brain's 26
   `TOOLS` are not MCP tools (`unified_models`, `unified_sites`,
   `unified_monitor_issues`, `news_classify`, `news_feeds`,
   `scanner_catalog`, `ask_human`), and 14 listed MCP tools are
   absent from the brain's list. The brain is a router over its
   own label set, so this does not break dispatch, but a plan
   naming `unified_models` cannot be executed verbatim via MCP.
3. **Brain skill labels are not registry ids**: its 27 `SKILLS`
   (e.g. `video.director`, `code.plan`) are routing labels; only
   a few coincide with registry ids (`news.fetch`,
   `website.chat`, `media.ingest`, `core.status`). Pipeline
   execution uses registry ids separately.
4. **README skill/monitor numbers are now stale by 15**:
   README says 12,194 native / 33 engine-driven; after wave 17
   it is 12,209 / 18 (descriptor-only in shipped binary stays
   10). Monitor 65 and brain 0.9767 claims still match source.
   README update belongs to the coordinator/release lane.
5. **Section vocabularies differ by surface** (by design, but
   worth naming): core monitor `Section` has 10 named sections
   + custom; brain routes over 10 sections (incl. `video`,
   `code`, excl. `installer`, `mcp`); web shows 8 sections.

## Brain training

A new training round (round 7) was **not** started: doing it
honestly needs a newly frozen held-out set written before any
training template, leakage tests and a format-version bump —
the wave-16 round was a full lane, and a quick version would
either leak or measure nothing. Instead the existing round-6
training was re-run live to verify reproducibility
(`cargo build --release -p agent-brain`, then
`./target/release/agent-brain compare16 14`, seed 42, 14
epochs). It reproduced the wave-16 numbers exactly: train
17,100 examples, loss 1.1101 -> 0.0996; held-out v6 section
accuracy 0.9767 (wave-15 recipe 0.8650), tool F1 0.8185,
skill F1 0.8156, mean CE 0.1562; refusal 80/80, false
refusals 0/520, clarify ask-first 40/40, natural-arg
extraction 172/172; shipped-sim (English-only, seed 11)
16,140 examples, held-out v6 English 0.9696. One doc
discrepancy: the wave-16 document's wave-15-recipe tool/skill
F1 (0.6659/0.6764) does not match the re-run (0.6705/0.6670);
section accuracy matches. Safety/clarify/argument gains are
deterministic rules, labelled as such, not learned.

## Tests and gates (this lane)

- `cargo test -p unified-skills --test wave17`
  (CARGO_BUILD_JOBS=2): **3/3 pass** — count report naming,
  converted equivalents native/honest with known-answer spot
  checks, registration guards.
- Full skills suite `cargo test -p unified-skills`:
  **pass** (registry + wave12–17, incl. every one of the
  12,209 native skills executed on its example input).
- Live count proof: `skills-count --json` prints total 12,227,
  native 12,209, engine-driven 18, descriptor-only 18 with the
  18 ids named, hand-written 438, converted 184, variants
  11,771.
- English-only gate: `python3 scripts/english-gate.py` —
  **PASS, 0 findings** (source surfaces). New skills code is
  ASCII-only (checked); descriptions assert `is_ascii` in tests.
- No GitHub, no `main`, no dist changes.

## Completion estimate for this lane

Counting exact-or-equivalent with proof, per surface:
CLI dispatch 100% / help 88%, MCP 100% listed + catalogue
deferred by design, admin+screen APIs 100% dispatched, web
100% of called endpoints real (deliberate unsurfaced routes
excluded), monitor 65/65 capabilities with suites, brain
router proven on synthetic held-out (real-language accuracy
unproven), skills 99.85% native standalone / 99.92% executable
shipped, 18 honestly descriptor-only.

**Lane completion: about 96%.** Remaining 4%: CLI help drift
(4 commands), brain↔MCP/registry label drift, 18 descriptor-only
skills needing models/pixels/licence/network/state, README
numbers stale by the wave-17 delta, and no real-user-language
or real-editor acceptance proof for the authored documents.

## Wave 18 addendum (brain + skills lane, 2026-12-23)

Supersedes the wave-17 skills/brain numbers above.

### Skills: last 18 descriptor-only converted

`crates/skills/src/depth18.rs` converts the final 18
descriptor-only seeds to native tested equivalents (owner rule:
summarized stronger compatible equivalent, never a fake live
step). Each computes a real native core over caller-supplied
data and carries explicit not-performed flags
(`network_performed: false`, `recognized: false`,
`rendered: false`, `sent: false`, `scanned: false`, ...) plus a
named remaining engine step:

- Speech/render: `media.transcribe-cpp` (confidence floor,
  merge, SRT/VTT), `media.transcribe-fast` (caption chunking,
  WPM), `media.whisperx` (speaker turns/share, overlaps),
  `media.musetalk` (viseme/mouth-openness frame timeline),
  `media.kokoro-tts` (chunking, SSML, duration estimate,
  `audio: null`), `media.remotion-render` (composition
  document, licence step named), `media.render` (ffmpeg filter
  graph + argv + estimate), `media.ingest` (URL validation,
  format selection, yt-dlp argv; credentials/private hosts
  refused).
- Sections: `gateway.chat` (routing over supplied models,
  request payload, budget, supplied-response validation),
  `gateway.models` (catalogue normalisation/dedupe),
  `website.sites` (8-site catalogue, fail-closed state),
  `website.chat` (dispatch plan, named refusal reasons),
  `website.snapshot` (accessibility-tree analysis, password
  redaction), `news.fetch` (fetch plan + supplied RSS/Atom
  parse/classify/dedupe), `scanner.scan` (probe plan + finding
  triage/remediation), `telegram.status` (health verdict, token
  values refused), `telegram.chats` (registry filter/page),
  `core.status` (section-health aggregation).

Counts (`skills-count --json`, no adapters): total 12,227,
**native 12,227, engine-driven 0, descriptor-only 0, tested
12,227**, hand-written 456 (254 originally native + 202
converted: 29+24+31+45+40+15+18), variants 11,771. The
templated-variant share warning above still applies. Live
engine steps (network fetch/download, recognition/TTS models,
pixel rendering, browser sending, port probing, Bot API) remain
owning-section work and are not claimed by these skills.

### Brain<->MCP drift closed + training round 7

Drift item 2 above is fixed in `crates/agent-brain`: the tool
head is now exactly the 36 shipped MCP tools (18 core + 3 meta
+ `website_snapshot` + 11 telegram + 3 probes) plus internal
`ask_human` = **37 tools** (`data::MCP_TOOL_NAMES`,
`data::mcp_drift()` = `(["ask_human"], [])`, test-enforced).
Six stale names renamed to canonical MCP equivalents
(`unified_models`->`gateway_models`,
`unified_sites`->`website_sites`,
`unified_monitor_issues`->`unified_status`,
`news_classify`->`news_parse`, `news_feeds`->`news_fetch`,
`scanner_catalog`->`unified_tool_search`); old outcome records
resolve via `data::canonical_tool`. Weights format bumped to
AGB1 v5 (params 137,279 -> 137,994) so stale weights retrain.

Round 7 (no external model): 17 newly predictable MCP tools x
4 phrasings x 12 topics x 3 oversampled = 2,448
`mcp_tool_route` rows; train 17,100 -> **19,548**
(English-only shipped 16,140 -> 18,588). Held-out v7 frozen as
one unseen phrasing per new tool over 4 unseen topics (68
rows), leakage test-enforced (exact/normalised/7-token
shingle vs training).

Measured `agent-brain compare18 14` (seed 42, 14 epochs):

| Metric | Wave-16 recipe | Wave-18 round 7 |
|---|---:|---:|
| Held-out v7 section accuracy (n=68) | 0.5147 | **0.9559** |
| Held-out v7 tool micro-F1 | 0.0000 | **0.3271** |
| Held-out v7 skill micro-F1 | 0.2747 | **0.6341** |
| Held-out v6 section accuracy (n=600) | 0.9683 | **0.9767** |
| Held-out v6 tool / skill F1 | 0.8107 / 0.8046 | 0.7918 / 0.8127 |
| Shipped-sim v7 (en-only, seed 11) | n/a | 0.9853 section, 0.3585 tool F1 |
| Shipped-sim v6 English (n=560) | n/a | 0.9554 section |

Honest limits: v7 tool F1 is still low in absolute terms
(single-tool gold, 0.5 threshold, old tools dominate); section
routing is the strong result. Data remains synthetic
templates; real-user-language accuracy is unproven. Brain
skill labels (drift item 3) remain routing labels, not
registry ids.

## Wave 19 addendum (brain / skills / training / monitor lane, 2026-12-23)

Supersedes the wave-17/18 skills and brain numbers above. Scope
edited in this lane only: `crates/agent-brain/**`,
`crates/agent-training/**`, `crates/skills/**`, core monitor files
(`monitor_issues.rs`, `monitor_faults.rs`; not `computer_use.rs`),
and this document. A prior wave-19 attempt had landed most of the
code and then errored; this lane inspected that partial work, kept
what was sound, and fixed the gaps below. No push, no dist.

### Behavior routing labels are real registry ids

One behavior spine, three guarded copies (the crates do not depend
on each other; cross-crate equality was verified by script this
lane and remains coordinator wiring to assert in the unified
binary):

| Role | Registry skill | Monitor kinds | Primary tools |
|---|---|---|---|
| planner | `agent.behavior.planner` | goal, plan | 5 |
| actor | `agent.behavior.actor` | act, retry | 10 |
| validator | `agent.behavior.validator` | validate, artifact | 7 |
| browser | `agent.behavior.browser` | observe | 3 |
| computer | `agent.behavior.computer` | observe | 1 |
| tool | `agent.behavior.tool-router` | observe, handoff | 11 |

- The 37 tool ids (36 shipped MCP tools + internal `ask_human`)
  partition exactly across roles in both
  `agent_brain::behavior::BEHAVIOR_BLOCKS` and
  `unified_skills::behavior::BEHAVIOR_BLOCKS`
  (`validate_behavior_registry` / `validate_behavior_blocks` = no
  drift, test-enforced). Brain skill-head labels (27) also
  partition exactly across roles; a duplicated `core.doctor`
  label found in the partial work was removed from validator.
- `Prediction.behavior` is the deterministic (not learned) route
  planner -> [browser/computer/tool observe] -> [handoff] -> actor
  -> validator. Refused requests get planner -> handoff ->
  validator with no actor step; ask-first requests hand off before
  acting. Handoff steps carry bounded `cause_code` /
  `next_step_code` (`SAFETY_REFUSAL`/`OFFER_LAWFUL_ALTERNATIVE`,
  `APPROVAL_REQUIRED`/`ASK_HUMAN_BEFORE_ACTING`).
- The six behavior skills are native tested registry skills
  (plan shaping with bound + appended validator that depends on
  the last step, exactly-once intent minting with validated call
  ids, evidence accounting, one-browser gate, computer-use gate,
  tool-router validation), each with explicit not-performed flags
  (`dispatched/launched/tab_created/page_text_stored/
  screenshot_captured/live_input_performed/called/verified_live`
  all false). Skills total is now **12,233** (native/tested/
  executable 12,233, descriptor-only 0, hand-written 462,
  variants 11,771, converted 202; `skills-count --json` re-run).
  The templated-variant share warning above still applies.

### Training pack / eval honesty

- `agent-training` `KNOWN_TOOLS` is exactly the 37 real ids;
  historical routing rows naming the six dead tools are
  canonicalised on load, and validation refuses a stale name in
  any new example with the canonical replacement named.
- Gap fixed this lane: the instruction pack itself still taught
  four dead names (`news_feeds`, `news_classify`,
  `scanner_catalog`, `unified_models`) in playbooks. All replaced
  with canonical ids, a behavior-spine pack section was added
  naming the six `agent.behavior.*` skills and the monitor
  timeline contract, and a test asserts no stale alias appears
  anywhere in the rendered prompt.
- Eval reports now state their scope in-band: every `EvalReport`
  carries `scope` ("fixture planners ... not a live model") and
  `live_model_proven: false`; `pack_summary` repeats both plus
  `known_tools: 37`. Misses no longer copy request text.
  `tool_validity` no longer certifies dead names (a stale-tool
  plan scores 0.0, test-enforced). Live example run: eval v5
  route 0.9857 / tool validity 1.0, eval v3 0.9714, eval v1 1.0 —
  fixture-planner numbers only, never live-model proof.

### Brain round 8 (behavior routing) — measured, with limits

Weights format AGB1 v6 (params unchanged 137,994). Training set
20,124 (English-only shipped 19,164): +576 `behavior_route` rows
(6 roles x 8 phrasings x 12 topics, difficulty 2, weight 1.5).

Honest history: the partial work's first cut (4 phrasings/role)
measured v8 section accuracy **0.5833** at 14 epochs and failed
its own 0.70 test gate (0.5625 at 10 epochs) — generic behavior
verbs were under-taught. v8 aggregate confusions were used
diagnostically, held-out **v9 was frozen first** (48 rows, distant
vocabulary, unseen topics), then phrasings expanded to 8/role.
v8 is therefore a regression gate, not an untouched proof; v9 is
the untouched set. x2 oversampling measured worse (v6 0.9533,
v9 0.5000) and was rejected.

Measured `agent-brain compare19 14` (seed 42, 14 epochs):

| Metric | Wave-18 recipe | Wave-19 round 8 |
|---|---:|---:|
| Held-out v8 section acc (n=48, regression gate) | 0.6250 | **0.8542** |
| Held-out v8 tool / skill F1 | 0.1705 / 0.4219 | **0.4108 / 0.6780** |
| Held-out v9 section acc (n=48, untouched) | 0.4167 | **0.4583** |
| Held-out v7 section acc (n=68) | 0.9559 | 0.9265 |
| Held-out v6 section acc (n=600) | 0.9767 | 0.9667 |
| Shipped-sim v6 English (n=560) | 0.9554 | **0.9679** |
| Shipped-sim v8 / v9 | n/a | 0.8958 / 0.4583 |

Honest limit: on deliberately distant behavior phrasing (v9) the
learned section head generalises weakly (0.4583); it is a keyword
router, not a semantic planner. The reliable behavior layer is
the deterministic `behavior_route` spine plus the registry
behavior skills; live Planner-Actor-Validator execution remains
the orchestration section's proof, not claimed here. Leakage
(exact/normalised/7-token shingle, topic disjointness) is
test-enforced for v8 and v9.

### Monitor agent timeline schema v1

`monitor_issues` agent timeline (capability registry 65 -> **66**):
one bounded record per agent step
(goal/plan/observe/act/validate/retry/handoff/artifact x
planner/actor/validator/browser/computer/tool/human x
observed/ok/failed/refused/ask_first/skipped), integer `ts_ms` /
`duration_ms`, `cause_code` / `next_step_code` restricted to
bounded UPPER_SNAKE codes, identifiers restricted to bounded
lowercase ids (path-shaped values refused), state carried only as
a hex fingerprint. The JSONL parser rejects unknown/forbidden
keys (`prompt`, `page_text`, `token`, `cookie`, `url`,
`screenshot`, ...), missing/wrong `schema_version`, and missing or
mismatched `fingerprint` — rejected lines are counted, never
copied. Analysis alerts: empty/mixed runs, duplicate/gap seq,
clock skew, long step (>=120,000 ms), missing goal/plan,
act-before-plan, missing validate, unhandled failure (including
failed validation), handoff missing cause or next code, artifact
without validate, no-progress (3+ unchanged fingerprints),
retry loop. `agent_timeline_schema_json()` exposes the schema
for frontend/coordinator wiring. No prompt, page text, URL,
screenshot or secret can be represented in the schema.

### Tests and gates (this lane, all `-j2`)

- `cargo test --release -p agent-brain` (fa and
  `--no-default-features` English-only): **13/13 + 11/11 pass**,
  including the previously failing v8 gate. (The first debug run
  of the partial work failed `gradient_descent_actually_learns`
  at v8 0.5625; that failure drove the round-8 fix above.)
- `cargo test -p agent-training`: **16/16 pass** (incl. new
  wave-19 registry/eval-honesty test). Eval example re-run live.
- `cargo test -p unified-skills`: **35/35 pass** (registry +
  wave12-19; wave15/wave16 handwritten counts corrected +6).
- `cargo test -p unified-core --lib monitor_issues`: **17/17
  pass** (incl. new schema-strictness test);
  `capability_registry_counts` pass at 66. One pre-existing
  warning in `computer_use.rs` (unused mut) is outside this lane.
- English-only gate: **PASS, 0 findings**. New/edited product
  strings are ASCII English.
- Not proven by this lane: live desktop/browser execution of the
  behavior spine, live-model eval improvement, real-user-language
  brain accuracy, and coordinator wiring of the timeline schema
  into the unified binary/frontend.

### Wave-19 integration count corrections (supersede headline table)

The headline table above is the wave-17 snapshot and is kept as
history. Current measured counts after wave-19 integration:

| Surface | Wave-19 count | Note |
|---|---:|---|
| CLI top-level commands | **40** | `behavior` registered natively in `wave10::CLI_COMMANDS` (was augmented from `wave11_cli`); goal/browser-use/computer-use/scanner subcommands expanded to match dispatch, incl. scanner `suite`/`registry`/`options` |
| Monitor capabilities | **66** | Wave-19 agent-step timeline schema v1 (65 -> 66), test-enforced |
| Skills | **12,233 total, 12,233 native, 0 descriptor-only** | 462 hand-written (incl. 202 converted) + 11,771 templated variants; never quote without the split |
| Brain parameters | **405,098** | Wide architecture (8192x48 embeddings, 96 hidden). The round-8 section above measured the earlier 137,994-param architecture; the shipped format is AGB1 v7 at 405,098 params / 1,620,448 weights bytes, reported dynamically by `summary_json` |
| Brain held-out (wide) | v10 section acc **0.9766** (n=640, wide trainer) / shipped-sim **0.9875** | Frozen synthetic sets; v9 distant-vocabulary routing stays weak (0.5833 wide); not real-user or live-model proof. Detail: `docs/brain-training-wave19.md` |
| Section options registries | core 144, media 144, website 75 (54 implemented / 21 registry-only), news 84 (65/19), telegram 83 (72/11), gateway inventory 157, scanner suite 22 | Registry counts are test-pinned; registry-only options are validated/stored but have no runtime consumer yet and are never claimed as working switches |

Training merge decision (integration): weight averaging
leave-one-fold-out shard candidates measurably hurt (v10 0.9438
averaged vs 0.9766 full-data; v7 0.7941 below the 0.80 floor), so
the training workflow merge ships a **full retrain** and reports
the average as a diagnostic only. Gate floors (v8 >= 0.85,
v7 >= 0.80, v6 >= 0.80) are unchanged; the merged-vs-best-shard
check is replaced by merged-vs-mean-shard pooled v8+v10 with the
same 0.03 max drop. See `docs/training-workflow-wave19.md`.
