# Native skill registry (wave 11, lane 15)

Ali's direction (2026-12-22): the agent must have very many skills
coded natively inside, and when told "go make a video" it plans
and does it. This lane implements that honestly: skills are
composable native Rust capabilities with metadata, search, and
typed pipeline composition. Counts are measurable and split so a
big number can never hide what is real.

Crate: `crates/skills` (`unified-skills`, user-visible version
**0.1**). Standalone for now: it carries its own empty
`[workspace]` and is **not** yet a member of the root workspace —
the coordinator integrates it. English-only shipped strings.

## Honest counts (measured 2026-12-22, `skills-count` binary)

| measure | count |
|---|---|
| total skills | 7,283 |
| native (coded in this crate, runs standalone, no external engine) | 7,081 |
| engine-driven (routed to another section through an adapter) | 202 |
| executable right now (no adapters bound) | 7,081 |
| descriptor-only (adapter not bound, refuses clearly) | 202 |
| tested by this crate's suite | 7,081 |
| not tested here | 202 |

Native split: **48 hand-written skills** + **7,033 templated
variants**. Every native skill is executed by the test suite with
its canonical `example_input`; every variant family is additionally
proven to produce all-distinct outputs. Engine-driven seeds are
never counted as tested here — the adapter mechanism is tested,
the far side is the owning section's proof.

Variant families (each cell is a real executable preset whose
artifact encodes every grid axis):

| family | grid | count |
|---|---|---|
| caption-style | 6 fonts x 9 ASS positions x 5 sizes x 8 palettes | 2,160 |
| video-preset | 8 resolutions x 5 fps x 4 pixel formats x 6 colour tweaks | 960 |
| subtitle-timing | 8 CPS x 5 min-dur x 5 max-dur x 4 gaps (real cue reflow) | 800 |
| title-card | 6 layouts x 8 palettes x 5 sizes x 3 alignments (SVG) | 720 |
| audio-eq | 12 frequencies x 13 gains x 4 bandwidths | 624 |
| frame-fit-pad | 8 aspects x 9 anchors x 6 pad colours | 432 |
| color-grade | 5 brightness x 5 contrast x 5 saturation x 3 gamma | 375 |
| drawtext-overlay | 9 positions x 6 sizes x 5 box opacities | 270 |
| loudnorm-target | 9 LUFS x 5 true-peak x 5 LRA | 225 |
| watermark-overlay | 9 positions x 5 opacities x 5 scales | 225 |
| xfade-transition | 20 transition types x 6 durations | 120 |
| frame-fit-crop | 8 aspects x 9 anchors | 72 |
| speed-change | 25 factors x 2 pitch modes | 50 |

Engine-driven seeds (202): the real 179 Ali Studio media tools
(names/families mirror `ali_studio::mcp::TOOL_NAMES` categorized
by `crates/media/src/catalog.rs`) plus `ingest` and
`subtitle-pipeline` from unified-media (181 media total; 175
labelled engine `ali-studio`, 6 labelled `unified-media`), gateway
chat/models (2), website chat/sites/snapshot (3), news
parse/fetch (2), scanner scan (1), Telegram (9, the wave-10 tool
names), orchestration verify/memory (3), core status (1).

## Architecture

- `SkillDescriptor`: id, name, category (slash path), description,
  typed input/output `Port`s, tags, two-number version,
  `ExecutionKind::Native | EngineDriven { engine }`, `tested`
  flag, variant family, canonical `example_input`. Exports the
  MCP shape (`name`/`description`/`inputSchema`/`outputSchema`)
  plus `x-skill` metadata, matching the unified MCP registry and
  media catalogue conventions.
- `Skill` trait + `ClosureSkill` (native hand-written and variant
  skills) + `EngineSkill` (descriptor + optional `EngineAdapter`).
  Unbound engine skills return `descriptor_only` errors; bound
  ones route `args` to the section dispatch and surface section
  refusals as `engine_refused`, never as success.
- `Registry`: validated registration (unique well-formed ids,
  unique ports), ranked keyword search with the media catalogue's
  ranking discipline (exact, prefix, substring, rest; AND tokens),
  filters (category prefix, tag, native/engine, tested,
  executable), and `count_report()` (total / native /
  engine-driven / executable / descriptor-only / tested, by
  category, variant family, and engine).
- Pipelines: `Pipeline` of nodes + edges between typed ports.
  `validate_pipeline` collects *all* problems (duplicate nodes,
  unknown skills/ports, type mismatches, double-fed inputs,
  cycles, unfed required inputs) and returns a dry-run `Plan`
  (topological order, per-step native/engine/tested labels)
  without executing anything. `run_pipeline` dispatches each node
  exactly once (diamonds share the single upstream output), stops
  at the first failure without dispatching downstream, checks
  declared outputs, and emits monitor events in bug-monitor
  vocabulary (`section: "skills"`, kind `tool`/`orchestration`,
  outcome, cause category) carrying operation codes only — never
  input values.
- Port types: text, number, bool, json, cues, scenes, script,
  asset_manifest, caption_track, filter_graph, render_plan, svg,
  media_path, any. Anything may feed `json`; plain `json` never
  silently feeds a specific typed port.

## Hand-written native skills (48)

Text (slugify, word stats, wrap, title case, sentence split,
hashtags), subtitles (SRT/VTT parse+format, ASS build, cue
shift/scale, CPS stats, word-timings to cues), timing (scene
allocation, silence segments from levels, scene cuts from scores,
chapters + ffmetadata, keyframes), video/audio planning (aspect
ratio, bitrate/file-size estimates, filter-chain join, ffmpeg
render plan argv, concat list, xfade plan, atempo chain, fade
plan, thumbnail SVG), data (JSON format/minify, CSV to JSON,
Markdown table, base64, URL encode, FNV hash, filename sanitize,
verify criteria), and the OpenMontage-style pipeline stages:
`pipeline.script-outline` -> `pipeline.scene-breakdown` ->
`pipeline.asset-plan` / `pipeline.voice-plan` /
`pipeline.caption-track` / `pipeline.storyboard-svg` ->
`pipeline.render-manifest` -> `pipeline.qc-checklist` /
`pipeline.publish-metadata`.

`seed::make_video_pipeline()` composes those stages into the
"go make a video" pipeline (9 native steps). It produces a timed
scene list, asset manifest, voice segments, caption track with
ASS document, storyboard SVG, render manifest with an ffmpeg
plan, QC verdict, and publish metadata. It does **not** render
pixels: the manifest says `rendered: false` and hands off to the
media engine. That boundary is deliberate and labelled everywhere.

## Proof

- `CARGO_BUILD_JOBS=2 cargo test` inside `crates/skills`: 11
  integration tests, all passing. They execute all 7,081 tested
  skills, prove per-family output distinctness for all 7,033
  variants, verify the count arithmetic and native/engine split,
  run the make-video pipeline end to end, prove exactly-once
  dispatch in a diamond, fail-fast behaviour, typed validation
  errors, and adapter routing/refusal.
- `tests-live/wave11-skills/run.sh`: the same tests, count
  assertions from the `skills-count --json` report, and one
  representative filter graph from each of the 10 filter-graph
  variant families run through the real ffmpeg binary
  (testsrc/sine lavfi sources) — all 10 ran clean on 2026-12-22.
  If ffmpeg is absent the script says SKIPPED, never passed.
- `cargo run --bin skills-count` prints the count report, a search
  demo, and the make-video dry-run + run summary (16 scenes, 16
  caption cues, QC 5/5, 20 monitor events for the sample topic).

## Coordinator integration points

1. Workspace: add `crates/skills` to root `Cargo.toml` members
   (and drop the crate's own empty `[workspace]`), add
   `unified-skills = { path = "../skills" }` to `crates/unified`.
   Dependencies are only `serde` + `serde_json`, already workspace
   dependencies. Package version stays `0.1.0` internally;
   user-visible version is `0.1`.
2. Adapters (`seed::Adapters`): bind closures to real dispatch —
   media: `unified_media::dispatch_media_tool(name, args)` (map
   its structured error JSON to the `Err(String)` refusal);
   gateway/website/news/scanner/telegram/orchestration/core: the
   existing MCP tool dispatch arms by tool name. Bound engine
   skills become executable; counts update automatically
   (descriptor-only drops, tested does not rise — that proof stays
   with the owning sections).
3. MCP: expose meta-tools in the existing style
   (`unified_tool_search` pattern): `skills_search`,
   `skills_describe` (returns `descriptor.to_mcp_tool()`),
   `skills_call`, `skills_pipeline_dry_run`, `skills_pipeline_run`,
   `skills_count`. Do not list 7,283 tools in `tools/list`.
4. CLI/agent: `unified skills count|search|call|plan|run`, and let
   the agent planner search skills by keyword, compose a pipeline,
   dry-run it for the user-visible plan, then run it. The
   make-video pipeline is the template for "go make a video";
   append a media-engine render step (bound `media.render` /
   `media.caption` burn) once adapters exist.
5. Monitor: forward `MonitorEvent`s into the bug monitor as
   `Section::Custom("skills")` with kind/outcome/cause mapped by
   name; events already carry operation codes only.
6. Media catalogue freshness: if Ali Studio's catalogue changes,
   regenerate the `MEDIA_TOOLS` table in `seed.rs` from
   `TOOL_NAMES` + `catalog.rs` families, and optionally enrich
   descriptions from `media_tools_catalogue()` at wiring time.

## Unproven / honest limits

- No engine-driven skill has run through a real section yet: the
  adapters are unbound in this lane, so all 202 are
  descriptor-only here by design. Their real proof is each
  section's existing tests plus the coordinator's wiring test.
- Variant filter graphs are proven distinct and one representative
  per family ran through real ffmpeg; the other ~7,000 graphs are
  parameter-valid by construction (ffmpeg/ASS ranges) but were
  not each fed to ffmpeg.
- Caption-style fonts are requested by name in the ASS style;
  libass falls back if a font is not installed on the render
  machine.
- The make-video pipeline plans and authors (script, scenes,
  captions, manifest); asset generation (b-roll, TTS voice, music)
  and pixel rendering remain engine steps that need the bound
  media/gateway adapters and, for voice/b-roll, real providers.
- Script/scene text is template-generated natively; with the
  gateway adapter bound, the agent should prefer model-written
  narration and use these stages for structure and timing.
