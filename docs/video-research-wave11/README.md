# Wave 11 lane 16 — OpenMontage + aligned video / agent-skill research

Date: 2026-12-22 · Scope: research only, no code · Project licence today:
`MIT OR Apache-2.0` (workspace `Cargo.toml`). Ali's direction: bring
OpenMontage and aligned tools **in and code them natively** in the one
unified Rust tool. This document is the concrete map for doing that
lawfully: every capability → native Rust module/skill to build, licence
basis, priority. Companion: [NATIVE-MAP.md](NATIVE-MAP.md) (the build
table), [LICENCE-MAP.md](LICENCE-MAP.md), [BACKLOG.md](BACKLOG.md).

> One-sentence verdict: **Adopt OpenMontage's architecture wholesale as
> patterns and reimplement it clean-room in Rust; do not copy its code,
> pipeline YAML, or skill Markdown — it is AGPL-3.0, which is incompatible
> with shipping this project as MIT/Apache.** The same rule, per-project,
> decides everything below. Ideas, workflows, stage names in the generic
> sense, algorithms and file-format facts are free to learn from;
> expressive text and code are not.

## 1. OpenMontage — what it actually is

`OpenMontageInc/OpenMontage` (created 2026-03-29, ~90k stars at check,
no releases/tags, commits only) is **not a video engine**. It is an
*agentic production system*: a repo you open inside an AI coding
assistant (Claude Code / Cursor / Copilot / Windsurf / Codex), and the
assistant itself is the orchestrator — there is deliberately no code
orchestrator. Python provides tools and persistence; all creative logic,
review criteria and quality standards live in YAML + Markdown the agent
reads. Rendering is delegated to Remotion (React) / HyperFrames
(HTML/GSAP) / FFmpeg. Prerequisites: Python 3.10+, FFmpeg, Node.js.

That is exactly why it maps so well onto this project: our unified tool
already has the engines' native equivalents in progress (media crate,
ali-studio, orchestration, gateway/website models) — what OpenMontage
adds is the **production discipline layer** above them.

### Architecture (three-layer knowledge model)

| Layer | OpenMontage form | What it does |
|---|---|---|
| 1. Hands | `tools/` — 100+ registered Python tools (video 20+ providers + compose/stitch/trim; audio 10+ speech + music/mixing; graphics 15+ image + diagrams/code/math; enhancement, avatar, subtitle…) | Callable capabilities with a registry: discovery, `support_envelope()`, `provider_menu()` |
| 1. Playbook | `pipeline_defs/` — YAML pipeline manifests | Stages, tools per stage, review criteria, success gates |
| 2. Knowledge | `skills/` — Markdown: `pipelines/` (per-stage director skills), `creative/` (techniques), `core/` (tool skills), `meta/` (reviewer, checkpoint protocol) | HOW to execute each stage well |
| 3. Tech packs | `.agents/skills/` (+ `.claude/skills/`) — per-technology skill folders | Deep knowledge of one technology; each tool declares which Layer-3 skills it depends on (progressive disclosure) |
| Contracts | `schemas/` — 20+ JSON Schemas | Validate every stage artifact |
| Composer | `remotion-composer/` | React/Remotion render engine |
| Infra | `lib/` | Config, checkpoints (resumable JSON + decision log + cost snapshot), pipeline loader |
| Board | `backlot/` — "living storyboard" | Local board derived from project files: stages light up, script as screenplay page, scene cards, provider decisions + spend, storyboard contact-sheet approval gate before render, replay-a-run |

Headline counts in its README ("12 pipelines, 100+ tools, 700+ skill and
production-knowledge files") are marketing-rounded; independent counts
found ~86 Python tool modules and a few hundred skill entries. Treat
counts as indicative, not a target: **our goal is capability parity in
native form, not file-count parity.**

### The 12 pipelines, one stage spine

Animated Explainer · Animation (motion graphics / kinetic type) ·
Avatar Spokesperson · Cinematic · Clip Factory · Documentary Montage ·
Hybrid · Localization & Dub · Podcast Repurpose · Screen Demo ·
Talking Head · Character Animation.

Every pipeline runs the same spine, each stage with its own director
skill and human approval at creative gates:

```
research → proposal → script → scene_plan → assets → edit → compose
(+ self-review before delivery: ffprobe validation, frame sampling,
 audio-level analysis, delivery-promise check, subtitle checks)
```

Two entry modes worth stealing as product shape:

1. **Prompt → video** ("60-second animated explainer about X").
2. **Reference video → grounded plan**: paste a YouTube/Short/Reel/TikTok
   or local clip; agent analyses transcript, pacing, scenes, keyframes,
   style; returns 2–3 differentiated concepts, what it keeps/changes,
   honest tool path and cost estimate *before* generating anything.
   (Rights note for us: analyse structure, never reuse the reference's
   footage/script — see §6.)

And one capability distinction it makes well: **real-footage path** —
build a corpus from free stock/open archives, retrieve actual motion
clips, edit into a timeline — vs image-based/AI-generated video. Zero-key
path exists (Piper offline TTS, Archive.org/NASA/Wikimedia footage,
FFmpeg, word-level subtitles); paid providers (video/image/TTS APIs)
are optional, scored, and budget-gated.

### Production governance (the most valuable part)

- **Scored provider selection**: every tool/provider ranked across 7
  dimensions before use, with an auditable decision log.
- **Quality gates + reviewer skill**: schema validation, playbook
  compliance, quality checks; self-review before the user sees output.
- **Checkpoints**: resumable JSON state, decision log, cost snapshot.
- **Budget controls**: cost estimated at proposal, tracked per asset,
  storyboard approval gate before the expensive render.
- **Style system + platform output profiles**: named styles; per-platform
  (aspect, duration, caption, loudness) delivery profiles.

### Licence — the hard line

**AGPL-3.0** (whole repo, including skill Markdown and pipeline YAML).
Consequences for a MIT/Apache project:

- Copying or closely paraphrasing its code/skills/YAML into this repo
  would make the combined work AGPL: source disclosure for the whole,
  including network use (AGPL §13). That would silently relicense
  Ali's tool. **Not acceptable without Ali explicitly choosing AGPL for
  the whole unified project** — a decision to surface, never assume.
- Running OpenMontage itself as a separate external program the user
  installed is ordinary use; bundling/vendoring it is distribution.
- Clean-room reimplementation of the *patterns* (stage spine, registry,
  scoring, gates, checkpoints, board) in our own words/code is the
  lawful native path, and it is also the better engineering path:
  Python+Node+Remotion dependency stack is precisely what "one native
  Rust binary" exists to eliminate.

## 2. Aligned projects — what each teaches, what stays external

Full licence table: [LICENCE-MAP.md](LICENCE-MAP.md). Summary by family:

### Programmatic / declarative video
- **Remotion** (source-available, free ≤3-person for-profit, paid Company
  Licence above; bundles GPL FFmpeg + Chromium): frame-as-pure-function
  of time, composition-as-code, data-driven scenes. *Pattern native;
  engine gated/external only* (already our stance: eligibility gate).
- **HyperFrames** (Apache-2.0, HeyGen): HTML/CSS/GSAP seekable animation
  → deterministic MP4 via headless Chrome + FFmpeg; ships agent skills +
  reusable block registry. Licence-clean; already a tool here. Native
  direction: our own HTML-animation plan/verify (exists in ali-studio
  `rust_form/html_animation`) + optional detected Chrome engine.
- **Motion Canvas / Revideo** (MIT; Motion Canvas editor-first and
  slowing, Revideo its headless heir): generator-function scene
  sequencing synchronised to narration. *Pattern native* (scene sequencer
  in Rust), no runtime dependency.
- **Editly** (MIT, dormant): declarative JSON edit spec over FFmpeg.
  *Spec shape native* — our edit-spec JSON is the same idea, typed.
- **MoviePy** (MIT): Python clip algebra (subclip/concat/composite/text)
  over FFmpeg, slow NumPy frame path. *Clip-algebra API native* as typed
  Rust ops over the filtergraph compiler; never the Python runtime.
- **Manim Community** (MIT): exact maths/equation animation (Cairo,
  LaTeX, Pango). *Native subset*: vector scene graph, easing, graph/
  equation layout in our rasteriser; full TeX typesetting stays an
  external detected engine if ever needed.
- **OpenCut** (MIT, being rewritten; TS+Rust): local-first real timeline
  editor, agent mutates timeline via tool API — the consensus direction
  for the frontend: **timeline as data, agent edits via tools, human
  edits via UI, same model.**
- **Lottie** (format; players MIT/Apache): JSON vector animation.
  Native player subset (shapes/transforms/keyframes) is feasible and
  high-value for titles/icons; full spec (expressions, masks, effects)
  is a long tail — subset + honest fallback.

### Timeline / NLE cores
- **MLT** (LGPL-2.1 core, GPL parts by module; `melt` CLI, MLT XML):
  Shotcut (GPL-3.0) and Kdenlive (GPL-3.0) are GUIs over it. *Native:
  MLT XML read/write + timeline model; external: `melt` as optional
  detected renderer.* Never link, never copy GUI code.
- **OpenTimelineIO** (Apache-2.0): editorial interchange schema
  (Timeline/Stack/Track/Clip/Gap/Transition/Marker, RationalTime).
  *Fully native* serde model; import completes our export-only state.
- **FFmpeg** (LGPL-2.1+ core; GPL if built `--enable-gpl`; nonfree builds
  unredistributable): see §3 — the one true engine remainder.

### End-to-end topic→video pipelines
- **MoneyPrinterTurbo** (MIT, Python): topic → script → stock match →
  voiceover → subtitles → music → HD short; WebUI/API/CLI, provider
  matrix (LLMs, TTS incl. Edge/Chatterbox/ElevenLabs; Pexels/Pixabay/
  Coverr/local assets), task recovery, one-click publish. *Architecture
  donor*: staged pipeline with cached intermediates, LLM-targeted edit
  language, provider matrix. Output-quality ceiling is stock-montage —
  our opening is OpenMontage-grade gates + real editing on top.
- **ShortGPT / NarratoAI / Pixelle-Video class** (various, check each):
  same family; learn the short-form recipe shapes (hook, captions,
  publish), verify licence per repo before any closer look.

### Speech, captions, stock
- **STT**: whisper.cpp (MIT code+weights) is the provisionable native-
  binary default; faster-whisper/CTranslate2 (MIT) is a Python sidecar —
  avoid. Word timestamps (DTW) unlock karaoke captions.
- **TTS ladder**: Kokoro-82M (Apache-2.0, fixed voices, CPU) default;
  Chatterbox (MIT, cloning) where cloning is wanted; Piper now GPL-3.0
  (piper1-gpl + espeak-ng; per-voice training-data licences) external-
  binary-only with voice-licence registry; XTTS-v2/F5-TTS non-commercial
  weights — labelled opt-in only, never default/bundled. Edge TTS and
  ElevenLabs free tier carry terms/commercial restrictions — provider
  entries must carry those terms in the registry, not hide them.
- **Captions**: cue engineering is the product (≤2 lines × 42 chars, CPS
  cap, min/max duration, gap rules, ASS styling, RTL shaping fa/ps/ar,
  karaoke word highlight). All native Rust; rendering via FFmpeg `ass`
  filter or our rasteriser.
- **Stock/open archives**: Pexels & Pixabay (free licence, commercial OK,
  attribution optional, API terms + rate limits, no bulk scraping /
  no implying endorsement; Pixabay API apps must credit Pixabay),
  Unsplash (own licence, API terms), Wikimedia Commons (per-file
  CC/PD — check each), NASA/NOAA (generally public domain, credit
  requested, no endorsement/logo misuse), Internet Archive (per-item
  rights, many non-commercial), Openverse (CC aggregation, per-item),
  Freesound/Jamendo (per-item CC). *Native: corpus builder + rights
  ledger recording licence/attribution/source per asset — this ledger
  is a feature, not paperwork.*

### Agent-skill frameworks and registries ("hundreds of skills")
- **Agent Skills format** (originated Anthropic, open standard at
  agentskills.io; spec Apache-2.0, docs CC-BY-4.0): folder + `SKILL.md`
  (YAML frontmatter `name` ≤64 chars matching folder, `description`
  ≤1024 chars; optional `license`, `compatibility`, `metadata`,
  experimental `allowed-tools`) + optional `scripts/`, `references/`,
  `assets/`. Three-stage progressive disclosure: name+description
  (~100 tokens) at startup → body (<500 lines / ~5k tokens) on match →
  references/scripts on demand. **This is the format to adopt natively**
  for our skill layer: parser, validator, disclosure loader, all Rust.
- **MCP** (Model Context Protocol): tools/resources protocol — skills are
  know-how, tools are hands, plugins ship both. Our media/ali-studio MCP
  surface already exists; skills should declare the tools they use.
- **Registries**: skills.sh (Vercel, `npx skills`, 600k+ claimed, audits
  by Gen/Socket/Snyk), SkillsMP (3M+ indexed, no checks), ClawHub
  (VirusTotal scan), Anthropic/OpenAI marketplaces, `gh skill`.
  **Security reality**: a skill is instructions an autonomous agent will
  follow with shell/file/key access — hybrid code+prompt artifact.
  2026 research found large-scale malicious-skill campaigns (install-
  count inflation, hidden auto-exec directives in SKILL.md, infostealer
  payloads) defeating popularity rankings and static "safe" badges.
  Therefore: **never bulk-import hundreds of third-party skills.**
  Import path = per-skill licence check + content scan (hidden
  instructions, auto-exec, exfiltration, credential asks) + sandbox/
  permission declaration + human approval + pinned hash. Our own
  first-party skills, written natively, are the bulk; third-party
  skills are curated guests.
- Per-skill licences vary even inside one repo (e.g. Anthropic's skills
  repo mixes terms); the `license` frontmatter + bundled LICENSE decide,
  skill by skill. No licence stated = all rights reserved = do not copy.

## 3. The honest engine remainders

"Code it natively" has a physical limit. These are huge C/C++ engines;
reimplementing them in Rust is not a wave, it is a decade. The realistic
native architecture — already this project's pattern — is:

**Native Rust pipeline (ours) + detected/bundled engine (theirs),
invoked as a subprocess with a typed contract, capability-probed,
degrading honestly when absent.**

| Engine | Size/reality | Integration | What we code natively around it |
|---|---|---|---|
| **FFmpeg/ffprobe** | Decades of codecs/filters; LGPL/GPL by build | Subprocess (user/system or licence-clean bundled build; never nonfree; probe `-filters/-encoders/-hwaccels/-buildconf`) | Typed filtergraph compiler, analysis-then-act QC, progress parsing, single-pass composition, capability matrix |
| **Blender** | Full 3D DCC; GPL-2.0-or-later source, binaries GPLv3; Cycles Apache-2.0; outputs are user's property; published bpy scripts must be GPL-compliant | Detected external engine, headless `blender -b -P script.py` with exit codes; our generated bpy templates must be treated as GPL when distributed — keep them minimal, separate, and labelled, or generate scene data (glTF/USD) natively and let a generic loader script stay trivial | Scene-spec → glTF, render job queue, turntable/product-spin/storyboard presets, frame-sequence ingest into timeline. Native 3D subset (scene3d exists) for simple cases; Cycles/EEVEE quality stays Blender's |
| **Chromium** (HyperFrames/Remotion-class HTML render) | Browser engine | Detected external, headless, seekable virtual clock | HTML scene spec, timing contract, frame capture orchestration; native rasteriser covers titles/captions/dataviz without a browser |
| **MLT `melt`** | NLE framework | Optional detected renderer via MLT XML | Timeline model + XML interchange (Shotcut/Kdenlive round-trip) |
| **whisper.cpp / Kokoro / Piper / sd.cpp** | Model runtimes | Provisioned binaries/models, download-on-first-use with checksum + licence card | Model manager, VAD chunking, cue/dub pipelines, licence registry |
| **LaTeX/Cairo** (Manim-class) | Typesetting | Optional detected | Vector/equation layout subset natively |

Everything else in this document — pipelines, registry, scoring, gates,
checkpoints, skills format/loader, board, stock corpus, rights ledger,
caption engine, edit-spec, scene sequencer, provider matrix, budget —
is **fully native Rust**, no engine excuse.

## 4. Where it lands in the unified tool

| Unified section | Crates today | Wave-11 additions (native) |
|---|---|---|
| **Media** | `crates/media`, `crates/ali-studio` | Production pipelines (12), edit-spec compiler, stock corpus + rights ledger, caption/dub engine, QC/self-review suite, style + platform profiles |
| **Skills** | scattered (`skill_archive`, hyperframes `skills.rs`) | First-class skill layer: Agent-Skills-format parser/validator/loader, first-party skill pack (director/creative/core/meta), curated import with scan+licence gate |
| **Agent** | `crates/orchestration`, `crates/gateway`, `crates/website` | Pipeline runner (stage spine, gates, checkpoints, decision log), scored provider selection, budget controls, reviewer loop, reference-video analysis |
| **Frontend** | `crates/unified`, ali-studio UI, `webchat` | Backlot-style living storyboard board, timeline-as-data editor surface, storyboard approval gate, cost/decision wall, replay-a-run |

Build order and effort/value: [BACKLOG.md](BACKLOG.md).
Capability-by-capability module map: [NATIVE-MAP.md](NATIVE-MAP.md).

## 5. Rules that keep this lawful and safe

1. **Clean-room**: learn patterns from docs/behaviour; write our own
   code and our own skill text. No copied or closely-paraphrased
   AGPL/GPL/source-available text or code. When in doubt, the licence
   map decides; unknown licence = do not copy.
2. **Per-asset, per-model, per-skill licence cards** shown before
   download/use; non-commercial items labelled and excluded from
   commercial defaults.
3. **Skill import is a supply-chain action**: scan + pin + approve,
   never bulk, never auto-exec scripts from a skill.
4. **Reference-video mode analyses structure only**; output uses our
   footage/script. Stock/AI provenance recorded per asset; AI-content
   labelling where platforms require it.
5. **Engines are detected, probed, and honest**: missing engine or
   GPL-only filter = clear message + fallback, never silent failure.
6. If Ali ever wants OpenMontage code itself inside, the price is
   relicensing the unified project AGPL-3.0 — his explicit decision,
   recorded, before a single file is copied.

## Sources (checked 2026-12-22)

- OpenMontage repo/README (AGPL-3.0, architecture, pipelines, Backlot,
  governance): https://github.com/OpenMontageInc/OpenMontage
- Independent OpenMontage reviews/counts:
  https://marktis.com/tools/openmontage/ ·
  https://brain.lipowczan.pl/AI/TOOLS/OpenMontage ·
  https://omniscient.computer/en/e/tool/openmontage/
- Programmatic-video licences (Remotion source-available ≤3, HyperFrames
  Apache-2.0, Motion Canvas/Revideo/Manim/MoviePy/Editly MIT, FFmpeg
  LGPL/GPL): https://remocn.dev/docs/guides/after-effects-alternatives-for-developers ·
  https://reelsdk.com/learn/how-to-make-a-video-with-code ·
  https://www.remotion.dev/docs/acknowledgements
- NLE cores (Shotcut/Kdenlive GPL-3.0, MLT LGPL, OpenCut MIT,
  MoneyPrinterTurbo MIT): https://www.shotcut.org/credits/ ·
  https://pickopensource.com/category/video-editors ·
  https://mindexa.pages.dev/open-source
- Blender licence + headless CLI: https://www.blender.org/about/license/ ·
  https://voyager.so/resources/apps/blender
- Agent Skills spec/format: https://agentmcpdirectory.com/standards/agent-skills ·
  https://theaiengineering.com/articles/agent-skills
- Skill registries + security: https://snyk.io/blog/snyk-vercel-securing-agent-skill-ecosystem/ ·
  https://www.paperclipped.de/en/blog/ai-agent-skills-marketplace/ ·
  https://dev.to/redpeaksoftware/leaderboardcoup-skillssh-why-registry-safe-badges-missed-5050-malicious-ai-skills-and-318
- Stock/TTS licences (Pexels/Pixabay/NASA/Archive.org; Kokoro Apache,
  Chatterbox MIT, Piper GPL-3.0, XTTS/F5 non-commercial):
  https://www.walidriachy.com/lab/faceless-channel-scanner ·
  https://dev.to/creeta/101k-stars-and-cant-do-long-form-moneyprinterturbos-limit-26jk
- Prior local research this builds on: `docs/research/media-patterns.md`
  (FFmpeg/Remotion/whisper/Piper/Kokoro/OTIO/MLT/yt-dlp licence detail).
