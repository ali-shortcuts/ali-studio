# Native reimplementation map — capability → Rust module/skill

Date: 2026-12-22. Ali's direction: OpenMontage and all named tools
brought in and **coded natively inside** the unified Rust tool.
"Native" = our own Rust code / our own skill text, clean-room from
patterns. Licence basis = why we may build it this way. Priority:
P0 = foundation/next wave, P1 = high value, P2 = later, P3 = optional.
Effort: S days, M 1–2 weeks, L multi-week (one lane, incl. tests).

Module names are proposed homes; existing crates: `media`, `ali-studio`,
`orchestration`, `gateway`, `website`, `core`, `unified`.

## A. OpenMontage core (AGPL-3.0 → patterns only, clean-room)

| # | Capability (source pattern) | Native Rust module / skill to build | Licence basis | Pri / Eff |
|---|---|---|---|---|
| A1 | Stage spine research→proposal→script→scene_plan→assets→edit→compose, human gates | `orchestration::pipeline` — typed `Stage` state machine, gate = approval checkpoint, resumable | Workflow idea, not expression; own implementation | P0 / M |
| A2 | Pipeline manifests (YAML playbooks) | `orchestration::pipeline::manifest` — own TOML/JSON schema (stages, tools, gates, criteria), validator | Own schema design | P0 / S |
| A3 | Tool registry: discover, support envelope, provider menu | `core::registry` — every media/agent tool registers name, schema, cost class, licence card, engine needs; `doctor` reports envelope | Own design; aligns with existing catalogs | P0 / M |
| A4 | Scored provider selection (7 dimensions) + decision log | `orchestration::provider_score` — score quality/cost/speed/licence/locality/reliability/rights; log every choice with reasons | Own scoring design | P0 / M |
| A5 | Checkpoints: resumable JSON, decision log, cost snapshot | `orchestration::checkpoint` — project dir state, atomic writes, resume/replay | Own design | P0 / S |
| A6 | Budget controls: estimate at proposal, per-asset cost, pre-render gate | `orchestration::budget` + frontend cost wall | Own design | P1 / S |
| A7 | Reviewer skill + quality gates (schema, playbook, QC) | `media::review` — ffprobe validation, frame sampling, audio levels, subtitle checks, delivery-promise diff; reviewer skill text ours | Own checks; FFmpeg subprocess | P0 / M |
| A8 | Director skills per stage (HOW to do each stage) | First-party skill pack `skills/pipelines/<pipeline>/<stage>/SKILL.md`, written by us for our tools | Own text (never paraphrase theirs) | P0 / L (incremental) |
| A9 | Creative technique skills | `skills/creative/*` ours: hook, pacing, kinetic type, colour story, sound design, thumbnail… | Own text; generic craft knowledge | P1 / L (incremental) |
| A10 | Core tool skills + Layer-3 tech packs, tool→skill dependencies | `skills/core/*`, `skills/tech/*`; registry entry declares `skills = [...]`, loader discloses progressively | Own text; Agent Skills format (Apache-2.0 spec) | P1 / M |
| A11 | Backlot living storyboard (board from project files, approval gate, replay) | `unified::board` (frontend) reading checkpoint/project files; contact-sheet gate; run replay from timestamps | Own UI/design | P1 / M–L |
| A12 | Reference-video → grounded plan (analyse transcript/pacing/scenes/style; 2–3 concepts; keeps/changes; cost) | `media::reference` — ingest (own/licensed), scene-detect, transcript, pacing stats → proposal artifact. Structure only, no reuse | Own analysis; rights rule §5 README | P1 / M |
| A13 | Real-footage corpus path (stock/open archives → motion clips → timeline) | `media::corpus` — search/download via official APIs, rights ledger, clip ranking vs scene plan | Per-source API/asset licences (ledger) | P0 / M |
| A14 | Style system + platform output profiles | `media::style`, `media::profiles` — named style tokens (palette/type/motion/caption), per-platform aspect/duration/loudness/caption rules | Own design | P1 / S |
| A15 | 12 production pipelines | Pipeline manifests + director skills over existing ali-studio sections: explainer, animation, avatar, cinematic, clip-factory, documentary, hybrid, localization-dub, podcast-repurpose, screen-demo, talking-head, character-animation | Own manifests/skills; each maps to existing tools where present | P1 / L (one by one) |
| A16 | Zero-key path (offline TTS, open footage, FFmpeg, word subtitles) | Default provider set: Kokoro + corpus + FFmpeg + whisper.cpp; paid providers opt-in | Apache/MIT/free-licence defaults | P0 / S (policy+defaults) |

## B. Programmatic video engines (patterns native, engines gated)

| # | Capability | Native module | Licence basis | Pri / Eff |
|---|---|---|---|---|
| B1 | Remotion: frame(t)→raster, composition-as-code, data-driven scenes | `media::scene_spec` + ali-studio rasteriser: JSON scene spec, easing, text/shape/image layers, frame-parallel rawvideo pipe to FFmpeg | Pattern; Remotion itself source-available → gated external only, never default | P0 / M |
| B2 | HyperFrames: HTML/CSS/GSAP seekable → MP4, block registry | Extend `ali-studio::rust_form::html_animation` (plan/verify exist); block library ours; detected Chrome engine | Apache-2.0 — may also invoke as external tool | P1 / M |
| B3 | Motion Canvas/Revideo: generator scene sequencing synced to narration | `media::sequencer` — scene steps as Rust state machines timed to voice cues | MIT pattern | P1 / M |
| B4 | Editly: declarative JSON edit spec | `media::edit_spec` typed spec → filtergraph compiler (trim/scale/overlay/xfade/ass/loudnorm single pass) | MIT pattern; own spec | P0 / M |
| B5 | MoviePy: clip algebra | `media::clip` typed ops (subclip/concat/composite/text/audio) compiling to B4 spec — no NumPy frame path | MIT pattern | P1 / S |
| B6 | Manim: maths/equation animation | `ali-studio::vector_motion` extension: axes/graphs/geometry, equation layout subset, draw-on animation | MIT pattern; TeX external-detected only | P2 / M |
| B7 | Lottie playback | `media::lottie` subset player (shapes/transforms/keyframes) → rasteriser; honest unsupported-feature report | Format facts; players MIT/Apache | P2 / M |
| B8 | OpenCut: timeline-as-data, agent+human same model | `media::timeline` model + tool API mutations + frontend editor surface | MIT pattern | P1 / L |

## C. Timeline / NLE / interchange

| # | Capability | Native module | Licence basis | Pri / Eff |
|---|---|---|---|---|
| C1 | MLT XML (Shotcut/Kdenlive round-trip) | `media::interchange::mlt` read/write; `melt` optional detected renderer | Format interchange; MLT LGPL/GPL-parts → subprocess only, no linking, no GUI code (GPL-3.0) | P1 / M |
| C2 | OpenTimelineIO import/export | `media::interchange::otio` serde model, RationalTime, editorial round-trip tests | Apache-2.0 schema | P1 / S–M |
| C3 | EDL (CMX3600) / FCPXML writers | `media::interchange::{edl,fcpxml}` plain-text writers | Format facts | P2 / S |
| C4 | FFmpeg filtergraph mastery | `media::filtergraph` typed builder, pad labels, split fan-out, escaping, capability matrix, `-progress` parsing, ducking (sidechaincompress), xfade offset arithmetic | FFmpeg LGPL/GPL-by-build → subprocess + probe; never bundle nonfree | P0 / M |
| C5 | Analysis-then-act QC (black/freeze/crop/silence/scene/loudness) | `media::qc` detector parsers → JSON → repair actions; unblocks Python-gated tools | Own parsers over FFmpeg metadata | P0 / S–M |

## D. Speech, captions, dubbing, stock

| # | Capability | Native module | Licence basis | Pri / Eff |
|---|---|---|---|---|
| D1 | whisper.cpp provisioning + model manager + DTW word times + VAD chunking | `media::stt` download-on-first-use, checksum + licence card, fa/ps model guidance | MIT code+weights | P0 / M |
| D2 | Caption engine (reflow, CPS, ASS, RTL fa/ps/ar, karaoke) | `media::caption` (exists — extend) | Own code | P0 / S |
| D3 | TTS ladder | `media::tts`: Kokoro default; Chatterbox cloning opt-in; Piper external + voice-licence registry; XTTS/F5 labelled NC opt-in only | Apache / MIT / GPL-external / NC-labelled | P0 / M |
| D4 | Subtitle translation + dub pipeline (transcribe→translate→TTS→atempo fit→duck→loudnorm) | `media::dub`; Argos/OPUS-MT per-pair licence check, MADLAD/M2M100 fallback, NLLB excluded from commercial defaults | MIT/CC-BY/Apache per model; NLLB CC-BY-NC excluded | P1 / M–L |
| D5 | Stock corpus: Pexels/Pixabay/Unsplash/Wikimedia/NASA/Archive.org/Openverse + music/SFX (Freesound/Jamendo) | `media::corpus` (A13) official APIs only, rate-limit/cache, attribution + rights ledger, no bulk scrape, no endorsement implication | Per-source licence/API terms recorded per asset | P0 / M |
| D6 | MoneyPrinterTurbo recipe: topic→short, cached intermediates, publish | Pipeline manifest `clip-factory`/`shorts` over A1+A13+D1–D3 + publish checklist (platform terms, AI labelling) | MIT pattern; own implementation | P1 / M |

## E. Agent skills layer ("hundreds of skills", done safely)

| # | Capability | Native module | Licence basis | Pri / Eff |
|---|---|---|---|---|
| E1 | Agent Skills format parser/validator | `core::skills` — frontmatter rules (name/description/license/compatibility/metadata/allowed-tools), folder match, size limits | Spec Apache-2.0 / docs CC-BY-4.0 | P0 / S |
| E2 | Progressive-disclosure loader (metadata → body → references/scripts) | `orchestration::skill_loader` — token-budgeted, match by description, load on demand | Own design | P0 / S |
| E3 | First-party skill pack (the real "hundreds": pipeline directors × stages, creative, core, tech, meta/reviewer) | `skills/**` in repo, ours, versioned with tools; generated index + capability counts | Own text | P0→P1 / L incremental |
| E4 | Curated third-party import (skills.sh/SkillsMP/ClawHub/marketplaces) | `core::skills::import` — per-skill licence check, hidden-instruction/auto-exec/exfil scan, permission declaration, hash pin, human approval; **never bulk, never auto-exec** | Per-skill licence; no licence = no copy | P1 / M |
| E5 | Skill↔tool binding + allowed-tools enforcement | Registry (A3) + loader: skill may only call declared tools; side-effect skills need explicit user invocation | Own design; MCP for tool surface | P1 / S |
| E6 | Skill evaluation (does the skill actually improve output?) | `orchestration::skill_eval` — golden tasks per pipeline, before/after scoring, regression gate | Own design | P2 / M |

## F. True engine remainders (detected external, native contract)

| Engine | Why not native | Native contract we build | Licence handling |
|---|---|---|---|
| FFmpeg/ffprobe | Codec/filter universe, decades of C | Filtergraph compiler + capability probe + progress/QC parsers (C4/C5) | Subprocess; probe build flavour; bundle only licence-clean builds, never nonfree |
| Blender (Cycles/EEVEE, VSE, rigging) | Full 3D DCC, C/C++ | Scene-spec→glTF, headless job queue, turntable/product/storyboard presets, frame ingest; native scene3d for simple cases | GPL: detected external; outputs user's; distributed bpy templates kept minimal/separate/GPL-labelled |
| Chromium (HTML render) | Browser engine | HTML scene spec + virtual-clock capture orchestration; native rasteriser first | BSD-3-Clause engine, detected |
| MLT `melt` | NLE framework | MLT XML interchange (C1) | LGPL/GPL-parts: subprocess only |
| whisper.cpp / Kokoro / Piper / stable-diffusion.cpp | Model runtimes + weights | Model manager, licence cards, job queues (D1/D3) | MIT/Apache/GPL-external/per-model cards |
| LaTeX (Manim-class typesetting) | Typesetting system | Native equation-layout subset (B6) | Detected optional |

Everything not in table F is native Rust / our own skill text. That is
the honest split: **the production brain, skills, pipelines, timeline,
captions, corpus, board and governance are 100% ours; only codec,
3D-render, browser-render and model-inference cores remain engines —
exactly as they do inside OpenMontage, Remotion and Shotcut themselves.**
