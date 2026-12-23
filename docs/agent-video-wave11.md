# Agent video end-to-end proof (wave 11, lane 18)

"Whatever he asks the agent, it does it" — proven for one concrete
request, end to end, on wave-10 surfaces:

> Make me a short vertical promo video about our new bakery opening in
> Kabul this Friday. Three scenes, English subtitles, ready to post as
> a Short.

Result: a real vertical MP4 with muxed English subtitles, produced by
the agent loop driving the studio pipeline, with a complete monitor
timeline and exactly-once execution under an injected retry.

Harness: `tests-live/wave11-agent-video/` (`./run.sh`).
Evidence: `evidence/wave11-agent-video/` (MP4, sidecars, plan/project/
voiceover/render/probe JSON, frame grab, delivery note, `bugs.jsonl`,
`evidence.json` with every check).

## Chain

1. **Request** — one natural-language English request, carried as the
   single agent-loop step prompt.
2. **Planner** — deterministic fixture model (local mock provider,
   OpenAI chat-completions + tool calls) behind the real gateway. It
   derives the plan from the request by keyword rules:
   `vertical`/`short` -> preset `shorts-1080` (1080x1920),
   `promo`/`opening` -> template `promo`, `bakery`/`kabul`/`friday`
   -> a three-scene script. Derived keywords are recorded in
   `plan.json`.
3. **Skills pipeline (real tools)** — agent tool calls, each checked
   by the planner before the next:
   - `plan_video` -> `studio_render::apply_template` (intro card,
     3 script scenes, outro; voiceover + subtitle tracks), project
     validation, `plan.json`/`project.json`.
   - `plan_voiceover` -> `detect_tts_provider` + `plan_voiceover`,
     `voiceover-plan.json`.
   - `make_subtitles` -> `cues_from_project` + `validate_cues`,
     SRT/ASS generation.
   - `render_video` -> `render_project` driving real ffmpeg:
     per-scene segments, concat, `mov_text` subtitle mux, SRT/ASS
     sidecars. Real MP4 out.
   - `probe_video` -> ffprobe stream/duration evidence, frame grab,
     non-black luma check, audio mean-volume check.
   - `write_delivery_note` -> `DELIVERY.md`.
4. **Exactly-once under retry** — after the render finishes, the mock
   upstream stalls once past the gateway's 800 ms upstream timeout
   (real gateway 504). The loop retries; the planner re-emits the
   already-dispatched render call id together with probe. The
   duplicate is a cache hit: render executes exactly once and the
   MP4 sha256 after the run equals the sha256 recorded at render time.
5. **Monitor timeline** — one shared `bugs.jsonl` (gateway +
   orchestration): seq contiguous from 1, agent-run / model-call /
   gateway / tool-dispatch / verifier-gate start-finish pairs
   complete, one cache-hit point with no second render dispatch,
   chronological step order, no request text in the monitor file.

## What is fixture, what is real

Real: orchestration agent loop (exactly-once dispatch, provider
retry, verifier gate, checkpoint), gateway crate (routing, tool-call
translation, guardrails, upstream timeout), studio modules
(`crates/media/src/studio_*.rs`, included by `#[path]` as in the
wave-10 studio proof), ffmpeg render, ffprobe verification.

Fixture: the model/planner. It is a deterministic state machine, not a
live website/API model. This proves request -> plan -> tools -> video
plumbing and monitor completeness, not reasoning quality.

## Measured result (this run)

31/31 checks pass. MP4: 1080x1920 h264 + aac + mov_text, 16.02 s
(planned 15.2 s, speech timing fit), 1,044,681 bytes, frame grab
non-black (max YAVG 71.1), audio mean -13.9 dB. Monitor: 52 events,
seq 1..=52 contiguous, summary clean (0 malformed/gaps/dup/orphan/
open/taxonomy), model-call 8 start / 7 finish / 1 error, gateway
openai_chat 8/7/1, tool-dispatch 6 start / 7 finish with exactly one
cache-hit point and one render dispatch. `audit_healthy=false` for
the same known reason as wave 10 (gateway provider_failed cause
taxonomy), timeline itself complete.

## Gaps for coordinator integration

1. **No agent tool exposes the renderer.** The wave-11 unified API
   exposes studio projects/templates/queue read surfaces, but no
   agent tool-registry entry (or CLI/MCP tool) exposes
   plan/voiceover/subtitles/render/probe, so the shipped binary's
   agent cannot make a video yet. This lane's
   `tests-live/wave11-agent-video/harness/src/video_tools.rs` is the
   bridge to integrate (register the six tools in the unified tool
   registry, backed by `unified-media`'s studio modules). Until then
   "go make a video" works in the harness, not in the product.
2. **Voiceover speech is robotic.** In this environment
   `detect_tts_provider` selects ffmpeg flite (`voice=slt`,
   `voiceover_is_speech=true`, 5/5 speech scenes in
   `render-report.json`): real synthesized speech, not natural
   quality. No espeak/neural TTS is proven.
3. **Visuals are colour title cards.** The template pipeline has no
   image/video asset generation, stock footage, or music mixing step
   (sourced audio tracks are explicitly refused by the renderer).
   A richer "make a video" needs an asset step in the plan.
4. **Gateway tokio feature.** `unified-gateway` uses `tokio::select!`
   without declaring tokio's `macros` feature; standalone builds fail
   and harnesses enable it (same finding as wave-10 lane 2). Fix
   belongs in `crates/gateway`.
5. **Unified binary socket path unproven here.** The gateway crate is
   exercised behind a loopback shim mirroring the binary's
   `openai_chat` monitor wrapper; the binary itself was not rebuilt
   or run in this lane.

## Unproven

- Live website model (Duck.ai/Gemma/Arena/...) as the agent
  brain/planner: needs Ali's sign-in in a browser. The fixture
  planner's keyword rules are not a substitute for model reasoning —
  e.g. it cannot write a script for an arbitrary topic, choose
  footage, or react to a failed render beyond the scripted checks.
- Live API provider model: fixture mock only, by design.
- Natural speech voiceover, real footage/images, music: absent
  here (gaps 2-3 above).
- Windows render path: proven on Linux ffmpeg only.
