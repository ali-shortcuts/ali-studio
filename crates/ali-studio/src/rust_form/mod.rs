//! Rust-form conversions of blocked Skills, merged into Ali Studio.
//!
//! ORIGINAL work, rebuilt as Rust state machines from ONLY the
//! high-level workflow summaries in the per-tool `INSTALL-REPORT.md`
//! files (plus the conversion shape in the parent task). No repo
//! content was executed, imported, sourced, or copied verbatim; no
//! SKILL.md text is reproduced here. These are re-expressions of each
//! workflow's *shape* in Rust — NOT ports of any tool's code.
//!
//! Layout: each state machine lives in its own module under
//! `rust_form/` (the same shape as Agent M's `tools/` module).
//! Shared types live here, in this file, so they are defined once.
//!
//! Round 1 (Agent P, merged by Agent R, 2026-12-02): `shorts`,
//! `transcript_edit`, `talking_head`.
//! Round 2 (Agents Q + per-tool, merged by Agent S, 2026-12-02):
//! `take_one`, `herk_edit`, `motion_skills`, `promo_film`,
//! `resolve_adapter`, `uncut`, `declarative_edit`.
//! Round 3 (per-tool agents, merged by Agent T, 2026-12-02):
//! `motion_design` (LottieFiles motion-design skill: brief -> plan
//! -> Lane A scene -> frame check), `yap` (yap-studio talking-head
//! shape), `whisper_cpp` (whisper.cpp subprocess transcribe driver,
//! draft timing), `vawe` (vawe HTML-to-MP4 Lane A driver),
//! `frame_motion` (frame-motion deterministic render shape),
//! `remotion` (Remotion Lane B adapter, licence-gated).
//! Round 8 (per-tool agents, merged by Agent AA, 2026-12-02):
//! `lottie_author` (diffusionstudio/lottie: Lottie JSON authoring ->
//! Lane A light-build render plan + zip export), `stickman`
//! (stickman-video-director: 18 styles, 3-second hook, 20 s sample
//! gate, Model Engine prompts), `musetalk` (MuseTalk lip-sync shape,
//! consent hard gate, Lane D model-inference lane, inference refused),
//! `eyes` (claude-eyes video indexer: pick_cuts, search, DNA),
//! `whisperx` (WhisperX word-timestamp + diarization shape; fa word
//! timings refused NotMeasured, `--no_align` rough fallback).
//!
//! Round 9 (per-tool agents, merged by Agent AB, 2026-12-02):
//! `hyperframes` (heygen-com/hyperframes, Apache-2.0: HTML composition
//! + seek adapters + lint + frame.md tokens, Lane A plan only),
//! `shotcut` (Shotcut, GPL-3.0 — original re-expression only: edit
//! verbs, filter catalog, keyframes, CMX3600 EDL), `kdenlive`
//! (Kdenlive, GPL-3.0 — original re-expression only: bin, proxies,
//! multitrack timeline, 3-point edit, SRT from caller transcript),
//! `motion` (motiondivision/motion MIT core: paused timeline, springs
//! time-integrated at 240 Hz, seek contract; Motion+ refused),
//! `lottie_player` (airbnb/lottie-web, MIT: seekable player, light
//! build only — the full build has 1 eval(, the light build 0),
//! `threejs` (CloudAI-X/threejs-skills, MIT: 13 skills as data,
//! seekable scene spec, vendored three@0.186, plan only).
//!
//! Round 10 (per-tool agents, merged by Agent AC, 2026-12-02):
//! `olive` (Olive, GPL-3.0 — original re-expression only: razor /
//! ripple / slide / slip timeline + node graph + export plan),
//! `natron` (Natron, GPL-2.0 — original re-expression only: node
//! graph with Kahn topo order, keyframe curves, render plan as
//! data), `blender_vse` (Blender VSE, GPL-3.0 — original
//! re-expression only: strips, soft/hard cut, effect strips
//! routed, proxy plan, render plan), `obs` (OBS Studio, GPL-2.0 —
//! original re-expression only: scenes / sources / filters,
//! recording plan as ffmpeg argv, streaming refused), `openshot`
//! (OpenShot, GPL-3.0 — original re-expression only:
//! frame-accurate timeline, Bezier keyframes, effect catalog with
//! ffmpeg filter strings, titles, SRT), `flowblade` (Flowblade,
//! GPL-3.0 — original re-expression only: insert editing,
//! 21-track limit, compositors, 19 blend modes, batch queue),
//! `pitivi` (Pitivi, LGPL-2.1 — original re-expression only: GES
//! timeline shape, magnetic snap, Ken Burns, titler, audio
//! curves). All seven are workflow shapes only — no GPL/AGPL
//! code, docs, or presets are vendored; the modules are
//! from-scratch re-expressions of each command shape.
//!
//! Round 11 (per-tool agents, merged by Agent AD, 2026-12-02):
//! `manim` (Manim Community Edition, MIT: Scene -> construct ->
//! play/wait -> review -> Lane A render plan; Tex/MathTex and
//! 3D/OpenGL refused), `animejs` (Anime.js v5, MIT: 31 easings,
//! tweens, stagger, timeline, all pure functions of frame; the
//! module lives under `animejs` so it cannot clash with the GSAP
//! module), `rive` (rive-app/rive-runtime, MIT: artboard + state
//! machine frozen into an ahead-of-time input schedule; live
//! inputs, `.riv` decoding and GPU render refused), `kokoro`
//! (hexgrad/kokoro, Apache-2.0 code + weights: 54 voices as data,
//! text -> chunks -> plan; `fa` refused as Input, `synthesize()`
//! always Unsupported — the ~325 MB weights were NOT downloaded),
//! `openvideogen` (ParisNeo/OpenVideoGen, Apache-2.0 code: video
//! GENERATION, out of scope — only the job-queue shape merged as a
//! CLI plan, NO MCP tool, `generate()` stays Unsupported, weights
//! licences Unverified by construction), `diffusion_editor`
//! (diffusionstudio/editor, MPL-2.0 — the actual repo is
//! diffusionstudio/editor, NOT diffusion-studio which 404s: JSX
//! stage/scene/element model, 18 tools routed 7 to Ali Studio,
//! export plan with container-codec swap rules; transcribe /
//! generate refused). All six are workflow shapes only — no
//! original code is vendored; the modules are from-scratch
//! re-expressions of each workflow's shape.
//!
//! DEDUP (Agent R merge) — what was dropped from Agent P's work dir:
//! * P's `ErrorKind` / `RustFormError` — dropped. Errors are the
//!   crate's single `driver_common::DriverError` (7 MCP kinds), so
//!   `Result<T>` here is an alias for `Result<T, DriverError>`.
//! * P's `ExportPreset` — dropped. Export presets are the crate's
//!   single `tools::export::Preset` (`lookup_preset` in
//!   `tools::export`); reels 90 s / shorts 180 s / tiktok 600 s.
//! * P's `TranscriptSegment` / `VerticalCrop` / `vertical_crop_plan`
//!   — moved here, defined once, shared by all three modules.
//!
//! DEDUP (Agent T merge) — what was dropped from the round-3 work dirs:
//! * motion-design's `MotionError` (7 kinds, incl. `Cancelled(String)`)
//!   — dropped; `DriverError` is used (`Cancelled` is a unit variant,
//!   so a cancelled message is not preserved — the policy is explicit).
//! * motion-design's `SceneSpec` and frame-motion's `SceneSpec` —
//!   merged into the ONE shared `SceneSpec` here. The shared type
//!   gained optional fields so both shapes fit: `width`/`height`
//!   (motion-design size + frame-motion preset size), `html_path`
//!   (frame-motion seek(t) page), `transform_only_primary` /
//!   `reduced_motion_alternative` / `animated_elements`
//!   (motion-design quality limits). The shared `validate()` is the
//!   Lane A core; each module adds its own checks on top
//!   (`motion_design::scene::validate_motion_scene`,
//!   `frame_motion::RenderPlan::new` checks `html_path`).
//! * yap's `ErrorKind` / `RustFormError` / `TimeRangeMs` / `Word` —
//!   dropped; `DriverError` and the shared `TimeRangeMs` / `Word`
//!   are used. The shared `Word` gained `is_filler` / `is_restart`
//!   (serde defaults, false) for the yap story cut. yap's own
//!   `PaidService` (ElevenLabs/WaveSpeed/Pexels/Anthropic/OpenAi)
//!   — dropped; the shared `PaidService` (`from_name`, `refuse`) is
//!   used. yap's `deliver()` failure (verify checks failed) is
//!   `DriverError::Input` with the failed check names in the
//!   message — there is no "failed check" MCP kind, and the names
//!   are also in `YapProject.checks` for the caller to read.
//! * whisper-cpp's `ErrorKind` / `WhisperCppError` and its `Word` —
//!   dropped; `DriverError` and the shared `Word` are used. Its
//!   `TranscriptSegment` is renamed `WhisperSegment`: it is a
//!   genuinely different shape (per-token words + a `timing:
//!   "word"|"rough"` flag) from the shared `TranscriptSegment`.
//! * vawe's `VaweError` — dropped; `DriverError` is used.
//! * frame-motion's `ErrorKind` / `FrameMotionError` / `ReviewGate` /
//!   `SceneSpec` — dropped; `DriverError`, the shared `ReviewGate`
//!   (bar 8, max 3 rounds, 7 axes) and the shared `SceneSpec` are
//!   used. `RenderPlan` gained the `preset` field the old local
//!   `SceneSpec` carried.
//! * Remotion's `LaneBError` (incl. `RendererError`, which maps to
//!   `DriverError::FfmpegError` with a `renderer_error:` prefix, the
//!   same pattern `driver_common` uses) — dropped; `DriverError`
//!   is used.
//!
//! DEDUP (Agent S merge) — what was dropped from the round-2 work dirs:
//! * Q's `paid::ToolError` (incl. the never-constructed `ToolFailed`
//!   variant) — dropped. All errors are `DriverError`; `PaidService`,
//!   `AxisScore` and `ReviewGate` moved here, defined once.
//! * Q's `paid::TimeRangeMs` — moved here, defined once.
//! * Q's `herk_edit::ExportPreset` — dropped; herk export uses
//!   `tools::export::lookup_preset` like `shorts` does.
//! * `motion_skills::SceneSpec` and Mort1d `SceneSpec` — merged into
//!   ONE shared `SceneSpec` here (start/end + fps + the Lane A
//!   contract). Both shapes are covered: `new(name, duration_ms,
//!   fps)` for a scene starting at 0, `from_range(...)` otherwise.
//! * Mort1d's `ErrorKind` / `RustFormError` and its own `ReviewGate`
//!   — dropped; `DriverError` and the shared `ReviewGate` are used.
//! * The davinci adapter's `ErrorKind` / `AdapterError` and its whole
//!   Timeline v0.2 mirror (`RationalTime`, `TimeRange`, `Clip`,
//!   `TimelineItem`, `Track`, `TrackKind`, `Marker`, `Timeline`) —
//!   dropped; the crate's real Timeline v0.2 types in `lib.rs` are
//!   used instead (the adapter never depended on them until merge).
//! * Uncut's `UncutError` (incl. `Locked`, which maps to MCP kind
//!   "input") and its own `Word` — dropped; `DriverError` and the
//!   shared `Word` (moved here from `talking_head`) are used. A locked
//!   cut is refused as `DriverError::Input` with a "locked: ..."
//!   message, so the kind is preserved and the policy is explicit.
//! * `talking_head::Word` — moved here, defined once; `talking_head`
//!   re-exports it, so the CLI (`read_words`) is unchanged.
//!
//! Honest limits, carried over from Agents P and Q:
//! * `shorts.rs` is the GENERIC shorts shape only — it must NOT be
//!   described as a port of claude-shorts' workflow (that repo was
//!   blocked before any workflow summary could be made).
//! * `herk_edit.rs` is based ONLY on the inventory summary (row 26 of
//!   `INVENTORY-33.md`) + the task brief — its per-tool report was not
//!   present when Agent Q wrote it. (A full herk per-tool report was
//!   delivered later; the module does not claim to cover its 15 skills
//!   or 406 style cards — only the 4-step shape named in the brief.)
//! * transcribe is `Unsupported` in all modules (no Whisper/WhisperX
//!   engine or weights); HyperFrames render is `Unsupported` (motion
//!   install blocked, Agent F); face-track, colour grading, grading /
//!   Fusion / Fairlight, and natural-pause cutting are `Unsupported`.
//! * Paid services are refused, never called (`PaidService::refuse`).
//! * No real media is processed by the state-machine modules: inputs
//!   are caller-supplied transcript/word data (JSON), outputs are plans
//!   (export / EDL / render plans) for Ali Studio's existing tools.
//!   The subprocess drivers DO run real tools: `declarative_edit`
//!   (ffmpeg), `vawe` (headless Chrome + ffmpeg), `frame_motion`
//!   (renders through `vawe` when `--render-out` is given) and
//!   `whisper_cpp` (ffmpeg + whisper-cli, only when the binary and a
//!   model file exist — neither is downloaded here).
//! * Round 3 limits: `transcribe-cpp` timing is DRAFT — word timings
//!   are the decoder's own token timestamps, flagged `timing:
//!   "rough"` when a token has none, and Persian (fa) word timing is
//!   UNPROVEN until a real Persian clip is hand-checked; no model
//!   weights are downloaded by Ali Studio. `remotion-render` is
//!   Lane B, gated on the owner's declared licence eligibility, and
//!   refuses `MissingTool` while Remotion is not installed — no real
//!   Remotion render has run here. `vawe-render` / `frame-motion`
//!   audio is refused `Unsupported` (no offline mix driver).
//!
//! DEDUP (Agent Z merge, round 7) — what was dropped from the round-7
//! work dirs:
//! * concat's `ErrorKind` / `RustFormError` and picasso-suite's
//!   `PicassoError` (+ its `input` / `unsupported` / `not_measured`
//!   helpers) and autosubs' `Error` (+ its `mcp_kind` helper) —
//!   dropped; `DriverError` is used. concat's review 3rd-fail
//!   `Cancelled` carries no message (`DriverError::Cancelled` is a
//!   unit variant, motion-design precedent).
//! * concat's local `Word` — dropped; the shared `Word` is used
//!   (its constructor takes start/end first: `Word::new(0, 400, "x")`).
//!   autosubs' seconds-based `Word` / `Segment` (f64 `start_s` /
//!   `end_s`) stay module-local: a genuinely different shape from the
//!   shared millisecond `Word` (pireel `TranscriptSegment` precedent).
//! * concat's `Track` / `TrackKind` / `Clip` / `TransitionKind` and
//!   picasso's millisecond `Timeline` / `Clip` / `Track` / `TrackKind`
//!   stay module-local: millisecond command-model types, genuinely
//!   different from the crate's Timeline v0.2 types in `lib.rs`
//!   (RationalTime / PathBuf) — opentake precedent (round 6).
//!   `CaptionLine` is unique to concat (no shared one exists).
//! * autosubs' `ModelInfo` holds `&'static str` and cannot be
//!   deserialized from JSON, so the wrapper reports an owned
//!   `ModelSummary` instead; the model table itself is untouched.
//!
//! DEDUP (Agent AA merge, round 8) — what was dropped from the round-8
//! work dirs:
//! * lottie-author's `ErrorKind` (7 kinds) + `LottieError` struct,
//!   stickman's `StickmanError` (+ its `TimeRangeMs` / `Word`),
//!   musetalk's `MuseTalkError`, eyes' `ErrorKind` / `EyesError` (+ its
//!   `Word` / `TimeRangeMs`), whisperx's bare `ErrorKind` (returned
//!   without messages) — all dropped; `DriverError` is used, with a
//!   message at every failure site. `Cancelled` messages are lost
//!   (`DriverError::Cancelled` is a unit variant, motion-design
//!   precedent). Eyes' point-containment `contains(t)` maps onto the
//!   shared `contains_ms(t)`; the shared `TimeRangeMs::new` requires
//!   end > start (Eyes' own allowed end == start, but no call site
//!   relied on an empty range).
//! * musetalk's `ExportPreset` — dropped; the musetalk render/export
//!   plans carry the crate's single `tools::export::Preset`
//!   (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s).
//! * lottie's `SceneSpec` (project/scene/lottie_path/images/fonts)
//!   stays module-local: the Lottie project/scene/asset contract,
//!   genuinely different from the shared Lane A `SceneSpec`.
//! * whisperx's `Word` / `Segment` stay module-local: word timings are
//!   `Option` (untimed words carry `timing: "rough"`) and words carry
//!   an optional speaker label — a genuinely different shape from the
//!   shared millisecond `Word` (whisper-cpp `WhisperSegment`
//!   precedent, round 3). The `verified` flag on `LocalAlignModel`
//!   is the caller's attestation of a real test on real speech; Ali
//!   Studio never sets it itself — the wrapper demo uses `--no_align`
//!   (rough timing) and the verified path is covered only by unit
//!   tests as code-path tests, never as evidence of a real model run.
//! * autosubs' seconds-based `Word` / `Segment` precedent applies to
//!   whisperx's `Word` / `Segment` (kept local for the same reason).
//!
//! DEDUP (Agent AB merge, round 9) — what was dropped from the round-9
//! work dirs:
//! * hyperframes' `ErrorKind` (7 kinds) + `HyperframesError` struct,
//!   shotcut's `ShotcutErrorKind` / `ShotcutError` block, kdenlive's
//!   `KdenliveError` / `KdenliveErrorKind`, motion's `MotionError`
//!   struct + `ErrorKind` enum, lottie-web's `LottieError` enum
//!   (Input / Unsupported / NotMeasured), threejs' `ThreeError` struct — all dropped;
//!   `DriverError` is used, with a message at every failure site.
//!   `Cancelled` messages are lost (`DriverError::Cancelled` is a
//!   unit variant, motion-design precedent). Every module's local
//!   `Result` alias was dropped for the crate's `rust_form::Result`.
//! * The four local `ReviewGate` structs (kdenlive `project.rs`,
//!   motion `job.rs`, lottie-web `job.rs`, threejs `lib.rs`) —
//!   dropped for the crate's shared `rust_form::ReviewGate` (bar 8,
//!   max 3 rounds). Each module's observable semantics were preserved
//!   on top of the shared gate and are documented in the module code:
//!   kdenlive — an already-passed project stays passed, a call after
//!   3 failed rounds is `Cancelled`; motion — a passing score rescues
//!   the job even after 3 failed rounds, the 3rd failed round is
//!   `Cancelled`; lottie-web — a pass consumes no round, the 3rd
//!   failed round is `Unsupported` (new `review_round()` helper on
//!   `LottieJob`); threejs — the 3rd failed round itself is the
//!   cancelling error (`Input`, as the work dir's gate did). A score
//!   of 0 is recorded as axis 1 in all four (still below bar 8, so
//!   pass/fail is unchanged — the shared gate scores axes 1..=10).
//! * Shotcut's `Project` gained a `gate: ReviewGate` field, synced to
//!   its existing public `review_rounds` field. Kdenlive's frame
//!   helpers `frame_ms` / `snap_to_frame` moved to the kdenlive
//!   wrapper `mod.rs` (the timeline uses them); the work dir's
//!   `lib.rs` copies were dropped.
//! * Kept module-local (genuinely different shapes, not duplicates):
//!   shotcut's + kdenlive's `KeyframeTrack` (millisecond command-model
//!   keyframes vs Kdenlive effect keyframes), motion's `SceneSpec`
//!   (validates JS source text — not the shared Lane A `SceneSpec`),
//!   lottie-web's `LottieDoc` / `Player` / `RenderPlan` / `FrameCheck`
//!   (the player shape; `lottie_author` is the authoring shape),
//!   threejs' `ThreeScene` / `FrameCheck` (scene spec + renderer.info
//!   counters) and its `KeyframeTrack` (per-property keyframes with
//!   `Interpolation`), shotcut's `Ms` / `Playlist` / `Timeline` /
//!   `Track` / `TransitionKind` millisecond command-model types,
//!   kdenlive's `Timeline` / `Track` / `Clip` / `ProxyPlan` /
//!   `RenderJob` / `RenderPlan` / `Effect` / `SubtitleTrack`.
//!   Motion's `SceneSpec::new` still returns `Result<SceneSpec,
//!   String>` and `controls` / `timeline` / `ease` keep their
//!   `Result<..., String>` signatures (plain messages — the wrapper
//!   maps them to `DriverError::Input`).
//! * `LOTTIE_WEB_VERSION` + `LIGHT_BUILDS` are re-exported from the
//!   lottie_player wrapper; `PRODUCT_NAME` is not (the crate owns it
//!   once). Threejs' `VENDOR_PATH` / `THREE_VERSION` / `CHROME_FLAGS`
//!   are re-exported from the threejs wrapper.
//!
//! DEDUP (Agent AD merge, round 11) — what was dropped from the
//! round-11 work dirs:
//! * manim's `ManimError`, animejs' `AnimeError`, rive's `RiveError`,
//!   kokoro's `KokoroError`, openvideogen's `Error` struct (+ its
//!   `ErrorKind`, which carried a `NotFound` kind the crate's
//!   `DriverError` does not have — an unknown model is an `Input`
//!   error here, the message still names the model) — all dropped;
//!   `DriverError` is used, with a message at every failure site.
//!   Every module's local `Result` alias was dropped for the crate's
//!   `rust_form::Result`.
//! * manim's and rive's local `ReviewGate` structs (single-score
//!   rounds) — dropped for the crate's shared `rust_form::ReviewGate`
//!   (bar 8, max 3 rounds). Each module's observable semantics were
//!   preserved on top of the shared gate and are documented in the
//!   module code: manim — a score of 0 is recorded as axis 1
//!   (round-9 precedent) and the 3rd failed round is `Cancelled`;
//!   rive — same, and a 4th round is `Cancelled` (the shared gate
//!   refuses a 4th round as `Unsupported`, mapped back to
//!   `Cancelled`).
//! * rive's local `TimeRangeMs` — dropped; the shared
//!   `TimeRangeMs` is used (rive's own allowed end == start, but no
//!   call site relied on an empty range).
//! * diffusion-editor's `Outcome` is KEPT as the module's own
//!   operation outcome (a tri-state return value, not an error
//!   type) — but everywhere it was used as an *error* type
//!   (`Result<T, Outcome>`) it is now `DriverError`, converted at
//!   the wrapper boundary by `outcome_to_result`.
//! * Kept module-local (genuinely different shapes, not duplicates):
//!   manim's `Fps` (1..=240) / `Ms`, rive's `Fps` (1..=120),
//!   animejs' `SceneSpec` (width/height/fps-as-f64/frames/
//!   anime_bundle/assets) and its `FrameValue`, rive's `SceneSpec`
//!   (artboard/state-machine/range/schedule), kokoro's `Voice` /
//!   `LangCode` / `SAMPLE_RATE_HZ` / `LOUDNESS_LUFS`, openvideogen's
//!   `Job` / `JobState` / `ModelEntry` / `WeightsLicence` /
//!   `GenParams`, diffusion-editor's `Outcome` / `DsProject` /
//!   `Scene` / `Element` / `Sequence` / `ExportPlan` / `Route`.
//!
//! DEDUP (Agent AE merge, round 12) — what was dropped from the
//! round-12 work dir:
//! * opencut's `OcError` / `OcErrorKind` (incl. its `input` /
//!   `unsupported` / `not_measured` / `cancelled` constructors) and
//!   its local `Result` alias — dropped; the crate's single
//!   `driver_common::DriverError` is used, via the crate's
//!   `rust_form::Result` alias. `Cancelled` messages are lost
//!   (`DriverError::Cancelled` is a unit variant, motion-design
//!   precedent).
//! * opencut's local `ExportPreset` — dropped; the export plans
//!   carry the crate's single `tools::export::Preset`
//!   (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s).
//!   Kind change, documented in `opencut/export.rs`: the work dir's
//!   unknown-preset error was `Input`; `lookup_preset` refuses an
//!   unknown preset as `Unsupported`.
//! * opencut's local review constants / inline review gate —
//!   dropped for the crate's shared `rust_form::ReviewGate` (bar 8,
//!   max 3 rounds). Observable semantics preserved on top of the
//!   shared gate (documented in `opencut/project.rs`): a score of 0
//!   is recorded as axis 1 (round-9 precedent), the 3rd failed
//!   round is `Cancelled`, and a 4th review call is `Cancelled`.
//! * Kept module-local (genuinely different shapes, not duplicates):
//!   opencut's millisecond command-model `Timeline` / `Track` /
//!   `Clip` / `TextOverlay` / `TransitionKind`, its `Plugin` /
//!   `PluginRegistry` / `Capability` / `Route` (plugin declarations
//!   as data), and its `ExportPlan` (ffmpeg command as data) —
//!   opentake precedent (round 6) for the timeline types.
//!
//! DEDUP (Agent AC merge, round 10) — what was dropped from the
//! round-10 work dirs:
//! * olive's `OliveError` (+ its `input` / `unsupported` /
//!   `not_measured` constructors), natron's `NatronError`,
//!   blender-vse's `VseError` / `VseErrorKind`, obs' `ObsError` /
//!   `ObsResult`, openshot's `OpenShotError` / `ErrorKind`,
//!   flowblade's `FlowError` (mirrors `DriverError` 1:1) + its
//!   `Result` alias, pitivi's `PitiviError` / `PitiviErrorKind` —
//!   all dropped; `DriverError` is used, with a message at every
//!   failure site. `Cancelled` messages are lost
//!   (`DriverError::Cancelled` is a unit variant, motion-design
//!   precedent). Every module's local `Result` alias was dropped
//!   for the crate's `rust_form::Result`.
//! * olive's, natron's, blender-vse's, openshot's and pitivi's
//!   local `ReviewGate` structs — dropped for the crate's shared
//!   `rust_form::ReviewGate` (bar 8, max 3 rounds). Each module's
//!   observable semantics were preserved on top of the shared gate
//!   and are documented in the module code: olive / natron /
//!   blender-vse / pitivi — a score of 0 is recorded as axis 1
//!   (round-9 precedent) and the 3rd failed round is `Cancelled`
//!   (the shared gate refuses a 4th round as `Unsupported`, mapped
//!   back to `Cancelled`); openshot — same, and the 4th round is
//!   `Cancelled` as its work dir's gate did. Flowblade's gate is
//!   inline state on the project (`review_rounds` counter, 3rd
//!   failure -> `Cancelled`) — kept as-is, since the shared gate
//!   records multi-axis rounds and Flowblade's gate is a single
//!   score.
//! * olive's local `TimeRangeMs` — dropped; the shared
//!   `TimeRangeMs` is used (point-containment `contains(at_ms)`
//!   maps onto the shared `contains_ms(at_ms)`, eyes precedent).
//!   openshot's local `Preset` enum — dropped; the export plans
//!   carry the crate's single `tools::export::Preset`
//!   (`lookup_preset`; reels 90 s / shorts 180 s / tiktok 600 s).
//! * Natron's `Frame` (`u32`) / `Fps` and blender-vse's `Frame`
//!   (`i64`) / `frame_to_ms` / `ms_to_frame` / `validate_fps`
//!   moved to the wrapper `mod.rs` of each module (the work dir's
//!   `lib.rs` copies were dropped). OBS's `SceneCollection` stays
//!   module-local and distinct from Timeline v0.2 (no `Scene` /
//!   `Source` / `Transform` struct exists at the crate root).
//! * Kept module-local (genuinely different shapes, not
//!   duplicates): olive's `Timeline` / `Track` / `Clip` /
//!   `NodeGraph` (razor/ripple/slide/slip + node-graph shape),
//!   natron's `NodeGraph` / `KeyframeCurve` / `RenderPlan`,
//!   blender-vse's `Sequencer` / `Strip` / `StripKind` /
//!   `EffectKind` / `ProxyPlan` / `RenderPlan`, obs'
//!   `SceneCollection` / `Scene` / `Source` / `SourceKind` /
//!   `Transform` / `FilterChain` / `OutputSettings` /
//!   `RecordingPlan` / `StreamPlan` / `ObsSession`, openshot's
//!   millisecond command-model `Timeline` / `Track` / `Clip` /
//!   `Transition` / `TransitionKind`, `KeyframeTrack`, `Effect` /
//!   `EffectKind`, `Title` / `SubtitleLine` / `EdlEvent` /
//!   `ExportPlan`, flowblade's `Ms` / `Clip` / `PlacedClip` /
//!   `Track` / `Timeline` / `PlaceMethod` / `Compositor` /
//!   `CompositorKind` / `BlendMode` / `Keyframe` /
//!   `KeyframedParam` / `Wipe` / `FilterSpec` / `AppliedFilter` /
//!   `RangeLogEntry` / `BatchItem` / `RenderPlan`, pitivi's
//!   `PitiviTimeline` / `Layer` / `Clip` / `Transition` /
//!   `TitleClip` / `AudioCurve` / `KeyframeCurve`, `Effect`,
//!   `RenderPreset` / `RenderPlan` / `RenderStep` — all
//!   millisecond command-model types, genuinely different from
//!   the crate's Timeline v0.2 types in `lib.rs` (RationalTime /
//!   PathBuf), opentake precedent (round 6).

pub mod autoclip;
pub mod autosubs;
pub mod animejs;
pub mod baocut;
pub mod blender_vse;
pub mod concat;
pub mod declarative_edit;
pub mod diffusion_editor;
pub mod explainroo;
pub mod eyes;
pub mod faster_whisper;
pub mod firered;
pub mod flowblade;
pub mod frame_motion;
pub mod gsap;
pub mod herk_edit;
pub mod html_animation;
pub mod hyperframes;
pub mod hypit;
pub mod kdenlive;
pub mod kinetograph;
pub mod kokoro;
pub mod lossless_cut;
pub mod lottie_author;
pub mod lottie_player;
pub mod makemyclip;
pub mod manim;
pub mod motion;
pub mod motion_canvas;
pub mod motion_design;
pub mod motion_skills;
pub mod motlab;
pub mod musetalk;
pub mod natron;
pub mod obs;
pub mod olive;
pub mod openchatcut;
pub mod opencut;
pub mod openmontage;
pub mod openmotion;
pub mod openshot;
pub mod opentake;
pub mod openvideogen;
pub mod oxframe;
pub mod picasso;
pub mod pireel;
pub mod pitivi;
pub mod promo_film;
pub mod remotion;
pub mod resolve_adapter;
pub mod ripclips;
pub mod rive;
pub mod shorts;
pub mod shotcut;
pub mod stickman;
pub mod take_one;
pub mod talking_head;
pub mod threejs;
pub mod thumbforge;
pub mod transcript_edit;
pub mod uncut;
pub mod vawe;
pub mod vedit;
pub mod whisper_cpp;
pub mod whisperx;
pub mod yap;
pub mod vsdc;

use crate::driver_common::DriverError;

/// One-arg result alias, as in Agent P's work dir: every state-machine
/// transition returns `Result<T, DriverError>`.
pub type Result<T> = std::result::Result<T, DriverError>;

/// A transcript segment supplied by the CALLER (from an SRT file, or
/// from WhisperX once it exists). Ali Studio never invents one: there
/// is no constructor here that creates words from audio.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// Milliseconds of detected speech inside the segment (VAD), if known.
    #[serde(default)]
    pub speech_ms: Option<u64>,
}

impl TranscriptSegment {
    pub fn new(start_ms: u64, end_ms: u64, text: impl Into<String>) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "segment end ({end_ms}) must be after start ({start_ms})"
            )));
        }
        Ok(Self {
            start_ms,
            end_ms,
            text: text.into(),
            speech_ms: None,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }

    /// Speech density 0.0..=1.0, or None when no VAD measurement exists.
    pub fn speech_ratio(&self) -> Option<f64> {
        self.speech_ms
            .map(|s| (s as f64 / self.duration_ms() as f64).clamp(0.0, 1.0))
    }
}

/// One word with its time — the cut source. Supplied by the caller
/// (from an SRT/WhisperX transcript once one exists); never invented.
/// Moved here from `talking_head` (Agent S dedup); `talking_head`,
/// `herk_edit` and `uncut` all use this one type.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Word {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// True for filler words ("um", "uh", ...) — used by the yap
    /// story cut. False unless the caller marks it.
    #[serde(default)]
    pub is_filler: bool,
    /// True when this word restarts the previous phrase — used by
    /// the yap story cut. False unless the caller marks it.
    #[serde(default)]
    pub is_restart: bool,
    /// True when this word repeats the previous word/sentence — used
    /// by the firered rough cut. False unless the caller marks it.
    /// Added in round 6 (Agent X).
    #[serde(default)]
    pub is_repeat: bool,
}

impl Word {
    pub fn new(start_ms: u64, end_ms: u64, text: impl Into<String>) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "word end ({end_ms}) must be after start ({start_ms})"
            )));
        }
        Ok(Self {
            start_ms,
            end_ms,
            text: text.into(),
            is_filler: false,
            is_restart: false,
            is_repeat: false,
        })
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }
}

/// A time range in milliseconds, validated (start < end).
/// Moved here from Q's `paid::TimeRangeMs` (Agent S dedup).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TimeRangeMs {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl TimeRangeMs {
    pub fn new(start_ms: u64, end_ms: u64) -> Result<Self> {
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "time range {start_ms}..{end_ms} ms is empty or reversed"
            )));
        }
        Ok(Self { start_ms, end_ms })
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }

    /// True when the two ranges share any millisecond. Moved here
    /// from yap's own TimeRangeMs (Agent T dedup).
    pub fn overlaps(&self, other: &Self) -> bool {
        self.start_ms < other.end_ms && other.start_ms < self.end_ms
    }

    /// True when `other` lies entirely inside this range. Moved here
    /// from motion-canvas's own TimeRangeMs (Agent U dedup).
    pub fn contains(&self, other: &Self) -> bool {
        self.start_ms <= other.start_ms && other.end_ms <= self.end_ms
    }

    /// True when the millisecond `t` lies inside this range
    /// (inclusive of both ends). Moved here from makemyclip's own
    /// TimeRangeMs (Agent U dedup); its `short()` checks whether a
    /// cut edge falls inside a pause window.
    pub fn contains_ms(&self, t_ms: u64) -> bool {
        t_ms >= self.start_ms && t_ms <= self.end_ms
    }
}

/// A 9:16 vertical crop plan, computed from a source frame. Pure geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct VerticalCrop {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Centre-crop a source frame to 9:16. Returns Input when the source is
/// already narrower than 9:16 (nothing to crop) or has a zero dimension.
pub fn vertical_crop_plan(src_w: u32, src_h: u32) -> Result<VerticalCrop> {
    if src_w == 0 || src_h == 0 {
        return Err(DriverError::Input(
            "source frame has a zero dimension".to_string(),
        ));
    }
    // Target width for a 9:16 crop of the full height.
    let target_w = src_h * 9 / 16;
    if target_w >= src_w {
        return Err(DriverError::Input(
            "source is already 9:16 or narrower; no vertical crop to compute".to_string(),
        ));
    }
    Ok(VerticalCrop {
        x: (src_w - target_w) / 2,
        y: 0,
        width: target_w,
        height: src_h,
    })
}

/// A paid or plan-gated service that Ali Studio must not call
/// without an explicit owner decision + a stated spend cap.
/// Moved here from Q's `paid.rs` (Agent S dedup).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PaidService {
    Higgsfield,
    ElevenLabs,
    Suno,
    MidjourneyVideo,
    CodexGptImage,
    Other(String),
}

impl PaidService {
    pub fn name(&self) -> &str {
        match self {
            PaidService::Higgsfield => "Higgsfield",
            PaidService::ElevenLabs => "ElevenLabs",
            PaidService::Suno => "Suno",
            PaidService::MidjourneyVideo => "Midjourney video",
            PaidService::CodexGptImage => "Codex GPT image",
            PaidService::Other(n) => n.as_str(),
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "higgsfield" | "Higgsfield" => PaidService::Higgsfield,
            "elevenlabs" | "ElevenLabs" => PaidService::ElevenLabs,
            "suno" | "Suno" => PaidService::Suno,
            "midjourney" | "midjourney-video" | "Midjourney video" => PaidService::MidjourneyVideo,
            "codex" | "codex-gpt-image" | "Codex GPT image" => PaidService::CodexGptImage,
            other => PaidService::Other(other.to_string()),
        }
    }

    /// The only thing Ali Studio does with a paid service by default:
    /// refuse it as unsupported, with the reason, before any work.
    pub fn refuse(&self) -> DriverError {
        DriverError::Unsupported(format!(
            "paid service '{}' is unsupported without an explicit owner decision and a stated spend cap; no account, key or call was made",
            self.name()
        ))
    }
}

/// One scored axis of a review gate (1..=10 per axis).
/// Moved here from Q's `paid.rs` (Agent S dedup).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AxisScore {
    pub axis: String,
    /// 1..=10. A value outside that range is rejected at construction.
    pub score: u8,
}

impl AxisScore {
    pub fn new(axis: impl Into<String>, score: u8) -> Result<Self> {
        let axis: String = axis.into();
        if !(1..=10).contains(&score) {
            return Err(DriverError::Input(format!(
                "axis '{axis}' score {score} is outside 1..=10"
            )));
        }
        Ok(Self { axis, score })
    }
}

/// A review gate: every axis must reach the bar, or the gate fails.
/// Never reports a pass that did not happen: `passed()` is computed
/// from the scores, never asserted. Moved here from Q's `paid.rs`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ReviewGate {
    pub bar: u8,
    pub max_rounds: u8,
    #[serde(default)]
    pub rounds_used: u8,
    #[serde(default)]
    pub scores: Vec<AxisScore>,
}

impl Default for ReviewGate {
    /// The standard gate: bar 8/10, max 3 rounds (Agent AC, round 10:
    /// olive's `OliveProject` derives `Default` and builds its gate
    /// this way).
    fn default() -> Self {
        Self::new(8, 3).expect("bar 8, max 3 are valid")
    }
}

impl ReviewGate {
    pub fn new(bar: u8, max_rounds: u8) -> Result<Self> {
        if !(1..=10).contains(&bar) {
            return Err(DriverError::Input(format!(
                "review bar {bar} is outside 1..=10"
            )));
        }
        if max_rounds == 0 {
            return Err(DriverError::Input("max_rounds must be >= 1".into()));
        }
        Ok(Self {
            bar,
            max_rounds,
            rounds_used: 0,
            scores: Vec::new(),
        })
    }

    /// Record one review round. Returns Ok(true) only if every axis
    /// reached the bar in this round.
    pub fn record_round(&mut self, scores: Vec<AxisScore>) -> Result<bool> {
        if scores.is_empty() {
            return Err(DriverError::Input(
                "a review round needs at least one axis".into(),
            ));
        }
        if self.rounds_used >= self.max_rounds {
            return Err(DriverError::Unsupported(format!(
                "review rounds exhausted: {}/{} used; no further round is allowed",
                self.rounds_used, self.max_rounds
            )));
        }
        self.rounds_used += 1;
        let passed = scores.iter().all(|s| s.score >= self.bar);
        self.scores = scores;
        Ok(passed)
    }

    pub fn passed(&self) -> bool {
        !self.scores.is_empty() && self.scores.iter().all(|s| s.score >= self.bar)
    }

    /// Lowest-scored axis, if any scores were recorded.
    pub fn worst(&self) -> Option<(&str, u8)> {
        self.scores
            .iter()
            .min_by_key(|s| s.score)
            .map(|s| (s.axis.as_str(), s.score))
    }
}

fn default_true() -> bool {
    true
}

fn default_fps() -> u32 {
    30
}

/// A seekable HTML scene spec — the contract the motion packs share.
/// `pixels = f(frame)`, `time = frame / fps`: the renderer seeks
/// and screenshots, never plays in real time. Merged here from
/// `motion_skills::SceneSpec` (duration-based) and Mort1d's
/// `SceneSpec` (range-based) — one type covers both (Agent S dedup).
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SceneSpec {
    pub name: String,
    pub start_ms: u64,
    pub end_ms: u64,
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// True when the scene's animation is driven by `seek(t)` (or
    /// `?t=N`) rather than wall-clock time. Wall-clock scenes are
    /// refused: they break deterministic rendering.
    #[serde(default = "default_true")]
    pub seekable: bool,
    /// True when the scene fetches anything at render time (CDN
    /// script, font, image). Render-time fetches are refused.
    #[serde(default)]
    pub fetches_at_render: bool,
    /// Assets are vendored locally (fonts, scripts, images).
    #[serde(default = "default_true")]
    pub assets_vendored: bool,
    /// Scene pixel width, when known (motion-design / frame-motion
    /// scenes). None for timeline-only scenes (motion-skills,
    /// promo-film), which carry no pixels.
    #[serde(default)]
    pub width: Option<u32>,
    /// Scene pixel height, when known. See `width`.
    #[serde(default)]
    pub height: Option<u32>,
    /// Path to the seek(t) HTML page, when the scene is one
    /// (frame-motion / vawe Lane A scenes). None otherwise.
    #[serde(default)]
    pub html_path: Option<String>,
    /// The scene uses only transform + opacity for its primary
    /// motion (motion-design quality rule). Defaults true.
    #[serde(default = "default_true")]
    pub transform_only_primary: bool,
    /// A `prefers-reduced-motion` alternative is provided
    /// (motion-design quality rule). Defaults false.
    #[serde(default)]
    pub reduced_motion_alternative: bool,
    /// Number of animated elements in the scene (motion-design
    /// quality limit: at most 20). Defaults 0.
    #[serde(default)]
    pub animated_elements: u32,
}

impl SceneSpec {
    /// Scene starting at 0 ms (the motion-skills shape).
    pub fn new(name: &str, duration_ms: u64, fps: u32) -> Result<Self> {
        Self::from_range(name, 0, duration_ms, fps)
    }

    /// Scene over an explicit range (the promo-film shape).
    pub fn from_range(name: &str, start_ms: u64, end_ms: u64, fps: u32) -> Result<Self> {
        if name.trim().is_empty() {
            return Err(DriverError::Input("scene name must not be empty".into()));
        }
        if end_ms <= start_ms {
            return Err(DriverError::Input(format!(
                "scene end ({end_ms}) must be after start ({start_ms})"
            )));
        }
        if fps == 0 || fps > 120 {
            return Err(DriverError::Input(format!("fps {fps} is outside 1..=120")));
        }
        Ok(Self {
            name: name.to_string(),
            start_ms,
            end_ms,
            fps,
            seekable: true,
            fetches_at_render: false,
            assets_vendored: true,
            width: None,
            height: None,
            html_path: None,
            transform_only_primary: true,
            reduced_motion_alternative: false,
            animated_elements: 0,
        })
    }

    /// The Lane A contract, checked before any render.
    pub fn validate(&self) -> Result<()> {
        if !self.seekable {
            return Err(DriverError::Unsupported(format!(
                "scene '{}' is wall-clock animated, not seekable; deterministic rendering requires seek(t)",
                self.name
            )));
        }
        if self.fetches_at_render {
            return Err(DriverError::Unsupported(format!(
                "scene '{}' fetches at render time; Lane A forbids render-time network fetches",
                self.name
            )));
        }
        if !self.assets_vendored {
            return Err(DriverError::Input(format!(
                "scene '{}' has non-vendored assets; vendor them locally first",
                self.name
            )));
        }
        if self.end_ms <= self.start_ms {
            return Err(DriverError::Input(format!(
                "scene '{}' end must be after start",
                self.name
            )));
        }
        // Lane A quality limit (motion-canvas / motion-design /
        // explainroo all cap a scene at 20 animated elements, and a
        // scene with known dimensions must have non-zero ones).
        // Added by Agent U when those three local SceneSpecs were
        // merged into this one; no existing module sets > 20 elements
        // or a zero known dimension and expects validate() to pass.
        if self.animated_elements > 20 {
            return Err(DriverError::Input(format!(
                "scene '{}' has {} animated elements (max 20 for a Lane A scene)",
                self.name, self.animated_elements
            )));
        }
        if let (Some(w), Some(h)) = (self.width, self.height) {
            if w == 0 || h == 0 {
                return Err(DriverError::Input(format!(
                    "scene '{}' width and height must be > 0",
                    self.name
                )));
            }
        }
        Ok(())
    }

    pub fn duration_ms(&self) -> u64 {
        self.end_ms - self.start_ms
    }

    /// Frame count for the scene (duration * fps / 1000, rounded).
    pub fn frame_count(&self) -> u64 {
        (self.duration_ms() * u64::from(self.fps) + 500) / 1000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_rejects_inverted_range() {
        assert_eq!(
            TranscriptSegment::new(5000, 1000, "x")
                .unwrap_err()
                .mcp_kind(),
            "input"
        );
    }

    #[test]
    fn segment_speech_ratio_clamps() {
        let mut s = TranscriptSegment::new(0, 1000, "hello").unwrap();
        s.speech_ms = Some(2000);
        assert_eq!(s.speech_ratio(), Some(1.0));
    }

    #[test]
    fn vertical_crop_landscape() {
        let c = vertical_crop_plan(1920, 1080).unwrap();
        assert_eq!(
            c,
            VerticalCrop {
                x: 656,
                y: 0,
                width: 607,
                height: 1080
            }
        );
    }

    #[test]
    fn vertical_crop_already_vertical_is_input_error() {
        assert_eq!(
            vertical_crop_plan(1080, 1920).unwrap_err().mcp_kind(),
            "input"
        );
    }

    #[test]
    fn word_rejects_inverted_range() {
        assert_eq!(Word::new(5000, 1000, "x").unwrap_err().mcp_kind(), "input");
        assert_eq!(Word::new(0, 1000, "x").unwrap().duration_ms(), 1000);
    }

    #[test]
    fn time_range_ms_validation() {
        assert!(TimeRangeMs::new(1000, 2000).is_ok());
        assert!(TimeRangeMs::new(2000, 2000).is_err());
        assert!(TimeRangeMs::new(2000, 1000).is_err());
    }

    #[test]
    fn paid_services_are_refused_not_called() {
        for svc in [
            PaidService::Higgsfield,
            PaidService::ElevenLabs,
            PaidService::Suno,
            PaidService::MidjourneyVideo,
            PaidService::CodexGptImage,
        ] {
            let e = svc.refuse();
            assert_eq!(e.mcp_kind(), "unsupported");
            assert!(e.message().contains(svc.name()));
        }
    }

    #[test]
    fn review_gate_never_reports_a_pass_it_did_not_earn() {
        let mut gate = ReviewGate::new(8, 3).unwrap();
        assert!(!gate.passed());
        let ok = gate
            .record_round(vec![
                AxisScore::new("hook", 9).unwrap(),
                AxisScore::new("readability", 7).unwrap(),
            ])
            .unwrap();
        assert!(!ok);
        assert!(!gate.passed());
        let ok = gate
            .record_round(vec![
                AxisScore::new("hook", 9).unwrap(),
                AxisScore::new("readability", 8).unwrap(),
            ])
            .unwrap();
        assert!(ok);
        assert!(gate.passed());
    }

    #[test]
    fn review_rounds_are_capped() {
        let mut gate = ReviewGate::new(8, 1).unwrap();
        gate.record_round(vec![AxisScore::new("hook", 5).unwrap()])
            .unwrap();
        assert!(gate
            .record_round(vec![AxisScore::new("hook", 9).unwrap()])
            .is_err());
    }

    #[test]
    fn scene_spec_covers_both_shapes() {
        let s = SceneSpec::new("title", 2000, 30).unwrap();
        assert_eq!(s.frame_count(), 60);
        assert_eq!(s.duration_ms(), 2000);
        let r = SceneSpec::from_range("hook", 500, 2500, 30).unwrap();
        assert_eq!(r.duration_ms(), 2000);
        assert!(r.validate().is_ok());
        let mut bad = SceneSpec::new("s", 1000, 30).unwrap();
        bad.seekable = false;
        assert_eq!(bad.validate().unwrap_err().mcp_kind(), "unsupported");
        let mut fetching = SceneSpec::new("s", 1000, 30).unwrap();
        fetching.fetches_at_render = true;
        assert_eq!(fetching.validate().unwrap_err().mcp_kind(), "unsupported");
    }
}

pub mod davinci_resolve;

pub mod avid;

pub mod grease_pencil;

pub mod krita_animation;

pub mod opentoonz;

pub mod synfig;

pub mod pencil2d;

pub mod tupitube;

pub mod wick;

pub mod enve;

pub mod glaxnimate;

pub mod tahoma2d;

pub mod aseprite;

pub mod piskel;

pub mod libresprite;

pub mod pipeline;

pub mod real_render;

pub mod catalog;
