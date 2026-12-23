# Wave-11 agent video proof ("go make a video")

One natural-language request in, a real probe-verified MP4 out, with a
complete monitor timeline. English only.

Request under test:

> Make me a short vertical promo video about our new bakery opening in
> Kabul this Friday. Three scenes, English subtitles, ready to post as
> a Short.

## Run

```sh
./run.sh
```

Builds the standalone harness (capped at 2 jobs, target under
`.target/`) and runs it. Requires `ffmpeg`/`ffprobe` on PATH. No
browser, no live provider, no network beyond loopback.

## What is real, what is fixture

Real, from this repository:

- `unified-orchestration` agent loop: exactly-once tool dispatch,
  provider retry, verifier gate, checkpoint.
- `unified-gateway` `Gateway::handle_http`: routing, tool-call
  translation, guardrails, upstream timeout (behind a loopback shim
  mirroring the unified binary's `openai_chat` monitor wrapper).
- Studio modules `crates/media/src/studio_*.rs` (by `#[path]`, as in
  the wave-10 studio proof): `apply_template`, `plan_voiceover`,
  subtitle cues/validation, `render_project` driving real ffmpeg.
- One shared `bugs.jsonl` monitor file (gateway + orchestration),
  verified for seq continuity, step start/finish pairs, and
  exactly-once dispatch under an injected timeout+retry that re-emits
  the expensive render call.

Fixture:

- The model/planner is a deterministic local mock speaking the OpenAI
  chat-completions shape. It derives template/preset/script from the
  request by keyword rules and drives the tools step by step. This
  proves the pipeline plumbing, not reasoning quality. The live
  website-model brain needs Ali's sign-in in a browser.

## Outputs

Evidence lands in `../../evidence/wave11-agent-video/`:
`bakery-opening-promo.mp4` (+ `.srt`/`.ass` sidecars), `plan.json`,
`project.json`, `voiceover-plan.json`, `render-report.json`,
`ffprobe.json`, `ffprobe.txt`, `frame.jpg`, `DELIVERY.md`,
`bugs.jsonl`, `evidence.json` (checks, counts, timeline, gaps).

## Known gaps

See `docs/agent-video-wave11.md`. Headline: no agent tool-registry
entry in the shipped binary exposes plan/render/probe yet (studio
read surfaces exist in the wave-11 API). `harness/src/video_tools.rs`
is the bridge the coordinator must integrate. Voiceover here is
ffmpeg flite speech (robotic), labelled in the render report.
