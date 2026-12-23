# Video studio depth -- wave 11, lane 2

Local only, version v0.1. This document is the contract for the
frontend/integration lane: the studio core is native Rust in
`crates/media`, the JSON shapes below are produced by
`crates/media/src/studio_api.rs`, and HTTP wiring (behind the existing
admin-token gate, loopback only) is the integration lane's job -- this
lane does not edit `crates/unified` or `webchat/`.

## What was built

| Area | Module | Summary |
|---|---|---|
| Real local TTS | `studio_tts.rs` | Detection + synthesis: Piper -> espeak-ng/espeak -> ffmpeg `flite` filter -> Festival `text2wave` -> labelled tone. Measured speech duration returned per scene. |
| Caption burn-in | `studio_render.rs` | ASS captions rasterised into frames (libass) and/or soft `mov_text` track; SRT/ASS sidecars always. Verified by native frame pixel analysis. |
| Templates gallery | `studio_gallery.rs` + `studio_render.rs` | 10 templates with metadata, tags, categories, scene hints, preview spec, native PNG previews, search. |
| Asset library | `studio_assets.rs` | Ingest (copy into `<root>/<kind>/`), SHA-256 dedup with tag merge, tag/untag, extended search, duplicate groups, prune, atomic index persistence. |
| Batch queue + progress | `studio_queue.rs` | Priority queue with per-job percent/stage/scene counters, cancel (queued immediate, running at stage boundary), retry, persistence, pollable snapshot JSON. |
| Native media ops | `studio_native.rs` | SHA-256, PCM16 WAV I/O, tone generation, gain/fade/normalize, pad/trim, mix+duck, linear resample, RMS/peak, silence ranges, RGB gradients/layout, PPM read, PNG write, caption-band and frame-diff statistics. |
| API shapes | `studio_api.rs` | Pure request/response functions; validation + exact JSON for the routes below. |

Speech-first timing: narration is synthesized **before** rendering,
each scene is stretched to `speech + 0.35s` when the voice needs more
room, and subtitle cues are generated from the fitted timeline -- so
speech is never truncated and captions cannot drift from the voice.

## TTS verdict (honest)

On this machine there is no espeak-ng, Piper or Festival binary, but
the system ffmpeg is built with `--enable-libflite`, so the `flite`
filter synthesizes **real speech** (CMU Flite, English voices
`awb kal kal16 rms slt`; default `slt`). That is the engine used in
the evidence video. Flite is intelligible but robotic and
English-only -- it is a working floor, not the quality ceiling.

Seam for Ali's machine (no code change, no download by the tool):

- **Piper (best quality):** install the Piper binary and one `.onnx`
  voice model, set `UNIFIED_PIPER_MODEL=/path/to/voice.onnx`
  (optionally `UNIFIED_PIPER_BIN`). Detection prefers Piper.
- **espeak-ng:** install it; detection finds it on PATH
  (multilingual, including Persian voices where packaged).
- **Any other local engine:** `UNIFIED_TTS_COMMAND="my-tts --text {text} --out {out}"`
  -- argv-only substitution, never a shell.
- **Nothing installed:** voiceover is a native generated tone,
  labelled `tone-placeholder (NOT speech)` in every report and API
  response. It is never presented as speech.

`GET /admin/studio/tts` reports per-engine availability plus this
install hint, so the UI can show exactly what is missing.

## Native vs engine-driven, per operation

Ali's rule: coded natively inside the one pipeline, agent-accessible;
external engines only where native is not feasible.

| Operation | Native Rust | Engine | Notes |
|---|---|---|---|
| Script -> scenes, timing estimate | yes `studio_project` | -- | Sentence/paragraph split, word-rate durations |
| Subtitle cues, wrap, SRT/ASS generation | yes `studio_subtitle` | -- | One timing source for voice/captions/render |
| Speech-duration fitting of scenes | yes `studio_render` | -- | Measured WAV duration stretches scenes |
| Speech synthesis | -- | flite / espeak-ng / Piper / Festival | Local engines only; tone fallback is native |
| Tone placeholder generation | yes `studio_native::PcmAudio::tone` | -- | Sine + envelope, labelled NOT speech |
| WAV read/write, resample, pad/trim, fade, gain, normalize, mix+duck, RMS/peak, silence detection | yes `studio_native` | -- | PCM16; linear resample labelled as speech-grade |
| SHA-256 hashing, asset dedup/tag/search/index | yes `studio_native` + `studio_assets` | -- | FIPS 180-4 implementation, vector-tested |
| Template metadata/search/preview spec | yes `studio_gallery` | -- | -- |
| Template preview image (gradient + layout + caption safe-zone) | yes native PNG encoder | -- | No text rasterised natively |
| Template preview with title text | -- | ffmpeg drawtext | Optional engine variant |
| Scene title-card text on video | -- | ffmpeg drawtext | Font rasterisation |
| Colour-card / image / clip scene encode, concat | -- | ffmpeg libx264/AAC | Video codecs are engine territory |
| Caption burn-in | cue/ASS generation native | ffmpeg libass (`ass` filter) | Re-encodes video, copies audio |
| Soft subtitle mux (`mov_text`) | -- | ffmpeg | -- |
| Frame extraction for verification | -- | ffmpeg | PPM frames |
| Caption-band / frame-diff verification | yes `studio_native` pixel stats | -- | Burned vs no-burn twin comparison |
| Batch queue, progress, cancel/retry, snapshot | yes `studio_queue` | -- | `Arc<Mutex<..>>`, pollable |
| API validation + JSON shapes | yes `studio_api` | -- | HTTP wiring is the integration lane |

## Endpoints for the frontend lane

All under the existing admin gate. Poll jobs every 500-1000 ms while
any job is `queued`/`running`; stop when all are terminal
(`done`/`failed`/`cancelled`).

| Route | Handler (`studio_api`) | Notes |
|---|---|---|
| `GET /admin/studio/templates?query=&category=` | `templates_response` | Gallery + preview specs + categories |
| `GET /admin/studio/presets` | `presets_response` | 6 render presets |
| `GET /admin/studio/tts` | `tts_response` | Engine availability + install hint |
| `GET /admin/studio/assets?query=&kind=&tag=` | `assets_response` | `kind`: video/audio/image/subtitle/font/other |
| `POST /admin/studio/assets/ingest` | `ingest_asset_request` | Body `{path, tags[]}` -> `{deduplicated, asset}` |
| `GET /admin/studio/jobs` | `jobs_response` | **Poll this** -- snapshot shape below |
| `GET /admin/studio/jobs/{id}` | `job_response` | Single job, same job shape |
| `POST /admin/studio/jobs` | `enqueue_job_request` | Body below -> created job |
| `POST /admin/studio/jobs/{id}/cancel` | `job_action_request(.., "cancel")` | Queued: immediate. Running: stops at next stage |
| `POST /admin/studio/jobs/{id}/retry` | `job_action_request(.., "retry")` | Failed/cancelled only |

Worker: run `studio_queue::run_shared_queue(&shared, &provider,
work_root, resolve)` on a background thread; `resolve` maps a job to
its `StudioProject` (build it from template + script at enqueue time
and keep it in server state, or persist projects beside the queue
file). Persist with `StudioQueue::save/load` so progress survives a
restart (running jobs should be marked failed on boot -- integration
lane decision).

### `POST /admin/studio/jobs` body

```json
{
  "id": "optional-job-id",
  "project_name": "my video",
  "template_id": "news",
  "preset_id": "youtube-720",
  "output_path": "/path/to/out.mp4",
  "priority": 0,
  "burn_captions": true
}
```

`preset_id` defaults to the template's preset, else `youtube-720`.
`priority` range -100..100, higher runs first, FIFO within a
priority. Errors are plain strings (`unknown template: ...`,
`output_path must end in .mp4: ...`, duplicate id/output, unknown
preset) -- map them to HTTP 400 with `{"error": "..."}`.

### `GET /admin/studio/jobs` snapshot (poll target)

```json
{
  "version": 1,
  "generated_unix": 1766400000,
  "counts": {"queued": 1, "running": 1, "done": 2, "failed": 0, "cancelled": 1, "total": 5},
  "overall_percent": 62.5,
  "jobs": [
    {
      "id": "job-1",
      "project_name": "my video",
      "preset_id": "youtube-720",
      "template_id": "explainer",
      "output_path": "/path/to/out.mp4",
      "priority": 0,
      "status": "running",
      "progress_percent": 47.5,
      "stage": "scene",
      "scenes_done": 3,
      "scenes_total": 5,
      "message": "Rendered scene 3/5 (scene-2)",
      "burn_captions": true,
      "attempts": 1,
      "created_unix": 1766399900,
      "started_unix": 1766399950,
      "finished_unix": null,
      "output_bytes": null,
      "cancel_requested": false,
      "error": null
    }
  ]
}
```

Stages: `queued -> preparing -> voiceover -> scene -> concat ->
captions -> mux -> done`, or `failed` / `cancelled`. Percent bands:
voiceover 2-15, scenes 15-75, concat 80, captions 90, mux 98,
done 100. Percent never moves backwards within an attempt.

### Template object (gallery)

```json
{
  "id": "news", "name": "News report", "description": "...",
  "category": "news", "tags": ["news", "report"],
  "default_preset_id": "youtube-1080",
  "palette": ["#0b1e3a", "#12325e", "#0e2a4a", "#163a66"],
  "intro_title": "News", "outro_title": "End of report",
  "scene_hints": ["Lead with the headline"],
  "preview": {
    "layout": "landscape", "background": "#0b1e3a", "accent": "#163a66",
    "title": "News", "subtitle": "News report",
    "aspect_ratio": 1.777, "width": 1920, "height": 1080,
    "caption_safe_zone_fraction": 0.18
  }
}
```

The UI can draw previews from `preview` alone (CSS gradient), or
serve the native PNGs from `render_all_previews_native`.

### Asset object

```json
{
  "path": "/library/video/1a2b3c4d-clip.mp4", "name": "clip.mp4",
  "kind": "Video", "extension": "mp4", "size_bytes": 123456,
  "hash_sha256": "1a2b3c4d...", "tags": ["news"], "added_unix": 1766399900
}
```

## Licence map (patterns studied, native implementation only)

No code was copied from any of these; they informed the shape
(engine seams, gallery/asset/queue patterns). Licence notes are for
the engines/tools themselves -- we invoke local binaries, we do not
bundle or link their code.

| Project | Licence | Pattern taken |
|---|---|---|
| CMU Flite (festival-lite) | BSD-style (BSD-3-Clause-Modification / MIT-Festival mix per packaging) | Small local TTS engine behind a filter/CLI seam; voice list |
| eSpeak NG | GPL-3.0-or-later | Multilingual engine seam; invoked as a user-installed binary only, never bundled |
| Piper | Engine originally MIT (archived rhasspy/piper); maintained OHF-Voice/piper1-gpl is GPL-3.0-or-later; each voice model has its own licence | Binary + model-file seam; user supplies both, we bundle neither |
| FFmpeg / libass | LGPL/GPL depending on build flags (system build here is GPL-enabled) | Engine for codecs, drawtext, ASS burn-in; invoked as a subprocess |
| Shotcut / Kdenlive (MLT) | GPL-3.0 / GPL-2.0-or-later | Timeline/preset/export-queue concepts only |
| Remotion | Source-available, licence-gated | Not used; remains behind Ali's licence decision |
| OpenTimelineIO | Apache-2.0 | Timeline-as-data interchange idea; our project model is original |

## Evidence

`tests-live/wave11-studio/run.sh` renders the proof end to end and
writes `evidence/wave11-studio/`: the burned-caption MP4 with real
flite speech, ffprobe output, frame extracts + native frame-diff
checks, render reports, progress samples captured by a polling
thread, gallery JSON + 10 native previews, TTS status, asset index.

## Unproven / limits

- Piper and espeak-ng paths are implemented and unit-tested for
  validation/refusal, but no Piper/espeak binary exists on this
  machine, so only flite speech is live-proven. First run on Ali's
  machine with Piper/espeak-ng installed is the proof for those.
- Flite voices are English-only and robotic; Persian narration needs
  espeak-ng (fa voice) or a Piper fa voice on Ali's machine.
- Sourced music/effects tracks and external subtitle files are still
  refused by the renderer (never silently dropped); native mixing
  (`PcmAudio::mix_in` with ducking) is ready for that wiring.
- Dissolve/slide transitions still fall back to fade in the segment
  renderer.
- HTTP routes are specified, not wired (ownership boundary); the
  queue worker and project persistence are integration-lane work.
- Windows: font paths include Arial fallbacks and TTS seams are
  env-based, but no render has run on real Windows yet.
