# Agent-alone video production (wave 19, VIDEO-BY-AGENT lane)

One prompt in, one finished video out. The agent pipeline does every
stage itself and records each stage, decision, warning and honesty
label in a JSON report:

```text
prompt -> research notes -> script -> scenes -> voice -> subtitles
       -> visuals/templates -> music -> render MP4 -> QC probe -> report
```

Code: `crates/media/src/agent_video.rs` (wired in `crates/media/src/lib.rs`,
doctor block `agent_video`). Live example:
`crates/media/examples/wave19_agent_video.rs`. Evidence:
`evidence/wave19-agent-video/`.

```bash
cargo run -j2 -p unified-media --example wave19_agent_video
cargo run -j2 -p unified-media --example wave19_agent_video -- --batch
cargo test -j2 -p unified-media agent_video
```

## How it works (existing engines, no fake layer)

`agent_video` is an orchestrator over the native studio engines, not a
second renderer:

| Stage | Engine | Native / engine label |
|---|---|---|
| Research notes | prompt + caller notes/files, sentence/keyword/figure extraction in `agent_video` | native; **no web browsing, no invented facts** |
| Script | deterministic native writer over the notes (note sentences verbatim), or explicit script | native; not a language model |
| Plan (template/preset/captions/music) | `studio_request::plan_from_request` keyword planner, reason per decision | native rules |
| Scenes/timing | `studio_project` split + speech-fit in the renderer | native |
| Voice | `studio_tts`: Piper / espeak-ng / ffmpeg flite / Festival / external command, auto-detected | local TTS engine; tone placeholder labelled **NOT speech** when no engine exists |
| Subtitles | `studio_subtitle` cues, SRT/ASS sidecars, burned (libass) and/or soft `mov_text` | native cues; libass rasterisation is ffmpeg |
| Visuals | template colour cards, native gradient posters (`studio_native::RgbImage`), or caller image/video assets | native generation; not footage unless assets supplied |
| Music | native synthesized beds (`calm-pad`/`bright-pad`/`deep-pad`) or user file, sidechain-ducked under voice | native synth + mix; non-WAV user files decoded by ffmpeg (labelled) |
| Render | `studio_render::render_project_with_options` | ffmpeg encode/concat engine |
| QC probe | native MP4 probe (`native_ops`), native QC (`qc`: project/SRT/render/container + `agent.*` checks), ffprobe verification (`studio_poster::verify_output`), SHA-256, posters | native + ffprobe engine |

An explicitly requested voice engine that is unavailable is refused
(fail-closed) unless `allow_tone_fallback` is set, and then the
fallback is labelled. Dissolve/slide transitions are planned as such
but executed as fades by the segment renderer; the report says so.

## Options

`AgentVideoRequest` (only `prompt` required; JSON-serializable):

- **Style presets** (14): `viral-short`, `promo-pop`, `news-desk`,
  `calm-explainer`, `tutorial-clean`, `documentary-film`, `quote-card`,
  `podcast-clip`, `kids-bright`, `tech-review`, `travel-postcard`,
  `fitness-energy`, `announcement-portrait`, `business-pitch` — each
  bundles template + aspect + caption style/mode + music + transition
  + tone + visuals. Explicit fields always win over the style.
- **Templates**: all 28 studio templates; **presets**: all 13 render
  presets; **aspect**: 9:16 / 16:9 / 1:1 / 4:5 / 3:4 / 21:9 crossed
  with **quality** draft / standard / full.
- **Captions**: 14 styles (classic, bold-yellow, karaoke-pop,
  large-accessible, boxed-news, …) × mode burned-and-soft /
  burned-only / soft-only / sidecar-only.
- **Voice**: auto / piper / espeak (voice + speed) / flite
  (awb/kal/kal16/rms/slt) / festival / external / tone.
- **Music**: auto / none / bed / user-file, with gain and duck dB.
- **Transitions**: cut / fade / dissolve / slide-left + duration.
- **Visuals**: template-cards / gradient-posters / user-assets.
- **Script**: explicit script, research notes/files, tone
  (friendly/professional/energetic/calm/news/playful), scene count,
  target duration, intro/outro/title-cards/posters switches.
- **Batch**: `run_agent_video_batch` renders 1–32 requests
  sequentially, each alone in its own directory, duplicate output
  names refused up front, one failure never stops the batch,
  `batch-report.json` summary. `plan_agent_video_batch` validates
  without rendering.

API: `plan_agent_video`, `run_agent_video`, `plan/run_agent_video_batch`,
`agent_video_catalogue` (every option axis for UI/agent discovery),
`agent_video_doctor`, and JSON dispatch `dispatch_agent_video`
(`catalogue` | `doctor` | `plan` | `run` | `batch`) for agent/tool
surfaces.

Each run writes into the output directory: `<name>.mp4`,
`<name>.srt`, `<name>.ass`, poster PNGs, `visuals/` scene images,
`research-notes.json`, `script.txt`, `scenes.json`, `project.json`,
`plan.json`, `voiceover-plan.json`, `render-report.json`,
`probe.json`, `qc.json`, `report.json`, `DELIVERY.md`.

## Measured live result (this environment)

Example prompt: vertical promo for a Kabul bakery opening, with three
caller research notes, gradient-poster visuals, draft quality.

- MP4: 540×960 h264 + aac + mov_text, 27.25 s, 4,082,065 bytes,
  SHA-256 `b038b89e6cc91663a87bcdaab564a1d48d4016f7825bf7f338045ce956e729da`
- 7 scenes (intro + hook + 3 research scenes + close + outro),
  7 caption cues, burned + soft track, style `bold-yellow`
- Voice: `ffmpeg-flite voice=slt`, real synthesized speech
  (`voice_is_speech: true`), scene timing fitted to measured speech
- Music: native synthesized `bright-pad`, ducked under voice
- QC: score 100, 55 pass / 0 warn / 0 fail (native probe + ffprobe
  verification both green); 3 poster variants generated
- Tests: 6 agent-video tests pass, including a real MP4 render test
  (square draft, gradient visuals, music bed, QC + artifacts checked)

## Unproven / honest limits

- No external research inside this module: an agent brain that browses
  must pass its findings as `research_notes`/`research_files`. Without
  notes or a script the narration is a structural draft and the report
  warns about it.
- Script writing is deterministic native rules, not model reasoning;
  it cannot judge facts or write for an arbitrary topic beyond the
  supplied notes.
- Visuals are cards/gradient posters unless the caller supplies
  image/video assets; no stock footage or image generation.
- Voice quality is the local engine's (flite here: intelligible,
  robotic). Piper/espeak paths are detected and labelled but were not
  the engine used in this evidence run; Windows render/TTS unproven.
- Batch is sequential by design (one ffmpeg render at a time).
