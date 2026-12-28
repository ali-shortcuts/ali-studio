//! Ali Studio CLI — v0.1 merged engine (Agent G).
//!
//! Commands (all go through the `VideoEngine` trait in lib.rs,
//! implemented by the FFmpeg subprocess driver):
//!   ali-studio doctor
//!   ali-studio inspect <file>          (alias: probe)
//!   ali-studio probe <file>
//!   ali-studio cut <in> --from <s> --to <s> --out <file> [--copy]
//!   ali-studio concat <in1> <in2> [in3...] --out <file>
//!   ali-studio verify <file> [--expect <s>] [--tol <s>]
//!   ali-studio render <project.json> --out <file>
//!   ali-studio import-otio <file.otio> [--out <project.json>]
//!   ali-studio scene-detect <file> [--json <scenes.json>]
//!   ali-studio silence-trim <file> --out <file> [--json <result.json>]
//!   ali-studio caption <file> --srt <file.srt> --out <file> [--mode burn|mux] [--transcribe]
//!   ali-studio overlay <file> --text <text> --out <file> [--position bottom-right] [--start <s> --end <s>]
//!   ali-studio loudness <file> [--out <file> | --measure-only] [--target -14] [--tp -1] [--lra 11]
//!   ali-studio export <file> --preset reels|shorts|tiktok --out <file> [--fit pad|crop]
//!   ali-studio shorts <transcript.json> --src-w 1920 --src-h 1080 --preset shorts --take 2 --cues 4
//!   ali-studio transcript-edit <transcript.json> --project NAME --duration-ms 120000 --keep 0,2 --cues 2 [--rendered-ms 20000] [--scene-cuts 0,15000]
//!   ali-studio talking-head <words.json> --takes <takes.json> --src-w 1920 --src-h 1080 --style clean [--approve]
//!   ali-studio take-one <spec.json> [--request-paid elevenlabs]
//!   ali-studio herk-edit <spec.json>
//!   ali-studio motion-skills <spec.json>
//!   ali-studio promo-film <spec.json>
//!   ali-studio resolve-adapter <tool> <action> [--param k=v ...] | resolve-adapter capabilities
//!   ali-studio uncut-edit <spec.json>
//!   ali-studio declarative-edit <spec.json5> [--workdir <dir>] [--timeout <s>]
//!   ali-studio motion-plan <spec.json>
//!   ali-studio yap-studio <spec.json>
//!   ali-studio transcribe-cpp <input> --model <ggml.bin> --lang fa [--binary <whisper-cli>] [--out <out.srt>] [--threads N] [--timeout S]
//!   ali-studio vawe-render --html <scene.html> --out <out.mp4> --duration 2 [--fps 30] [--width 640] [--height 360]
//!   ali-studio frame-motion <spec.json>
//!   ali-studio remotion-render <spec.json> [--eligibility individual]
//!   ali-studio thumbnail <spec.json>
//!   ali-studio explainer-canvas <spec.json>
//!   ali-studio vedit-edit <spec.json>
//!   ali-studio ripclips <spec.json>
//!   ali-studio explainroo <spec.json>
//!   ali-studio makemyclip <spec.json>
//!   ali-studio rank-clips <spec.json>
//!   ali-studio html-anim <spec.json>
//!   ali-studio transcribe-fast <input> --model <model> --lang fa [--python <python>] [--sidecar <transcribe.py>] [--out <out.srt>] [--timeout S]
//!   ali-studio mcp                    (JSON-RPC MCP server on stdio, 149 tools)
//!
//! Rust-form pipelines (Agent P, merged by Agent R): `shorts`,
//! `transcript-edit` and `talking-head` run on caller-supplied
//! transcript/word JSON (no audio is read, no transcript is invented).
//! `shorts` is the GENERIC shorts shape only — NOT a port of
//! claude-shorts' workflow. Transcribe, HyperFrames render, face-track
//! and colour grading are refused as unsupported; `talking-head`
//! refuses to render until `--approve` is passed (approval gate).
//!
//! Rust-form pipelines round 2 (Agent Q + per-tool agents, merged by
//! Agent S): `take-one`, `herk-edit`, `motion-skills`, `promo-film`,
//! `resolve-adapter`, `uncut-edit`, `declarative-edit`. Each runs on
//! a caller-supplied JSON spec; each is a re-expression of the
//! workflow's shape in Rust, NOT a port of the original tool's code.
//! `herk-edit` covers only the 4-step shape from the inventory
//! summary, not the 15 skills / 406 style cards. `resolve-adapter`
//! routes Resolve MCP tool names to Ali Studio ops or refuses them;
//! Resolve itself is never installed or called. `declarative-edit`
//! is the only round-2 command that runs real ffmpeg subprocesses
//! (it renders the JSON5 spec to a real MP4 and verifies it).
//!
//! Rust-form pipelines round 3 (per-tool agents, merged by Agent T):
//! `motion-plan`, `yap-studio`, `transcribe-cpp`, `vawe-render`,
//! `frame-motion`, `remotion-render`. Each is a re-expression of the
//! workflow's shape in Rust, NOT a port of the original tool's code.
//! `transcribe-cpp` runs the real whisper.cpp subprocess when the
//! binary and a model file exist (neither is downloaded here); its
//! timing is DRAFT and Persian word timing is UNPROVEN. `vawe-render`
//! and `frame-motion` (with `render_out`) run real Lane A renders
//! (headless-Chrome screenshots + ffmpeg). `remotion-render` is
//! licence-gated Lane B and returns the plan only — no real Remotion
//! render has run here.
//!
//! Rust-form pipelines round 4 (per-tool agents, merged by Agent U):
//! `thumbnail`, `explainer-canvas`, `vedit-edit`, `ripclips`,
//! `explainroo`, `makemyclip`, `rank-clips`, `html-anim`,
//! `transcribe-fast`. Each is a re-expression of the workflow's
//! shape in Rust, NOT a port of the original tool's code.
//! `transcribe-fast` runs the real faster-whisper sidecar when a
//! local model path exists (never downloaded; a missing model is
//! `MissingTool`); every segment is timing "rough". `rank-clips`
//! scores locally only — its scores are NOT LLM scores. Face-track,
//! voice synthesis and paid services are refused as unsupported.
//!
//! Caption / overlay / loudness / export (Agent L drivers, merged by
//! Agent M): ffmpeg-skill scripts via ALI_STUDIO_FFMPEG_SKILL_DIR
//! (dev default: work/install-ffmpeg-skill/repo). Caption is SRT-only —
//! `--transcribe` is refused as unsupported, never invents dialogue.
//! Overlay is text-only — --image/--video/--chromakey are refused as
//! unsupported. Export presets: reels/shorts/tiktok/youtube/square/portrait/gif/mp3/wav (native ffmpeg).
//!
//! Multi-clip render (Agent I): `render` now handles a project with
//! 2-3+ clips on one video track (cuts each clip, renders gaps as
//! black + silence, concats the segments). Transitions, audio tracks,
//! multiple video tracks and speed != 1.0 are refused with a clear
//! error. OTIO import is a minimal subset (see lib.rs); export is not
//! implemented. `transcribe` is not wired to a CLI command because no
//! transcription engine is installed.
//! Scene-detect / silence-trim (Agent J drivers, merged by Agent K):
//! PySceneDetect + torch-free Silero VAD ONNX + auto-editor, all as
//! subprocesses. Tool paths resolve from ALI_STUDIO_PYTHON /
//! ALI_STUDIO_AUTO_EDITOR / ALI_STUDIO_VAD_SIDECAR /
//! ALI_STUDIO_VAD_MODEL, else the dev-time defaults under work/.
//! The Silero ONNX model is NOT vendored into this crate.
//! Exit codes: 0 ok, 1 usage error, 2 engine/probe/cut/verify failure.

use ali_studio::{
    ffmpeg_skill_dir, report_line,
    rust_form::{
        animejs::AnimejsRequest,
        autoclip::RankClipsRequest,
        autosubs::AutoSubsRequest,
        concat::ConcatProjectRequest,
        declarative_edit::DeclarativeEditRequest,
        diffusion_editor::DiffusionEditorRequest,
        explainroo::ExplainrooRequest,
        eyes::EyesIndexRequest,
        faster_whisper::TranscribeFastRequest,
        firered::StorylineRequest,
        flowblade::FlowbladeRequest,
        frame_motion::FrameMotionRequest,
        gsap::GsapTimelineRequest,
        herk_edit::HerkEditRequest,
        html_animation::HtmlAnimRequest,
        hyperframes::HyperframesRequest,
        kdenlive::KdenliveRequest,
        kokoro::KokoroRequest,
        lottie_player::LottiePlayerRequest,
        baocut::BaoCutRequest,
        blender_vse::BlenderVseRequest,
        hypit::HypitRequest,
        kinetograph::KinetographRequest,
        lossless_cut::LosslessCutRequest,
        lottie_author::LottieAuthorRequest,
        makemyclip::MakeMyClipRequest,
        manim::ManimRequest,
        motlab::MotlabRequest,
        motion::MotionRequest,
        motion_canvas::ExplainerCanvasRequest,
        motion_design::MotionPlanRequest,
        motion_skills::MotionSkillsRequest,
        musetalk::MuseTalkRequest,
        natron::NatronRequest,
        obs::ObsRequest,
        olive::OliveRequest,
        openchatcut::OpenChatCutRequest,
        opencut::OpenCutRequest,
        openmontage::MontageRequest,
        openmotion::OpenMotionRequest,
        openshot::OpenShotRequest,
        opentake::OpenTakeRequest,
        openvideogen::OpenVideoGenRequest,
        oxframe::OxframeRequest,
        picasso::PicassoSuiteRequest,
        pireel::PireelRequest,
        pitivi::PitiviRequest,
        promo_film::PromoFilmRequest,
        remotion::RemotionRequest,
        resolve_adapter::{capability_report, ResolveCall},
        ripclips::RipClipsRequest,
        rive::RiveRequest,
        shorts::ShortsRequest,
        shotcut::ShotcutRequest,
        stickman::StickmanRequest,
        take_one::TakeOneRequest,
        talking_head::{TakeCandidate, TalkingHeadRequest, Word},
        threejs::ThreeJsRequest,
        thumbforge::ThumbnailRequest,
        transcript_edit::TranscriptEditRequest,
        uncut::UncutRequest,
        vawe::VaweRequest,
        vedit::VeditRequest,
        whisper_cpp::{Language, TranscribeCppRequest, TranscribeOptions},
        whisperx::WhisperXRequest,
        yap::YapRequest,
        pipeline::PipelineRequest,
        libresprite::LibreSpriteRequest,
        piskel::PiskelRequest,
        aseprite::AsepriteRequest,
        tahoma2d::Tahoma2dRequest,
        glaxnimate::GlaxnimateRequest,
        enve::EnveRequest,
        wick::WickRequest,
        tupitube::TupiTubeRequest,
        pencil2d::Pencil2dRequest,
        synfig::SynfigRequest,
        opentoonz::OpenToonzRequest,
        krita_animation::KritaAnimationRequest,
        grease_pencil::GreasePencilRequest,
        avid::AvidRequest,
        davinci_resolve::DavinciResolveRequest,
        vsdc::VsdcRequest,
        TranscriptSegment,
    },
    tools::{
        caption::CaptionRequest, export::ExportRequest, loudness::LoudnessRequest,
        overlay::OverlayRequest,
    },
    ConcatRequest, CutRequest, FfmpegEngine, MediaInput, Project, RenderRequest, VideoEngine,
    PRODUCT_NAME, VERSION,
};
use std::path::PathBuf;

fn usage() -> String {
    format!(
        "{PRODUCT_NAME} {VERSION} — unified native video tool (v0.1)\n\
         Usage:\n\
         \x20 ali-studio doctor  (ffmpeg/filters/encoders/fonts/disk/GPU + fix hints)\n\
         \x20 ali-studio version\n\
         \x20 ali-studio settings | settings-path | settings-set <key> <value>  (~/.ali-studio/settings.json: language fa|en, theme dark|light, accent, ui_scale, high_contrast, rtl_panels, encoder, loudness_preset, favourite_tabs, recent_tabs, recent_projects)\n\
         \x20 ali-studio cache | cache-clear [thumbnails|waveforms|scopes|preview|render|proxy] | cache-path  (disk cache ~/.ali-studio/cache, cap ALI_STUDIO_CACHE_CAP_MB default 512, ALI_STUDIO_CACHE=off disables)\n\
         \x20 ali-studio inspect <file> | probe <file>\n\
         \x20 ali-studio cut <in> --from <s> --to <s> --out <file> [--copy]\n\
         \x20 ali-studio concat <in1> <in2> [in3...] --out <file>\n\
         \x20 ali-studio verify <file> [--expect <s>] [--tol <s>]\n\
         \x20 ali-studio render <project.json> --out <file>\n\
         \x20 ali-studio import-otio <file.otio> [--out <project.json>]\n\
         \x20 ali-studio export-otio <project.json> <out.otio.json>\n\
         \x20 ali-studio interchange-export <project.aliproject|project.json> <out.edl|out.fcpxml|out.xml|out.otio|out.csv> [--format edl|fcpxml|xmeml|otio|csv]\n\
         \x20 ali-studio interchange-import <in.edl|in.fcpxml|in.xml|in.otio|in.csv> <out.aliproject> [--format F] [--fps N]  (fps for EDL, default 30)\n\
         \x20 ali-studio capture-devices  (probe capture backends/devices: x11grab/v4l2/pulse, gdigrab/dshow, avfoundation)\n\
         \x20 ali-studio capture --kind screen|webcam|mic|screen_mic|webcam_mic --duration <s> --out <rec.mp4|rec.mkv> [--device D] [--audio-device D] [--width W --height H] [--fps N] --consent  (without --consent prints exact argv, nothing runs)\n\
         \x20 ali-studio svg-render <in.svg> --out <out.mp4|out.png> [--width W --height H] [--fps N] [--duration <s>] [--at <s>] [--background #fff] [--frames-dir DIR]  (native Rust SVG subset, SMIL animate; no browser)\n\
         \x20 ali-studio lottie-render-native <in.json> --out <out.mp4|out.png> [--width W --height H] [--fps N] [--duration <s>] [--at <s>] [--background #fff] [--frames-dir DIR]  (native Rust Lottie subset)\n\
         \x20 ali-studio text-anim --text <text> --out <out.mp4|out.png> [--effect fade|slide|typewriter|pop|wave|none] [--width W --height H] [--fps N] [--duration <s>] [--color #fff] [--background #101018] [--font-size N] [--font file.ttf]  (bundled Liberation Sans; fa/ps shaped, --font for fa/ps glyphs)\n\
         \x20 ali-studio render-3d <model.obj|model.gltf|model.glb> --out <out.mp4|out.png> [--width W --height H] [--fps N] [--duration <s>] [--shading flat|lambert] [--azimuth D] [--elevation D] [--distance D] [--fov D] [--spin deg/s] [--no-orbit] [--wireframe] [--no-shadow] [--color #fff] [--background #101018] [--camera-keys keys.json]  (native Rust software 3D, no GPU)\n\
         \x20 ali-studio text-3d --text <text> --out <out.mp4|out.png> [--depth 0.35] [--font file.ttf] [same render flags as render-3d]  (extruded glyph outlines, fa shaping)\n\
         \x20 ali-studio cube-3d --out <out.mp4|out.png> [same render flags as render-3d]  (built-in coloured cube)\n\
         \x20 ali-studio vfx <particles|light-leak|flare|glitch|rgb-split|scanlines|vhs|film-grain|speed-lines> --out <out.mp4|out.webm|out.mov|out.png> [--preset fire|sparkles|snow|confetti] [--source clip.mp4] [--transparent] [--width W --height H] [--fps N] [--duration <s>] [--seed N] [--intensity 1.0] [--count N] [--gravity G] [--wind-x X --wind-y Y] [--emitter-keys keys.json] [--color #fff] [--background #101018]  (native Rust particles/VFX, deterministic seed)\n\
         \x20 ali-studio audio-synth <music|sfx|voice|metronome> --out <out.wav|out.mp3|out.m4a> [--mood calm|epic|happy|dark] [--preset whoosh|pop|click|riser|impact|notification|pitch|robot|echo|telephone] [--source voice.wav] [--bpm N] [--key Am] [--duration <s>] [--seed N] [--intensity 1.0] [--semitones N] [--bars N] [--beats-per-bar N] [--count-in-bars N] [--count-in-only]  (native Rust DSP music/SFX/metronome, voice via ffmpeg filters, no weights)\n\
         \x20 ali-studio photo <slideshow|collage|before-after|beat-sync|parallax|orient> --out <out.mp4|out.png> [photo1 photo2 ...] [--before a.jpg --after b.jpg] [--source p.jpg --depth-map d.png] [--music m.mp3] [--width W --height H] [--fps N] [--duration <s>] [--transition-ms N] [--transition fade] [--motion auto|zoom-in|zoom-out|pan-left|pan-right|pan-up|pan-down] [--zoom 1.15] [--fit cover|contain] [--cols N --rows N --gap N] [--sweep ping-pong|forward|reverse] [--beats-per-photo N] [--strength PX] [--no-ken-burns] [--no-exif]  (Ken Burns, collage, slider, beat cuts, depth parallax, EXIF orientation parsed in Rust)\n\
         \x20 ali-studio social <safe-zone|captions|hook|progress-bar|loop-detect|thumbnails|draft> [--source clip.mp4] [--out <out.mp4|out.png|prefix|draft.txt>] [--platform tiktok|reels|shorts] [--style hormozi|karaoke|minimal|bold] [--srt subs.srt] [--text <headline>] [--template question|number|warning|curiosity|pov|mistake|before-after|plain] [--duration <s>] [--color FFE600] [--bar-height N] [--variants N] [--transcript <text>|--transcript-file f.txt] [--language fa|en|auto] [--font file.ttf] [--width W --height H] [--at <s>]  (safe zones approx, caption pack, hooks, progress bar, dHash loop point, thumbnail A/B, deterministic keyword draft — not AI)\n\
         \x20 ali-studio qc <check|fix> --source clip.mp4 [--out report.json|report.html|fixed.mp4] [--preset youtube|tv|podcast|social] [--target-lufs -14] [--true-peak -1] [--srt subs.srt] [--language fa|en|auto] [--platform tiktok|reels|shorts] [--caption-y 0.88] [--min-span-ms 500] [--no-trim] [--no-loudness]  (delivery QC: black/freeze/silence, loudness/true-peak, codec/aspect/fps, caption timing/reading-speed/safe-zone; fix trims head/tail + two-pass loudnorm; fail verdict is exit 0, in JSON)\n\
         \x20 ali-studio archive <pack|unpack|verify|list|snapshot|snapshots|diff|consolidate|checksum> [--project <in.aliproject>] [--pack <bundle.alipack>] [--out <bundle.alipack|dir>] [--other <newer.aliproject>] [--snapshot-dir <dir>] [--name <snapshot name>] [--extra <file>]... [--allow-missing] [--overwrite] [--handles-ms N] [--no-trim]  (.alipack ustar bundle + SHA-256 manifest, restore with relink, snapshots, clip diff, media consolidation with handles)\n\
         \x20 ali-studio draw-anim <render|frames|frame-png|shape-render|validate|demo> [--spec draw.json | --project draw-project.json] [--out out.mp4|out.png|dir] [--frames-dir dir] [--audio a.wav] [--frame N] [--onion] [--shape pencil2d] [--keep-frames]  (native Rust drawing/frame animation: brush/eraser/shapes, onion skin, PNG sequence -> MP4, or feed frames to an animation shape)\n\
         \x20 ali-studio node-graph <validate|run> [--spec graph.json | --project in.aliproject] [--work-dir dir]  (node graph: source/effect/shape/decorate/merge/output, effect runs collapse to one render per segment, persisted in .aliproject)\n\
         \x20 ali-studio script <file.rhai> [--project in.aliproject] [--out-project out.aliproject] [--queue queue.json] [--apply]  (sandboxed rhai automation: batch rename/timeline ops/batch_add; dry-run default, apply never overwrites input; docs/SCRIPTING.md)\n\
         \x20 ali-studio grade <grade|curves|match|lut-export|stats> --source clip.mp4 [--out graded.mp4|look.cube|stats.json] [--reference ref.mp4] [--lift r,g,b] [--gamma r,g,b] [--gain r,g,b] [--saturation 1.0] [--strength 1.0] [--lut-size 33] [--at <s>] [--spec grade.json]  (wheels/curves/HSL qualifier baked into a Rust-generated 3D LUT; curves via ffmpeg curves; shot match by measured frame mean/std)\n\
         \x20 ali-studio restore <declip|declick|hum|wind|denoise|dialogue|chain|analyze> --source in.wav [--out out.wav|out.mp4] [--hum-hz 50|60] [--nr-db N] [--preset clarity|warm|podcast|broadcast] [--steps declip,hum,dialogue:clarity] [--target-lufs -14] [--spec restore.json]  (classic DSP restoration, before/after measured: peak/RMS/clipped%/clicks-est/hum/LUFS)\n\
         \x20 ali-studio video360 <reframe|planet|vr180|stabilise|info> --source 360.mp4 [--out out.mp4] [--input equirect|hequirect] [--yaw D] [--pitch D] [--roll D] [--h-fov 90] [--width W --height H] [--tunnel] [--spec v360.json]  (equirect reframe with keyframes via sendcmd, little planet, VR180, horizon stabilise from caller roll track)\n\
         \x20 ali-studio tracker <track|attach|stabilise> --source clip.mp4 --point 0.5,0.5 [--point x,y]... [--out out.mp4] [--overlay img.png] [--text <label>] [--marker] [--patch 31] [--radius 48] [--min-confidence 0.55] [--smooth 0.8] [--zoom 1.15] [--spec track.json]  (native Rust NCC point tracker, subpixel + occlusion confidence; attach overlay/text, stabilise by track)\n\
         \x20 ali-studio object-remove <remove|delogo|wire> --source clip.mp4 --out out.mp4 --mask x,y,w,h [--mask-kind rect|ellipse|image] [--mask-path mask.png] [--method auto|temporal|patch] [--point 0.5,0.5] [--feather 4] [--spec remove.json]  (classical inpaint: temporal same-pixel + diffusion fill, tracked mask; delogo = ffmpeg interpolation)\n\
         \x20 ali-studio green-screen <key|blur-bg|matte|sample> --source green.mp4 [--out out.mp4|out.mov|matte.png] [--plate bg.jpg|bg.mp4] [--key-color 00ff00|auto] [--similarity 0.10] [--blend 0.10] [--despill 1] [--choke 1] [--feather 1.2] [--light-wrap 0.5] [--blur-sigma 12] [--spec gs.json]  (chromakey yuva444p + matte choke/feather + despill after key + light wrap; transparent .mov without plate)\n\
         \x20 ali-studio hdr <info|tonemap|to-hdr|scopes> --source clip.mp4 [--out sdr.mp4|hdr.mp4|scope-dir] [--algorithm hable|mobius|reinhard|gamma|linear|clip] [--peak-nits 1000] [--desat 0] [--transfer pq|hlg] [--expansion 0.35] [--at <s>] [--force] [--spec hdr.json]  (PQ/HLG metadata probe, zscale+tonemap to SDR BT.709, labelled SDR->HDR-ish 10-bit BT.2020, native-bit-depth scopes)\n\
         \x20 ali-studio retime <slowmo|interpolate|blend|timelapse|hyperlapse> --source clip.mp4 --out out.mp4 [--speed 0.25] [--target-fps 60] [--mode mci|blend|dup|framerate] [--mc-mode obmc|aobmc] [--me-mode bidir|bilat] [--search-param 32] [--blend-frames 4] [--interval N] [--stabilise auto|vidstab|deshake|none] [--zoom 1.1] [--audio keep|drop] [--spec retime.json]  (minterpolate slow motion / fps conversion, tmix frame blending, timelapse/hyperlapse; classic motion estimation, no AI)\n\
         \x20 ali-studio scale <resize|upscale|downscale|superres|fit|fill-crop|blur-bars> --source clip.mp4 --out out.mp4 [--width W] [--height H] [--scale 2] [--algorithm lanczos|spline|bicubic|bilinear|area|gauss|sinc|neighbor] [--sharpen 0.8] [--denoise none|hqdn3d|nlmeans] [--denoise-strength N] [--pad-color 000000] [--blur-sigma 24] [--darken 0.25] [--spec scale.json]  (quality resampling, classical super-resolution labelled NOT AI, letterbox/fill-crop/blurred aspect-fill bars)\n\
         \x20 ali-studio podcast <align|mix|clean|chapters|audiogram|transcript-edit> [--source ep.wav] [--track a.wav]... [--align] [--out out.mp3] [--target-lufs -16] [--cover cover.jpg] [--title T] [--subtitle S] [--style wave|cline|freq] [--width W --height H] [--auto-chapters] [--spec podcast.json]  (multitrack voice align by correlation, mixdown, filler/silence clean, chapters, audiogram; caller words/chapters via spec)\n\
         \x20 ali-studio tutorial <cursor|zoom|keys|blur|full> --source screen.mp4 --out out.mp4 [--color F5A623] [--cursor-radius 26] [--click-ms 600] [--spec tutorial.json]  (caller cursor/click/key events, zoom regions, tracked blur regions in spec; native Rust raster)\n\
         \x20 ali-studio dataviz <bar|line|pie|counter> --out chart.mp4 [--csv data.csv] [--json data.json] [--title T] [--subtitle S] [--width W --height H] [--duration-ms 4000] [--transparent] [--alpha-codec qtrle|prores] [--fa-digits] [--prefix P] [--suffix S] [--decimals N] [--spec dataviz.json]  (native Rust animated charts from caller CSV/JSON, fa labels; transparent .mov alpha re-probed)\n\
         \x20 ali-studio map-route <route|info> [--out route.mp4] [--gpx track.gpx] [--geojson route.geojson] [--title T] [--style dark|light|terrain|blueprint] [--route-color RRGGBB] [--width W --height H] [--duration-ms 6000] [--follow] [--fa-digits] [--audio music.mp3] [--spec map.json]  (drawn map style, no tiles downloaded; caller GPX/GeoJSON/coords in spec, haversine distance counter)\n\
         \x20 ali-studio lyric-video <kinetic|karaoke|visualizer|full> --out lyric.mp4 [--srt lyrics.srt] [--lrc lyrics.lrc] [--audio song.mp3] [--style kinetic|karaoke|minimal|bold] [--title T] [--bpm 120] [--bars 48] [--width W --height H] [--spec lyric.json]  (caller lyrics+timings, kinetic/karaoke type, native FFT spectrum + beat pulse)\n\
         \x20 ali-studio sports <telestrate|freeze|scorebug|full> --source match.mp4 --out out.mp4 [--spec sports.json]  (caller arrows/circles/spotlight/zones with track points, freeze+draw-on, scorebug classic|minimal|broadcast in spec)\n\
         \x20 ali-studio whiteboard <render|scenes|text> --out board.mp4 [--svg draw.svg] [--image lineart.png] [--text T] [--title T] [--board white|chalk|paper|dark] [--no-hand] [--keep] [--spec scenes.json]  (SVG strokes/PNG ink/text revealed like hand drawing, scenes in spec)\n\
         \x20 ali-studio meme <caption|reaction|duet|stitch|full> --source clip.mp4 --out meme.mp4 [--second partner.mp4] [--top T] [--bottom T] [--style classic|subtitle|bold|karaoke] [--spec meme.json]  (impact text, reaction PiP, duet split, stitch sequence)\n\
         \x20 ali-studio tour <render|floorplan|full> --out tour.mp4 [--photo room.jpg]... [--title T] [--price P] [--floorplan plan.png] [--spec tour.json]  (photo walkthrough labels/price/features, floorplan markers in spec)\n\
         \x20 ali-studio event <intro|photo-film|duck|highlight|credits|full> --out event.mp4 [--photo a.jpg]... [--title T] [--date D] [--venue V] [--speech speech.wav --music music.mp3] [--source clip.mp4] [--style wedding|birthday|corporate|minimal] [--spec event.json]  (event/wedding: titles, photo film, speech ducking, highlight, credits roll)\n\
         \x20 ali-studio news <lower-third|ticker|split|weather|breaking|full> --out news.mp4 [--source clip.mp4] [--second guest.mp4] [--channel C] [--headline H] [--name N] [--title T] [--location L] [--style studio|classic|minimal] [--spec news.json]  (lower thirds, ticker, split interview, weather caller cards, breaking banner)\n\
         \x20 ali-studio education <quiz|flashcard|chapters|worksheet|full> --out lesson.mp4|worksheet.html [--title T] [--subject S] [--countdown 5] [--style classroom|playful|minimal] [--spec education.json]  (quiz countdown/reveal, flashcards, lesson chapters, worksheet HTML; data in spec)\n\
         \x20 ali-studio gaming <montage|facecam|intro|outro|full> --source game.mp4 --out montage.mp4 [--facecam cam.mp4] [--music music.mp3] [--beat-sync] [--player NAME] [--game GAME] [--style neon|esports|minimal] [--spec gaming.json]  (caller kill/highlight markers, facecam PiP, beat-snapped cuts; markers in spec)\n\
         \x20 ali-studio cooking <full|steps|ingredients|timer|guide> --out cooking.mp4 [--source clip.mp4] [--title T] [--style warm|fresh|minimal] [--spec cooking.json]  (caller recipe step cards, ingredients, timer overlay, top-down crop guide)\n\
         \x20 ali-studio fitness <full|timer|cards> --out fitness.mp4 [--source clip.mp4] [--music music.mp3] [--title T] [--rounds N] [--rest 15] [--prepare 5] [--style energy|calm|minimal] [--spec fitness.json]  (caller exercises, interval timer, cue beeps ducking music)\n\
         \x20 ali-studio subtitle-edit <check|edit|spellcheck|translate|snap|export> --input in.srt [--out out.srt] [--media clip.mp4] [--lang fa|en|auto] [--spec subtitle.json]  (cue split/merge/shift/retime, waveform snap, basic fa/en spellcheck, caller-dictionary translate; ops+dictionary in spec)\n\
         \x20 ali-studio color-match <white-balance|match|skin-protect|kelvin|stats> --source clip.mp4 [--reference ref.mp4] [--out out.mp4] [--strength 0..1] [--skin-protect 0..1] [--kelvin 6500] [--spec color-match.json]  (multi-frame gray-world WB, match, skin-hue protect; no detection)\n\
         \x20 ali-studio export-farm <run|plan> --source clip.mp4 --out farm-dir [--platforms youtube,shorts,tiktok,x,square,podcast] [--title T] [--srt caps.srt] [--burn-captions] [--fit pad|crop] [--spec farm.json]  (per-platform package: media+thumbnail+captions+description+QC auto-check)\n\
         \x20 ali-studio privacy <blur|pixelate|blackout|spotlight|punch-in|full> --source clip.mp4 --out out.mp4 [--strength 12] [--block 18] [--dim 0.72] [--labels] [--spec privacy.json]  (caller tracked boxes/markers only, nothing detected; boxes+markers in spec)\n\
         \x20 ali-studio visualizer <bars|circle|waveform|particles|full> --audio song.mp3 --out viz.mp4 [--source bg.mp4] [--title T] [--artist A] [--style neon|sunset|mono|pastel] [--bars 56] [--transparent] [--spec viz.json]  (native FFT spectrum, reactive particles, caller lyric sync in spec)\n\
         \x20 ali-studio intro-outro <intro|outro|subscribe|end-screen|full> --channel NAME --out intro.mp4 [--tagline T] [--logo logo.png] [--music music.mp3] [--style zoom|slide|wipe|rings|minimal] [--theme dark|light|brand] [--accent #ff3c46] [--spec intro.json]  (drawn logo reveal, subscribe+bell animation, end cards in spec)\n\
         \x20 ali-studio stopmotion <import|onion|hold|camera|full> --out stop.mp4 [--dir captures/] [--frame a.png]... [--fps 12] [--hold 2] [--onion 1] [--onion-tint] [--audio music.mp3] [--spec stop.json]  (capture sequence, onion ghosts, holds, camera keys in spec)\n\
         \x20 ali-studio timelapse <deflicker|day-night|astro|trails|full> --out out.mp4 [--source clip.mp4] [--dir frames/] [--frame a.png]... [--window 15] [--strength 0.85] [--start-gain 1] [--end-gain 0.45] [--align] [--spec tl.json]  (measured-luma deflicker, exposure ramp, astro stacking)\n\
         \x20 ali-studio docscan <correct|flip|overlay|full> --out doc.mp4 [--image page.jpg]... [--page-s 2.5] [--flip-ms 700] [--highlight] [--enhance] [--spec doc.json]  (caller corners perspective warp, page flip, caller OCR lines in spec; no OCR model)\n\
         \x20 ali-studio music-video <beat-cuts|lyric|visualizer|colour-pulse|full> --music song.mp3 --out mv.mp4 [--source a.mp4]... [--title T] [--artist A] [--srt lyrics.srt] [--lrc lyrics.lrc] [--bpm 120] [--style neon|sunset|mono|pastel] [--spec mv.json]  (detected/caller beats, beat cuts, caller lyrics, spectrum, colour pulse)\n\
         \x20 ali-studio interview <auto-switch|lower-thirds|quote-cards|full> --out interview.mp4 [--cam-a a.mp4 --cam-b b.mp4] [--name-a N] [--name-b N] [--title T] [--style studio|news|minimal] [--spec interview.json]  (audio-level two-camera switching, lower thirds, caller transcript quote cards)\n\
         \x20 ali-studio travel-vlog <map|chapters|speed-ramp|photos|budget|full> --out vlog.mp4 [--source clip.mp4]... [--photo a.jpg]... [--title T] [--destination D] [--gpx route.gpx] [--style sunset|ocean|minimal] [--spec vlog.json]  (drawn caller map, day chapters, speed ramp, photo inserts, caller budget cards)\n\
         \x20 ali-studio anim-studio <rig|lip-sync|walk|full> --out anim.mp4 [--audio voice.mp3] [--background bg.png] [--title T] [--walk-speed 1] [--stride 0.9] [--style studio|paper|night] [--spec anim.json]  (caller 2D bone rig FK, lip-sync mouth cues, walk cycle in spec)\n\
         \x20 ali-studio comic <panels|bubbles|page-turn|full> --out comic.mp4 [--audio music.mp3] [--title T] [--reading comic|manga] [--style ink|colour|sepia] [--spec comic.json]  (caller pages/panels/bubbles, panel reveal, page turn)\n\
         \x20 ali-studio audiobook <build|waveform|info|full> --out book.m4b [--source ch1.mp3]... [--cover cover.jpg] [--title T] [--author A] [--narrator N] [--speed 1] [--loudness -18] [--spec book.json]  (embedded chapters/metadata/cover, loudness measured; waveform = audiogram video)\n\
         \x20 ali-studio live-stream <scenes|overlays|countdown|rtmp-plan|record|full> --out record.mp4 [--title T] [--host NAME] [--countdown 5] [--rtmp-url rtmp://host/live] [--bitrate 4500] [--spec live.json]  (caller scenes/overlays local record; RTMP plan template only, keys never accepted)\n\
         \x20 ali-studio repair <probe|remux|sync|deinterlace|fps|full> --source broken.mp4 [--out fixed.mp4] [--offset-ms 120] [--drift 0.999] [--deinterlace yadif] [--target-fps 30] [--fps-method fps|minterpolate|blend] [--reencode]  (container probe, error-tolerant remux, sync/deinterlace/fps)\n\
         \x20 ali-studio library <scan|rename-plan|rename|organize|duplicates|catalog|full> --dir media/ [--out-dir organized/] [--out catalog.html] [--pattern {{date}}_{{camera}}_{{seq}}] [--recursive] [--mode copy|move] [--confirm] [--spec library.json]  (dates/camera from tags, duplicates SHA-256, catalog HTML; rename/move need --confirm)\n\
         \x20 ali-studio presentation <slides|speaker|pointer|chapters|full> --out pres.mp4 [--speaker cam.mp4] [--speaker-name NAME] [--pip-corner bottom-right] [--audio voice.mp3] [--title T] [--style corporate|dark|minimal] [--chapters-out chapters.txt] [--spec pres.json]  (caller slide images/PDF pages, speaker PiP, pointer, chapters in spec)\n\
         \x20 ali-studio kids-story <pages|narration|highlight|sfx|full> --out story.mp4 [--narration voice.mp3] [--music music.mp3] [--title T] [--style storybook|playful|bedtime] [--spec story.json]  (caller pages/narration, word highlight, synth SFX in spec)\n\
         \x20 ali-studio ad-product <variants|price-cta|logo|crops|full> --out ad.mp4 [--product NAME] [--price P] [--old-price P] [--cta TEXT] [--logo logo.png] [--music music.mp3] [--durations 15,30] [--platforms reels,youtube] [--style bold|minimal|luxury] [--spec ad.json]  (15/30s variants, price/CTA card, platform crops; scenes in spec)\n\
         \x20 ali-studio documentary <narration|archive|map|timeline|credits|full> --out doc.mp4 [--narration voice.mp3] [--music music.mp3] [--title T] [--subtitle S] [--style classic|cinema|paper] [--spec doc.json]  (caller archival scenes, ducked music, drawn map, history timeline, credits in spec)\n\
         \x20 ali-studio music-practice <loop|metronome|chords|tuner|full> --out practice.mp4 [--audio song.mp3] [--bpm 90] [--beats 4] [--target-note A4] [--title T] [--spec practice.json]  (slow loops, metronome, chord cards, autocorrelation tuner; sections/chords in spec)\n\
         \x20 ali-studio language <shadowing|dual-subtitles|vocab|pronunciation|full> --out lang.mp4 [--source clip.mp4] [--learner voice.mp3] [--title T] [--style classroom|native|minimal] [--spec lang.json]  (shadowing loops, dual subtitles, vocab cards, pronunciation compare; sentences in spec)\n\
         \x20 ali-studio shop-live <product|countdown|ticker|recipe|full> --out shop.mp4 [--source host.mp4] [--title T] [--host NAME] [--countdown-ms N] [--ticker TEXT] [--code CODE] [--style live|recipe|minimal] [--spec shop.json]  (live shopping/recipe overlays; caller products/prices/stock in spec)\n\
         \x20 ali-studio sermon <quote|chapters|audio-clean|full> --out sermon.mp4 [--source talk.mp3] [--title T] [--speaker NAME] [--hum-hz 50] [--target-lufs -16] [--style classic|paper|minimal] [--spec sermon.json]  (caller quote cards/chapters, classic-DSP audio clean)\n\
         \x20 ali-studio security-cam <events|timelapse|privacy|full> --source cam.mp4 --out review.mp4 [--title CAM] [--pixel-threshold 25] [--motion-threshold 0.002] [--step 10] [--motion-only] [--spec cam.json]  (deterministic frame-diff motion events, timelapse, privacy pixelate)\n\
         \x20 ali-studio karaoke-party <dual|score|countdown|full> --out karaoke.mp4 [--source clip.mp4] [--title T] [--countdown-ms 3000] [--style party|neon|minimal] [--spec karaoke.json]  (dual lyrics wipe, caller scores, countdown; lines/scores in spec)\n\
         \x20 ali-studio weather-cards <today|forecast|news|full> --out weather.mp4 [--city Kabul] [--unit C] [--style sky|studio|minimal] [--spec weather.json]  (caller forecast/news cards, drawn icons; days/news in spec)\n\
         \x20 ali-studio family-archive <chapters|restore|slideshow|full> --out album.mp4 [--source photo.jpg] [--title T] [--restore] [--style paper|cinema|minimal] [--spec family.json]  (year chapters, classical photo restore, slideshow; photos in spec)\n\
         \x20 ali-studio code-tutorial <typing|highlight|terminal|full> --out code.mp4 [--title T] [--language rust] [--style midnight|light|contrast] [--spec code.json]  (caller code typing + simple syntax highlight + terminal replay; code/terminal in spec, nothing executed)\n\
         \x20 ali-studio finance <chart|ticker|portfolio|full> --out finance.mp4 [--title T] [--style dark|light|terminal] [--fa-digits] [--spec finance.json]  (caller assets chart/ticker/portfolio; not financial advice)\n\
         \x20 ali-studio virtual-bg <plate|blur|relight|full> --source green.mp4 --out bg.mp4 [--plate plate.jpg] [--key-color 00FF00|auto] [--blur-sigma 14] [--relight warm|cool|studio|sunset|night] [--intensity 0.7] [--temperature 0] [--spec vbg.json]  (caller plate/blur virtual background, classical relight approx; chroma key only)\n\
         \x20 ali-studio product-spin <spin|unboxing|specs|full> --out product.mp4 [--frames-dir turntable/] [--product NAME] [--price P] [--rotations 1] [--reverse] [--style studio|dark|minimal] [--fa-digits] [--spec product.json]  (caller turntable photos 360, unboxing chapters, spec cards; frames/chapters/specs in spec)\n\
         \x20 ali-studio event-promo <countdown|tickets|schedule|full> --out event.mp4 [--title EVENT] [--date TEXT] [--venue TEXT] [--countdown-s 86400] [--cta TEXT] [--style neon|gala|minimal] [--fa-digits] [--spec event.json]  (caller countdown/ticket tiers/schedule; prices never invented)\n\
         \x20 ali-studio health <charts|meditation|breathing|full> --out health.mp4 [--title T] [--meditation-s 60] [--cycles 3] [--style calm|dawn|minimal] [--fa-digits] [--spec health.json]  (caller metrics charts, meditation timer, breathing; not medical advice)\n\
         \x20 ali-studio contact-sheet <file> --out <sheet.png> [--mode interval|scenes] [--count N] [--cols N|0=strip] [--thumb-width W] [--threshold 0.4] [--no-timestamps]\n\
         \x20 ali-studio duplicates <file1> <file2> [file3...] [--samples N] [--threshold 10]  (dHash perceptual, deterministic)\n\
         \x20 ali-studio auto-chapters <file> [--min-chapter <s>] [--threshold 0.4] [--project <in.aliproject> --out-project <out.aliproject>]\n\
         \x20 ali-studio highlight <file> [--out <reel.mp4>] [--target <s>] [--segment <s>] [--face-boxes <boxes.json>]  (deterministic scoring, no AI)\n\
         \x20 ali-studio filler-remove <file> --words <words.json> [--out <clean.mp4>] [--pad-ms N] [--max-gap-ms N] [--keep-fillers]\n\
         \x20 ali-studio subtitle-convert <in.srt|in.vtt|in.ass> <out.srt|out.vtt|out.ass> [--from F] [--to F]\n\
         \x20 ali-studio scene-detect <file> [--json <scenes.json>]\n\
         \x20 ali-studio silence-trim <file> --out <file> [--json <result.json>]\n\
         \x20 ali-studio caption <file> --srt <file.srt> --out <file> [--mode burn|mux] [--transcribe]\n\
         \x20 ali-studio overlay <file> --text <text> --out <file> [--position bottom-right] [--start <s> --end <s>]\n\
         \x20 ali-studio loudness <file> [--out <file> | --measure-only] [--target -14] [--tp -1] [--lra 11]\n\
         \x20 ali-studio export <file> --preset reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav --out <file> [--fit pad|crop] [--allow-long] [--overwrite]\n\
         \x20 ali-studio project-save <project.json> <out.aliproject> [--preset P] [--source F] [--srt F] [--output F] [--goal G]\n\
         \x20 ali-studio project-load <in.aliproject> [--out <project.json>]\n\
         \x20 ali-studio project-info <in.aliproject>\n\
         \x20 ali-studio shorts <transcript.json> --src-w 1920 --src-h 1080 --preset shorts --take 2 --cues 4\n\
         \x20 ali-studio transcript-edit <transcript.json> --project NAME --duration-ms 120000 --keep 0,2 --cues 2 [--rendered-ms 20000] [--scene-cuts 0,15000]\n\
         \x20 ali-studio talking-head <words.json> --takes <takes.json> --src-w 1920 --src-h 1080 --style clean [--approve]\n\
         \x20 ali-studio take-one <spec.json> [--request-paid elevenlabs]\n\
         \x20 ali-studio herk-edit <spec.json>\n\
         \x20 ali-studio motion-skills <spec.json>\n\
         \x20 ali-studio promo-film <spec.json>\n\
         \x20 ali-studio resolve-adapter <tool> <action> [--param k=v ...] | resolve-adapter capabilities\n\
         \x20 ali-studio uncut-edit <spec.json>\n\
         \x20 ali-studio declarative-edit <spec.json5> [--workdir <dir>] [--timeout <s>]\n\
         \x20 ali-studio motion-plan <spec.json>\n\
         \x20 ali-studio yap-studio <spec.json>\n\
         \x20 ali-studio transcribe-cpp <input> --model <ggml.bin> --lang fa [--binary <whisper-cli>] [--out <out.srt>] [--threads N] [--timeout S]\n\
         \x20 ali-studio vawe-render --html <scene.html> --out <out.mp4> --duration 2 [--fps 30] [--width 640] [--height 360]\n\
         \x20 ali-studio frame-motion <spec.json>\n\
         \x20 ali-studio remotion-render <spec.json> [--eligibility individual]\n\
         \x20 ali-studio storyline <spec.json>\n\
         \x20 ali-studio pireel <spec.json>\n\
         \x20 ali-studio gsap-timeline <spec.json>\n\
         \x20 ali-studio opentake <spec.json>\n\
         \x20 ali-studio lossless-cut <spec.json>\n\
         \x20 ali-studio oxframe <spec.json>\n\
         \x20 ali-studio concat-project <spec.json>\n\
         \x20 ali-studio picasso-suite <spec.json>\n\
         \x20 ali-studio autosubs <spec.json>\n\
         \x20 ali-studio thumbnail|explainer-canvas|vedit-edit|ripclips|explainroo|makemyclip|rank-clips|html-anim|transcribe-fast|montage|openmotion|chatcut|motlab|hypit-clone|baocut|kinetograph <spec.json>  (shape spec-file commands; execute_real renders where real-capable)\n\
         \x20 ali-studio lottie-author <spec.json>\n\
         \x20 ali-studio stickman <spec.json>\n\
         \x20 ali-studio musetalk <spec.json>\n\
         \x20 ali-studio eyes-index <spec.json>\n\
         \x20 ali-studio whisperx <spec.json>\n\
         \x20 ali-studio hyperframes <spec.json>\n\
         \x20 ali-studio olive <spec.json>\n\
         \x20 ali-studio natron <spec.json>\n\
         \x20 ali-studio blender-vse <spec.json>\n\
         \x20 ali-studio obs <spec.json>\n\
         \x20 ali-studio openshot <spec.json>\n\
         \x20 ali-studio flowblade <spec.json>\n\
         \x20 ali-studio pitivi <spec.json>\n\
         \x20 ali-studio shotcut <spec.json>\n\
         \x20 ali-studio kdenlive <spec.json>\n\
         \x20 ali-studio motion <spec.json>\n\
         \x20 ali-studio lottie-render <spec.json>\n\
         \x20 ali-studio threejs <spec.json>\n\
         \x20 ali-studio manim <spec.json>\n\
         \x20 ali-studio animejs <spec.json>\n\
         \x20 ali-studio rive <spec.json>\n\
         \x20 ali-studio kokoro-tts <spec.json>\n\
         \x20 ali-studio openvideogen <spec.json>\n\
         \x20 ali-studio diffusion-editor <spec.json>\n\
         \x20 ali-studio opencut <spec.json>\n\
         \x20 ali-studio vsdc <spec.json>\n\
         \x20 ali-studio davinci-resolve <spec.json>\n\
         \x20 ali-studio avid <spec.json>\n\
         \x20 ali-studio grease-pencil <spec.json>\n\
         \x20 ali-studio krita-animation <spec.json>\n\
         \x20 ali-studio opentoonz <spec.json>\n\
         \x20 ali-studio synfig <spec.json>\n\
         \x20 ali-studio pencil2d <spec.json>\n\
         \x20 ali-studio tupitube <spec.json>\n\
         \x20 ali-studio wick <spec.json>\n\
         \x20 ali-studio enve <spec.json>\n\
         \x20 ali-studio glaxnimate <spec.json>\n\
         \x20 ali-studio tahoma2d <spec.json>\n\
         \x20 ali-studio aseprite <spec.json>\n\
         \x20 ali-studio piskel <spec.json>\n\
         \x20 ali-studio libresprite <spec.json>\n\
         \x20 ali-studio pipeline <spec.json>\n\
         \x20 ali-studio decorate <spec.json>\n\
         \x20 ali-studio batch-add <queue.json> <job-id> <pipeline|shape|decorate> <spec.json>\n\
         \x20 ali-studio batch-add <queue.json> <job-id> project <project.aliproject>\n\
         \x20 ali-studio batch-run <queue.json> [--retry-failed] [--workers N]\n\
         \x20 ali-studio batch-status <queue.json>\n\
         \x20 ali-studio templates [--dir DIR]\n\
         \x20 ali-studio template-new <id|file.alitemplate.json> <out.aliproject> [--name NAME] [--source FILE]\n\
         \x20 ali-studio template-save <project.aliproject> <dir> [--name NAME] [--description TEXT]\n\
         \x20 ali-studio encoders\n\
         \x20 ali-studio preset-save <presets.json> <name> [--export PRESET] [--loudness PRESET] [--effects effects.json] [--decorate decorate.json]\n\
         \x20 ali-studio preset-list <presets.json>\n\
         \x20 ali-studio preset-show <presets.json> <name>\n\
         \x20 ali-studio preset-delete <presets.json> <name>\n\
         \x20 ali-studio preset-apply <presets.json> <name> <spec.json> <out.json>\n\
         \x20 ali-studio media-import <file> [--thumb-dir DIR]\n\
         \x20 ali-studio waveform <file> [buckets]\n\
         \x20 ali-studio proxy <file> <out-dir>\n\
         \x20 ali-studio chapters-youtube <project.aliproject>\n\
         \x20 ali-studio chapters-embed <in.mp4> <out.mp4> <project.aliproject>\n\
         \x20 ali-studio relink <project.aliproject> <dir>\n\
         \x20 ali-studio lut-apply <in.mp4> <look.cube> <out.mp4> [--intensity 0..1]\n\
         \x20 ali-studio scopes <file> [at-ms] [out-dir]\n\
         \x20 ali-studio duck <voice> <music> <out> [--loudness streaming|podcast|broadcast] [--music-gain-db N] [--ratio N]\n\
         \x20 ali-studio voice-clean <in> <out> [--loudness streaming|podcast|broadcast] [--gate-db N] [--deess 0..1]\n\
         \x20 ali-studio multicam-sync <reference> <other>\n\
         \x20 ali-studio multicam-render <reference> <other> <out.mp4> --switches 0:0,2000:1 [--end-ms N] [--loudness PRESET]\n\
         \x20 ali-studio beats <file> [--min-interval-ms N] [--project in.aliproject]\n\
         \x20 ali-studio ui\n\
         \x20 ali-studio mcp\n\
         \x20 ali-studio mcp-http [--port 8765] [--token TOKEN]  (MCP over HTTP, 127.0.0.1 only, Bearer token printed once)\n\
         \x20 ali-studio plugins [--dir DIR]  (list user plugins in ~/.ali-studio/plugins)\n\
         \x20 ali-studio plugin-example [--dir DIR]\n\
         \x20 ali-studio plugin-run <name> [--dir DIR] [--arg k=v ...] --consent  (without --consent prints the consent prompt, runs nothing)\n\
         \x20 ali-studio review-list <project.aliproject>\n\
         \x20 ali-studio review-add <project.aliproject> --frame N [--end-frame N] --author NAME --text TEXT [--at LABEL]\n\
         \x20 ali-studio review-resolve|review-reopen|review-delete <project.aliproject> <id>\n\
         \x20 ali-studio review-reply <project.aliproject> <id> --author NAME --text TEXT\n\
         \x20 ali-studio review-export <project.aliproject> <out.html>\n\
         \n\
         Notes (v0.1 + multi-clip + drivers):\n\
         \x20 - scene-detect prints the scene list as JSON (scenes are\n\
         \x20   candidates, never forced cuts); silence-trim prints its\n\
         \x20   JSON result (guard says whether the VAD keep-list or the\n\
         \x20   loudness fallback did the trimming).\n\
         \x20 - scene-detect / silence-trim need the Agent E venv python\n\
         \x20   (scenedetect, onnxruntime, auto-editor) and the Silero\n\
         \x20   ONNX model; override with ALI_STUDIO_PYTHON,\n\
         \x20   ALI_STUDIO_AUTO_EDITOR, ALI_STUDIO_VAD_SIDECAR,\n\
         \x20   ALI_STUDIO_VAD_MODEL. `doctor` reports availability.\n\
         \x20 - cut re-encodes by default (frame-accurate); --copy is stream-copy,\n\
         \x20   ~13x faster but snaps to keyframes and is NOT frame-accurate.\n\
         \x20 - concat re-encodes (inputs may differ in codec/params).\n\
         \x20 - render handles 1 clip (single cut) or 2+ clips on ONE video track:\n\
         \x20   each clip is cut, gaps become black video + silence, then the\n\
         \x20   segments are concated — or crossfaded (xfade + acrossfade) where\n\
         \x20   the timeline has a cross_dissolve transition. One audio track\n\
         \x20   (music/voiceover, volume from clip metadata \"volume\", default\n\
         \x20   0.5) is mixed under the video audio with amix + loudnorm to\n\
         \x20   -14 LUFS. Multiple video tracks, multiple audio tracks, other\n\
         \x20   transition kinds and clip speed != 1.0 are refused with a\n\
         \x20   clear error.\n\
         \x20 - import-otio reads a minimal OTIO JSON subset (Clip/Gap/Transition\n\
         \x20   with source_range/available_range; SMPTE_Dissolve only);\n\
         \x20   export-otio writes the same subset, so export -> import\n\
         \x20   round-trips. What the subset cannot express (multiple video\n\
         \x20   tracks, audio tracks, speed != 1.0, other transition kinds)\n\
         \x20   is refused with one error listing every unsupported item.\n\
         \x20 - transcribe is not implemented yet: no Whisper/WhisperX\n\
         \x20   engine or model weights are installed.\n\
         \x20 - caption is SRT-only: --transcribe is refused as unsupported,\n\
         \x20   never invents dialogue. Overlay is text-only: --image /\n\
         \x20   --video / --chromakey are refused as unsupported. Export\n\
         \x20   presets: reels|shorts|tiktok|youtube|x|square|portrait|gif|webp|mp3|podcast|wav. ffmpeg-skill dir:\n\
         \x20   ALI_STUDIO_FFMPEG_SKILL_DIR, else the dev default\n\
         \x20   work/install-ffmpeg-skill/repo (see `doctor`).\n\
         \x20 - inputs are never overwritten; cut/concat refuse output == input.\n\
         \x20 - mcp runs a JSON-RPC MCP server (2024-11-05) on stdio with the\n\
         \x20   179 tools (engine, pipeline, 82 shapes, decorate/batch/media/color-audio/templates/presets/encoders/settings/plugins/review/cache/interchange/capture/smart-local/vector-motion/scene-3d/vfx/audio-synth/photo/social/qc/archive/draw-anim/node-graph/script/grade/restore/video360/tracker/object-remove/green-screen/hdr/retime/scale/podcast/tutorial/dataviz/map-route/lyric-video/sports/whiteboard/meme/tour/event/news/education/gaming/cooking/fitness/subtitle-edit/color-match/export-farm/privacy/visualizer/intro-outro/stopmotion/timelapse/docscan/music-video/interview/travel-vlog/anim-studio/comic/audiobook/live-stream/repair/library/presentation/kids-story/ad-product/documentary/music-practice/language/shop-live/sermon/security-cam/karaoke-party/weather-cards/family-archive/code-tutorial/finance/health/virtual-bg/product-spin/event-promo); unsupported tools (e.g. caption\n\
         \x20   transcribe) return a structured error, never invented output."
    )
}

fn flag_value(args: &[String], flag: &str) -> Option<String> {
    args.iter()
        .position(|a| a == flag)
        .and_then(|i| args.get(i + 1).cloned())
}

fn flag_values(args: &[String], flag: &str) -> Vec<String> {
    args.iter().enumerate()
        .filter(|(_, a)| *a == flag)
        .filter_map(|(i, _)| args.get(i + 1).cloned())
        .collect()
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn parse_f64(s: &str, what: &str) -> Result<f64, String> {
    s.parse::<f64>()
        .map_err(|_| format!("{what} must be a number in seconds, got {s:?}"))
}

fn parse_u64(s: &str, what: &str) -> Result<u64, String> {
    s.parse::<u64>()
        .map_err(|_| format!("{what} must be a whole number, got {s:?}"))
}

fn parse_u32(s: &str, what: &str) -> Result<u32, String> {
    s.parse::<u32>()
        .map_err(|_| format!("{what} must be a whole number, got {s:?}"))
}

fn parse_usize(s: &str, what: &str) -> Result<usize, String> {
    s.parse::<usize>()
        .map_err(|_| format!("{what} must be a whole number, got {s:?}"))
}

fn parse_u64_list(s: &str, what: &str) -> Result<Vec<u64>, String> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| parse_u64(x.trim(), what))
        .collect()
}

fn parse_usize_list(s: &str, what: &str) -> Result<Vec<usize>, String> {
    s.split(',')
        .filter(|x| !x.is_empty())
        .map(|x| parse_usize(x.trim(), what))
        .collect()
}

/// Read a JSON file. Rust-form inputs accept either a bare array or an
/// object wrapping it (e.g. `{"segments": [...]}`).
fn read_json_value(path: &str) -> Result<serde_json::Value, String> {
    let text = ali_studio::driver_common::read_text_capped(
        std::path::Path::new(path),
        ali_studio::driver_common::CAP_SPEC_JSON,
        "JSON file",
    )
    .map_err(|e| e.message())?;
    serde_json::from_str(&text).map_err(|e| format!("invalid JSON {path}: {e}"))
}

fn read_segments(path: &str) -> Result<Vec<TranscriptSegment>, String> {
    let v = read_json_value(path)?;
    let arr = v.get("segments").unwrap_or(&v).clone();
    serde_json::from_value(arr).map_err(|e| {
        format!("transcript JSON must be an array (or {{\"segments\":[...]}}) of {{start_ms,end_ms,text}}: {e}")
    })
}

fn read_words(path: &str) -> Result<Vec<Word>, String> {
    let v = read_json_value(path)?;
    let arr = v.get("words").unwrap_or(&v).clone();
    serde_json::from_value(arr).map_err(|e| {
        format!("words JSON must be an array (or {{\"words\":[...]}}) of {{start_ms,end_ms,text}}: {e}")
    })
}

fn read_takes(path: &str) -> Result<Vec<TakeCandidate>, String> {
    let v = read_json_value(path)?;
    let arr = v.get("takes").unwrap_or(&v).clone();
    serde_json::from_value(arr).map_err(|e| {
        format!("takes JSON must be an array (or {{\"takes\":[...]}}) of {{sentence_idx,start_ms,end_ms,word_count}}: {e}")
    })
}

/// Read a whole JSON file into a Rust-form request struct (round 2).
fn read_request<T: serde::de::DeserializeOwned>(path: &str, what: &str) -> Result<T, String> {
    let v = read_json_value(path)?;
    serde_json::from_value(v).map_err(|e| format!("{what}: invalid JSON: {e}"))
}

/// Print a serializable result as pretty JSON, or fall back to Debug.
fn print_json<T: serde::Serialize + std::fmt::Debug>(r: &T) -> i32 {
    println!(
        "{}",
        serde_json::to_string_pretty(r).unwrap_or_else(|_| format!("{r:?}"))
    );
    0
}

async fn run() -> i32 {
    let args: Vec<String> = std::env::args().collect();
    let engine = FfmpegEngine;
    let cmd = match args.get(1) {
        Some(c) => c.as_str(),
        None => {
            println!("{}", usage());
            return 0;
        }
    };
    match cmd {
        "help" | "--help" | "-h" => {
            println!("{}", usage());
            0
        }
        "mcp" => {
            // JSON-RPC MCP server on stdio (Agent N). Runs until stdin
            // closes (EOF); exit 0 on clean EOF.
            ali_studio::mcp::run_stdio_server(engine).await
        }
        "ui" => {
            // Launch sibling ali-studio-ui binary; honest MissingTool
            // (exit 2) when absent. No PATH fallback (version skew).
            let exe = std::env::var_os("ALI_STUDIO_UI_BIN").map(PathBuf::from).unwrap_or_else(|| {
                let name = if cfg!(windows) { "ali-studio-ui.exe" } else { "ali-studio-ui" };
                std::env::current_exe().ok()
                    .and_then(|e| e.parent().map(|d| d.join(name)))
                    .unwrap_or_else(|| PathBuf::from(name))
            });
            if !exe.is_file() {
                // No ali-studio-ui package exists in this workspace
                // (the egui GUI was never vendored), so do not tell
                // the user to cargo-build it: the graphical surface
                // is the unified web UI; ALI_STUDIO_UI_BIN remains
                // for an externally built GUI binary.
                eprintln!("FAIL ui: [missing_tool] GUI binary not found at {} — this build ships no desktop GUI; use the web UI instead (unified serve, then open /chat/), or set ALI_STUDIO_UI_BIN to an externally built GUI binary", exe.display());
                return 2;
            }
            match std::process::Command::new(&exe).args(&args[2..]).status() {
                Ok(st) => st.code().unwrap_or(2),
                Err(e) => { eprintln!("FAIL ui: [missing_tool] cannot launch {}: {e}", exe.display()); 2 }
            }
        }
        "doctor" => {
            // Release-readiness: expanded checks with fix hints
            // (ffmpeg/filters/encoders/fonts/disk/GPU/writable).
            println!("{PRODUCT_NAME} {VERSION} — doctor");
            let (checks, ffmpeg_ok) = ali_studio::doctor::doctor_report();
            for c in &checks {
                println!("  {}", c.line());
            }
            for line in engine.doctor().doctor_lines() {
                println!("  {line}");
            }
            if ffmpeg_ok {
                0
            } else {
                eprintln!("FAIL: ffmpeg/ffprobe not found on PATH");
                2
            }
        }
        "version" | "--version" | "-V" => {
            println!("{PRODUCT_NAME} {VERSION}");
            0
        }
        "settings" | "settings-path" | "settings-set" => {
            // i18n/theme round: ~/.ali-studio/settings.json
            // (ALI_STUDIO_SETTINGS overrides). Missing file =
            // defaults, labelled; corrupt/invalid refuses exit 2.
            let path = ali_studio::settings::settings_path();
            if cmd == "settings-path" {
                println!("{}", path.display());
                return 0;
            }
            let (mut settings, existed) = match ali_studio::settings::load_settings(&path) {
                Ok(v) => v,
                Err(e) => {
                    eprintln!("FAIL settings: [{}] {e}", e.mcp_kind());
                    return 2;
                }
            };
            if cmd == "settings-set" {
                let (Some(key), Some(value)) = (args.get(2), args.get(3)) else {
                    eprintln!("usage: ali-studio settings-set <language|theme|accent|ui_scale|high_contrast|rtl_panels|encoder|loudness_preset> <value>");
                    return 1;
                };
                if let Err(e) = settings.set_field(key, value) {
                    eprintln!("FAIL settings-set: [{}] {e}", e.mcp_kind());
                    return 2;
                }
                if let Err(e) = ali_studio::settings::save_settings(&path, &settings) {
                    eprintln!("FAIL settings-set: [{}] {e}", e.mcp_kind());
                    return 2;
                }
                println!("settings saved -> {}", path.display());
            } else if !existed {
                println!("(defaults — no settings file at {} yet)", path.display());
            }
            println!("{}", settings.to_json());
            0
        }
        "cache" | "cache-clear" | "cache-path" => {
            // Perf/cache: disk cache stats/clear (thumbnails,
            // waveforms, scopes, preview, render, proxy).
            if cmd == "cache-path" {
                match ali_studio::cache::cache_root() {
                    Some(p) => println!("{}", p.display()),
                    None => println!("(disabled: ALI_STUDIO_CACHE=off)"),
                }
                return 0;
            }
            if cmd == "cache-clear" {
                match ali_studio::cache::clear_cache(args.get(2).map(|s| s.as_str())) {
                    Ok(r) => {
                        println!(
                            "cache cleared{}: {} entries, {} bytes from {}",
                            r.kind.as_ref().map(|k| format!(" [{k}]")).unwrap_or_default(),
                            r.removed_entries, r.removed_bytes, r.root
                        );
                        0
                    }
                    Err(e) => {
                        eprintln!("FAIL cache-clear: [{}] {e}", ali_studio::mcp::error_kind(&e));
                        2
                    }
                }
            } else {
                let s = ali_studio::cache::cache_stats();
                println!(
                    "cache {} enabled={} entries={} bytes={} cap_bytes={}",
                    s.root, s.enabled, s.entries, s.total_bytes, s.cap_bytes
                );
                for (kind, n, bytes) in &s.by_kind {
                    println!("  {kind}: {n} entries, {bytes} bytes");
                }
                0
            }
        }
        "capture-devices" => {
            match ali_studio::capture::list_capture_devices() {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => { eprintln!("FAIL capture-devices: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "capture" => {
            // Capture round: consent-gated ffmpeg capture (not OBS).
            let kind = flag_value(&args, "--kind").unwrap_or_else(|| "screen".into());
            let duration_s: f64 = flag_value(&args, "--duration")
                .and_then(|v| v.parse().ok()).unwrap_or(0.0);
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("usage: ali-studio capture --kind screen|webcam|mic|screen_mic|webcam_mic --duration <s> --out <rec.mp4|rec.mkv> [--device D] [--audio-device D] [--width W --height H] [--fps N] --consent");
                return 1;
            };
            let req = ali_studio::capture::CaptureRequest {
                kind,
                device: flag_value(&args, "--device"),
                audio_device: flag_value(&args, "--audio-device"),
                width: flag_value(&args, "--width").and_then(|v| v.parse().ok()),
                height: flag_value(&args, "--height").and_then(|v| v.parse().ok()),
                fps: flag_value(&args, "--fps").and_then(|v| v.parse().ok()).unwrap_or(30),
                duration_ms: (duration_s * 1000.0).round() as u64,
                output,
                consent: has_flag(&args, "--consent"),
            };
            match ali_studio::capture::capture_plan(&req) {
                Err(e) => { eprintln!("FAIL capture: [{}] {e}", e.mcp_kind()); 2 }
                Ok(argv) if !req.consent => {
                    println!("Capture consent prompt — Ali Studio ffmpeg capture (not OBS) would run:");
                    println!("  {}", argv.join(" "));
                    println!("Nothing ran. Re-run with --consent to record.");
                    2
                }
                Ok(_) => match ali_studio::capture::run_capture(&req, None) {
                    Ok(r) => { print_json(&r); 0 }
                    Err(e) => { eprintln!("FAIL capture: [{}] {e}", e.mcp_kind()); 2 }
                },
            }
        }
        "svg-render" | "lottie-render-native" | "text-anim" => {
            use ali_studio::vector_motion as vm;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("usage: ali-studio {cmd} <in> --out <out.mp4|out.png> (text-anim: --text <text> --out <out>)");
                return 1;
            };
            let fps = flag_value(&args, "--fps").and_then(|v| v.parse().ok()).unwrap_or(30);
            let duration_ms = flag_value(&args, "--duration")
                .and_then(|v| v.parse::<f64>().ok())
                .map(|s| (s * 1000.0).round() as u64);
            if cmd == "text-anim" {
                let Some(text) = flag_value(&args, "--text") else {
                    eprintln!("usage: ali-studio text-anim --text <text> --out <out.mp4|out.png>");
                    return 1;
                };
                let req = vm::TextAnimRequest {
                    text,
                    output,
                    width: flag_value(&args, "--width").and_then(|v| v.parse().ok()).unwrap_or(1280),
                    height: flag_value(&args, "--height").and_then(|v| v.parse().ok()).unwrap_or(720),
                    fps,
                    duration_ms: duration_ms.unwrap_or(2000),
                    effect: flag_value(&args, "--effect").unwrap_or_else(|| "fade".into()),
                    color: flag_value(&args, "--color"),
                    background: flag_value(&args, "--background"),
                    font_size: flag_value(&args, "--font-size").and_then(|v| v.parse().ok()),
                    font_path: flag_value(&args, "--font"),
                    frames_dir: flag_value(&args, "--frames-dir"),
                };
                match vm::render_text_animation(&req) {
                    Ok(r) => { print_json(&r); 0 }
                    Err(e) => fail(e),
                }
            } else {
                let Some(source) = args.get(2).cloned() else {
                    eprintln!("usage: ali-studio {cmd} <in> --out <out.mp4|out.png>");
                    return 1;
                };
                let req = vm::VectorRequest {
                    source,
                    output,
                    width: flag_value(&args, "--width").and_then(|v| v.parse().ok()),
                    height: flag_value(&args, "--height").and_then(|v| v.parse().ok()),
                    fps,
                    duration_ms,
                    at_ms: flag_value(&args, "--at")
                        .and_then(|v| v.parse::<f64>().ok())
                        .map(|s| (s * 1000.0).round() as u64)
                        .unwrap_or(0),
                    background: flag_value(&args, "--background"),
                    frames_dir: flag_value(&args, "--frames-dir"),
                };
                let result = if cmd == "svg-render" {
                    vm::render_svg(&req)
                } else {
                    vm::render_lottie(&req)
                };
                match result {
                    Ok(r) => { print_json(&r); 0 }
                    Err(e) => fail(e),
                }
            }
        }
        "render-3d" | "text-3d" | "cube-3d" => {
            // 3D round: native Rust software rasteriser (no GPU).
            use ali_studio::scene3d as s3;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("usage: ali-studio {cmd} [<model.obj|model.gltf|model.glb>] --out <out.mp4|out.png>");
                return 1;
            };
            let f32_flag = |name: &str| flag_value(&args, name).and_then(|v| v.parse::<f32>().ok());
            let camera_keys: Vec<s3::CameraKey> = match flag_value(&args, "--camera-keys") {
                Some(path) => match std::fs::read_to_string(&path)
                    .map_err(|e| format!("{path}: {e}"))
                    .and_then(|t| serde_json::from_str(&t).map_err(|e| format!("{path}: {e}")))
                {
                    Ok(k) => k,
                    Err(e) => {
                        eprintln!("FAIL {cmd}: [input] camera keys: {e}");
                        return 2;
                    }
                },
                None => Vec::new(),
            };
            let (action, source, text) = match cmd {
                "text-3d" => {
                    let Some(text) = flag_value(&args, "--text") else {
                        eprintln!("usage: ali-studio text-3d --text <text> --out <out.mp4|out.png>");
                        return 1;
                    };
                    ("text".to_string(), None, Some(text))
                }
                "cube-3d" => ("cube".to_string(), None, None),
                _ => {
                    let Some(source) = args.get(2).cloned() else {
                        eprintln!("usage: ali-studio render-3d <model.obj|model.gltf|model.glb> --out <out.mp4|out.png>");
                        return 1;
                    };
                    let lower = source.to_ascii_lowercase();
                    let action = if lower.ends_with(".obj") {
                        "obj"
                    } else if lower.ends_with(".gltf") || lower.ends_with(".glb") {
                        "gltf"
                    } else {
                        eprintln!("FAIL {cmd}: [input] source must end .obj/.gltf/.glb: {source}");
                        return 2;
                    };
                    (action.to_string(), Some(source), None)
                }
            };
            let req = s3::Scene3dRequest {
                action,
                source,
                text,
                output,
                width: flag_value(&args, "--width").and_then(|v| v.parse().ok()).unwrap_or(1280),
                height: flag_value(&args, "--height").and_then(|v| v.parse().ok()).unwrap_or(720),
                fps: flag_value(&args, "--fps").and_then(|v| v.parse().ok()).unwrap_or(30),
                duration_ms: flag_value(&args, "--duration")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64)
                    .unwrap_or(3000),
                at_ms: flag_value(&args, "--at")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64)
                    .unwrap_or(0),
                background: flag_value(&args, "--background"),
                background_bottom: flag_value(&args, "--background-bottom"),
                color: flag_value(&args, "--color"),
                depth: f32_flag("--depth").unwrap_or(0.35),
                font_path: flag_value(&args, "--font"),
                shading: flag_value(&args, "--shading").unwrap_or_else(|| "flat".into()),
                orbit: !has_flag(&args, "--no-orbit"),
                azimuth_deg: f32_flag("--azimuth").unwrap_or(-35.0),
                elevation_deg: f32_flag("--elevation").unwrap_or(18.0),
                distance: f32_flag("--distance"),
                fov_deg: f32_flag("--fov").unwrap_or(40.0),
                spin_deg_per_sec: f32_flag("--spin").unwrap_or(0.0),
                camera_keys,
                light_dir: [-0.5, 0.8, 0.6],
                ambient: f32_flag("--ambient").unwrap_or(0.25),
                specular: f32_flag("--specular").unwrap_or(0.2),
                wireframe: has_flag(&args, "--wireframe"),
                shadow: !has_flag(&args, "--no-shadow"),
                cull_backfaces: !has_flag(&args, "--no-cull"),
                frames_dir: flag_value(&args, "--frames-dir"),
            };
            match s3::render_3d(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
                "vfx" => {
            // Particles/VFX round: native Rust CPU sim + pixel
            // passes, deterministic seed, no GPU/browser.
            use ali_studio::vfx as fx;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            let (Some(action), Some(output)) =
                (args.get(2).cloned(), flag_value(&args, "--out"))
            else {
                eprintln!("usage: ali-studio vfx <particles|light-leak|flare|glitch|rgb-split|scanlines|vhs|film-grain|speed-lines> --out <out.mp4|out.webm|out.mov|out.png> [--preset fire|sparkles|snow|confetti] [--source clip] [--transparent]");
                return 1;
            };
            let f32_flag = |name: &str| flag_value(&args, name).and_then(|v| v.parse::<f32>().ok());
            let emitter_keys: Vec<fx::EmitterKey> = match flag_value(&args, "--emitter-keys") {
                Some(path) => match std::fs::read_to_string(&path)
                    .map_err(|e| format!("{path}: {e}"))
                    .and_then(|t| serde_json::from_str(&t).map_err(|e| format!("{path}: {e}")))
                {
                    Ok(k) => k,
                    Err(e) => {
                        eprintln!("FAIL {cmd}: [input] emitter keys: {e}");
                        return 2;
                    }
                },
                None => Vec::new(),
            };
            let req = fx::VfxRequest {
                action,
                preset: flag_value(&args, "--preset").unwrap_or_else(|| "fire".into()),
                source: flag_value(&args, "--source"),
                output,
                width: flag_value(&args, "--width").and_then(|v| v.parse().ok()).unwrap_or(1280),
                height: flag_value(&args, "--height").and_then(|v| v.parse().ok()).unwrap_or(720),
                fps: flag_value(&args, "--fps").and_then(|v| v.parse().ok()).unwrap_or(30),
                duration_ms: flag_value(&args, "--duration")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64)
                    .unwrap_or(3000),
                at_ms: flag_value(&args, "--at")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64)
                    .unwrap_or(0),
                background: flag_value(&args, "--background"),
                transparent: has_flag(&args, "--transparent"),
                seed: flag_value(&args, "--seed").and_then(|v| v.parse().ok()).unwrap_or(42),
                intensity: f32_flag("--intensity").unwrap_or(1.0),
                count: flag_value(&args, "--count").and_then(|v| v.parse().ok()).unwrap_or(0),
                gravity: f32_flag("--gravity"),
                wind: [f32_flag("--wind-x").unwrap_or(0.0), f32_flag("--wind-y").unwrap_or(0.0)],
                emitter_keys,
                color: flag_value(&args, "--color"),
                frames_dir: flag_value(&args, "--frames-dir"),
            };
            match fx::render_vfx(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "audio-synth" => {
            // Audio-synth round: native Rust DSP music/SFX/
            // metronome + ffmpeg voice effects, no weights.
            use ali_studio::audio_synth as au;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            let (Some(action), Some(output)) =
                (args.get(2).cloned(), flag_value(&args, "--out"))
            else {
                eprintln!("usage: ali-studio audio-synth <music|sfx|voice|metronome> --out <out.wav|out.mp3> [--mood calm|epic|happy|dark] [--preset whoosh|pop|click|riser|impact|notification|pitch|robot|echo|telephone] [--source voice.wav] [--bpm N] [--key Am] [--duration <s>]");
                return 1;
            };
            let f32_flag = |name: &str| flag_value(&args, name).and_then(|v| v.parse::<f32>().ok());
            let req = au::AudioSynthRequest {
                action,
                output,
                source: flag_value(&args, "--source"),
                mood: flag_value(&args, "--mood").unwrap_or_else(|| "calm".into()),
                preset: flag_value(&args, "--preset").unwrap_or_default(),
                bpm: f32_flag("--bpm").unwrap_or(0.0),
                key: flag_value(&args, "--key").unwrap_or_default(),
                duration_ms: flag_value(&args, "--duration")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64)
                    .unwrap_or(0),
                seed: flag_value(&args, "--seed").and_then(|v| v.parse().ok()).unwrap_or(42),
                intensity: f32_flag("--intensity").unwrap_or(1.0),
                semitones: f32_flag("--semitones").unwrap_or(0.0),
                echo_delay_ms: flag_value(&args, "--echo-delay-ms").and_then(|v| v.parse().ok()).unwrap_or(180),
                echo_decay: f32_flag("--echo-decay").unwrap_or(0.35),
                bars: flag_value(&args, "--bars").and_then(|v| v.parse().ok()).unwrap_or(0),
                beats_per_bar: flag_value(&args, "--beats-per-bar").and_then(|v| v.parse().ok()).unwrap_or(4),
                count_in_bars: flag_value(&args, "--count-in-bars").and_then(|v| v.parse().ok()).unwrap_or(0),
                count_in_only: has_flag(&args, "--count-in-only"),
            };
            match au::render_audio_synth(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "photo" => {
            // Photo round: slideshow/collage/before-after/
            // beat-sync/parallax/orient, EXIF parsed in Rust.
            use ali_studio::photo as ph;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            let (Some(action), Some(output)) =
                (args.get(2).cloned(), flag_value(&args, "--out"))
            else {
                eprintln!("usage: ali-studio photo <slideshow|collage|before-after|beat-sync|parallax|orient> --out <out.mp4|out.png> [photo1 photo2 ...] [--before a --after b] [--source p --depth-map d] [--music m]");
                return 1;
            };
            // Positional photos: args after the action that are
            // not flags or flag values.
            const VALUE_FLAGS: &[&str] = &[
                "--out", "--before", "--after", "--source", "--depth-map",
                "--music", "--width", "--height", "--fps", "--duration",
                "--transition-ms", "--transition", "--motion", "--zoom",
                "--fit", "--background", "--cols", "--rows", "--gap",
                "--slider-direction", "--sweep", "--before-label",
                "--after-label", "--font", "--beats-per-photo",
                "--strength", "--parallax-direction",
            ];
            let mut photos: Vec<String> = Vec::new();
            let mut i = 3;
            while i < args.len() {
                let a = &args[i];
                if VALUE_FLAGS.contains(&a.as_str()) {
                    i += 2;
                } else if a.starts_with("--") {
                    i += 1;
                } else {
                    photos.push(a.clone());
                    i += 1;
                }
            }
            let f32_flag = |name: &str| flag_value(&args, name).and_then(|v| v.parse::<f32>().ok());
            let u32_flag = |name: &str, d: u32| flag_value(&args, name).and_then(|v| v.parse().ok()).unwrap_or(d);
            let req = ph::PhotoRequest {
                action: action.clone(),
                output,
                photos,
                before: flag_value(&args, "--before"),
                after: flag_value(&args, "--after"),
                source: flag_value(&args, "--source"),
                depth_map: flag_value(&args, "--depth-map"),
                music: flag_value(&args, "--music"),
                width: u32_flag("--width", 1280),
                height: u32_flag("--height", 720),
                fps: u32_flag("--fps", 30),
                duration_ms: flag_value(&args, "--duration")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64)
                    .unwrap_or(0),
                transition_ms: flag_value(&args, "--transition-ms")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(match action.as_str() {
                        "slideshow" => 500,
                        "beat-sync" => 250,
                        _ => 0,
                    }),
                transition: flag_value(&args, "--transition").unwrap_or_else(|| "fade".into()),
                ken_burns: !has_flag(&args, "--no-ken-burns"),
                motion: flag_value(&args, "--motion").unwrap_or_else(|| "auto".into()),
                zoom: f32_flag("--zoom").unwrap_or(1.15),
                fit: flag_value(&args, "--fit").unwrap_or_else(|| "cover".into()),
                background: flag_value(&args, "--background").unwrap_or_else(|| "101018".into()),
                cols: u32_flag("--cols", 0),
                rows: u32_flag("--rows", 0),
                gap_px: u32_flag("--gap", 8),
                slider_direction: flag_value(&args, "--slider-direction")
                    .unwrap_or_else(|| "horizontal".into()),
                sweep: flag_value(&args, "--sweep").unwrap_or_else(|| "ping-pong".into()),
                before_label: flag_value(&args, "--before-label").unwrap_or_default(),
                after_label: flag_value(&args, "--after-label").unwrap_or_default(),
                font_path: flag_value(&args, "--font"),
                beats_per_photo: u32_flag("--beats-per-photo", 2),
                cycle: !has_flag(&args, "--no-cycle"),
                strength_px: f32_flag("--strength").unwrap_or(24.0),
                parallax_direction: flag_value(&args, "--parallax-direction")
                    .unwrap_or_else(|| "horizontal".into()),
                apply_exif: !has_flag(&args, "--no-exif"),
            };
            match ph::render_photo(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "social" => {
            // Social round: safe zones / caption pack / hooks /
            // progress bar / loop point / thumbnail A/B / draft.
            use ali_studio::social as so;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{kind}] {e}", kind = e.mcp_kind());
                2
            };
            let Some(action) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio social <safe-zone|captions|hook|progress-bar|loop-detect|thumbnails|draft> [--source clip.mp4] [--out out] [--platform tiktok] [--style hormozi] [--srt subs.srt] [--text headline] [--template question] [--transcript text]");
                return 1;
            };
            let u32_flag = |name: &str| flag_value(&args, name)
                .and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
            let req = so::SocialRequest {
                action,
                source: flag_value(&args, "--source"),
                output: flag_value(&args, "--out").unwrap_or_default(),
                platform: flag_value(&args, "--platform").unwrap_or_else(|| "tiktok".into()),
                style: flag_value(&args, "--style").unwrap_or_else(|| "hormozi".into()),
                srt_path: flag_value(&args, "--srt"),
                cues: Vec::new(),
                words: Vec::new(),
                text: flag_value(&args, "--text").unwrap_or_default(),
                template: flag_value(&args, "--template").unwrap_or_else(|| "question".into()),
                duration_ms: flag_value(&args, "--duration")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64).unwrap_or(0),
                color: flag_value(&args, "--color").unwrap_or_else(|| "FFE600".into()),
                bar_height: u32_flag("--bar-height"),
                variants: u32_flag("--variants"),
                transcript: flag_value(&args, "--transcript").unwrap_or_default(),
                transcript_path: flag_value(&args, "--transcript-file"),
                language: flag_value(&args, "--language").unwrap_or_else(|| "auto".into()),
                font_path: flag_value(&args, "--font"),
                width: u32_flag("--width"),
                height: u32_flag("--height"),
                at_ms: flag_value(&args, "--at")
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|s| (s * 1000.0).round() as u64).unwrap_or(0),
            };
            match so::run_social(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "qc" => {
            // QC round: delivery checker + optional auto-fix.
            use ali_studio::qc as q;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{kind}] {e}", kind = e.mcp_kind());
                2
            };
            let Some(action) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio qc <check|fix> --source clip.mp4 [--out report.json|fixed.mp4] [--preset youtube|tv|podcast|social] [--srt subs.srt]");
                return 1;
            };
            let f64_flag = |name: &str| flag_value(&args, name)
                .and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            let req = q::QcRequest {
                action,
                source: flag_value(&args, "--source"),
                output: flag_value(&args, "--out").unwrap_or_default(),
                preset: flag_value(&args, "--preset").unwrap_or_else(|| "youtube".into()),
                target_lufs: f64_flag("--target-lufs"),
                true_peak_db: f64_flag("--true-peak"),
                srt_path: flag_value(&args, "--srt"),
                language: flag_value(&args, "--language").unwrap_or_else(|| "auto".into()),
                platform: flag_value(&args, "--platform").unwrap_or_default(),
                caption_y: f64_flag("--caption-y"),
                min_span_ms: flag_value(&args, "--min-span-ms")
                    .and_then(|v| v.parse::<u64>().ok()).unwrap_or(0),
                fix_trim: !has_flag(&args, "--no-trim"),
                fix_loudness: !has_flag(&args, "--no-loudness"),
            };
            match q::run_qc(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "archive" => {
            // Archive round: .alipack bundle/snapshots/diff/consolidate.
            use ali_studio::archive as ar;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{kind}] {e}", kind = e.mcp_kind());
                2
            };
            let Some(action) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio archive <pack|unpack|verify|list|snapshot|snapshots|diff|consolidate|checksum> [--project in.aliproject] [--pack bundle.alipack] [--out bundle.alipack|dir]");
                return 1;
            };
            let extra_files: Vec<String> = args.iter().enumerate()
                .filter(|(_, a)| *a == "--extra")
                .filter_map(|(i, _)| args.get(i + 1).cloned())
                .collect();
            let req = ar::ArchiveRequest {
                action,
                project_path: flag_value(&args, "--project").unwrap_or_default(),
                pack_path: flag_value(&args, "--pack").unwrap_or_default(),
                output: flag_value(&args, "--out").unwrap_or_default(),
                other_project_path: flag_value(&args, "--other").unwrap_or_default(),
                snapshot_dir: flag_value(&args, "--snapshot-dir").unwrap_or_default(),
                snapshot_name: flag_value(&args, "--name").unwrap_or_default(),
                extra_files,
                allow_missing: has_flag(&args, "--allow-missing"),
                overwrite: has_flag(&args, "--overwrite"),
                trim: !has_flag(&args, "--no-trim"),
                handles_ms: flag_value(&args, "--handles-ms")
                    .and_then(|v| v.parse::<u64>().ok()).unwrap_or(1000),
            };
            match ar::run_archive(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "draw-anim" => {
            // Multi-round A: drawing / frame animation. Spec JSON
            // is a DrawRequest (or a bare DrawProject with --project);
            // `demo` renders the procedural bouncing-ball project.
            use ali_studio::draw_anim as da;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{kind}] {e}", kind = e.mcp_kind());
                2
            };
            let Some(action) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio draw-anim <render|frames|frame-png|shape-render|validate|demo> [--spec draw.json | --project draw-project.json] [--out out.mp4|out.png|dir] [--frames-dir dir] [--audio a.wav] [--frame N] [--onion] [--shape pencil2d] [--keep-frames]");
                return 1;
            };
            let mut req: da::DrawRequest = if action == "demo" {
                da::DrawRequest {
                    action: "render".into(),
                    project: Some(da::demo_project()),
                    ..Default::default()
                }
            } else if let Some(spec) = flag_value(&args, "--spec") {
                match read_request::<da::DrawRequest>(&spec, "draw-anim spec") {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("FAIL {cmd}: [input] {e}");
                        return 2;
                    }
                }
            } else {
                da::DrawRequest::default()
            };
            if action != "demo" {
                req.action = action.clone();
            }
            if let Some(p) = flag_value(&args, "--project") {
                req.project_path = p;
                req.project = None;
            }
            if let Some(o) = flag_value(&args, "--out") {
                req.output = o;
            }
            if let Some(d) = flag_value(&args, "--frames-dir") {
                req.frames_dir = d;
            }
            if let Some(a) = flag_value(&args, "--audio") {
                req.audio_path = Some(a);
            }
            if let Some(f) = flag_value(&args, "--frame").and_then(|v| v.parse().ok()) {
                req.frame = f;
            }
            if has_flag(&args, "--onion") {
                req.onion = true;
            }
            if let Some(sh) = flag_value(&args, "--shape") {
                req.shape = sh;
            }
            if has_flag(&args, "--keep-frames") {
                req.keep_frames = true;
            }
            if action == "demo" && !req.shape.is_empty() {
                req.action = "shape-render".into();
                if req.shape_spec.is_none() {
                    req.shape_spec = Some(serde_json::json!({
                        "review_score": 9, "preset": "camera-field"
                    }));
                }
            }
            if action == "demo" && req.output.is_empty() {
                req.output = "ali-studio-draw-demo.mp4".into();
            }
            match da::run_draw(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "node-graph" => {
            // Multi-round B: node graph validate/run.
            use ali_studio::node_graph as ng;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{kind}] {e}", kind = e.mcp_kind());
                2
            };
            let Some(action) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio node-graph <validate|run> [--spec graph.json | --project in.aliproject] [--work-dir dir]");
                return 1;
            };
            let mut req: ng::NodeGraphRequest = if let Some(spec) = flag_value(&args, "--spec") {
                match read_request::<ng::NodeGraphRequest>(&spec, "node-graph spec") {
                    Ok(r) => r,
                    Err(e) => {
                        eprintln!("FAIL {cmd}: [input] {e}");
                        return 2;
                    }
                }
            } else {
                ng::NodeGraphRequest::default()
            };
            if let Some(p) = flag_value(&args, "--project") {
                req.project_path = p;
            }
            if let Some(d) = flag_value(&args, "--work-dir") {
                req.work_dir = d;
            }
            req.execute_real = match action.as_str() {
                "validate" => false,
                "run" => true,
                other => {
                    eprintln!("usage: ali-studio node-graph <validate|run> (got {other:?})");
                    return 1;
                }
            };
            match ng::run_node_graph(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => fail(e),
            }
        }
        "script" => {
            // Multi-round C: sandboxed rhai automation.
            use ali_studio::script as sc;
            let mut req = sc::ScriptRequest::default();
            match args.get(2) {
                Some(f) if !f.starts_with("--") => req.script_file = f.clone(),
                _ => {}
            }
            if let Some(v) = flag_value(&args, "--source") { req.source = v; }
            if let Some(v) = flag_value(&args, "--project") { req.project_path = v; }
            if let Some(v) = flag_value(&args, "--out-project") { req.out_project_path = v; }
            if let Some(v) = flag_value(&args, "--queue") { req.queue_path = v; }
            if let Some(v) = flag_value(&args, "--timeout-ms") {
                req.timeout_ms = v.parse().unwrap_or(0);
            }
            req.dry_run = !has_flag(&args, "--apply");
            if req.source.is_empty() && req.script_file.is_empty() {
                eprintln!("usage: ali-studio script <file.rhai> [--project in.aliproject] [--out-project out.aliproject] [--queue queue.json] [--apply] [--timeout-ms N]  (default dry-run; --apply writes out-project only)");
                return 1;
            }
            match sc::run_script(&req) {
                Ok(r) => { print_json(&r); 0 }
                Err(e) => {
                    eprintln!("FAIL {cmd}: [{kind}] {e}", kind = e.mcp_kind());
                    2
                }
            }
        }
        "grade" | "restore" | "video360" | "tracker" | "object-remove" | "green-screen" | "hdr" | "retime" | "scale" | "podcast" | "tutorial" | "dataviz" | "map-route" | "lyric-video" | "sports" | "whiteboard" | "meme" | "tour" | "event" | "news" | "education" | "gaming" | "cooking" | "fitness" | "subtitle-edit" | "color-match" | "export-farm" | "privacy" | "visualizer" | "intro-outro" | "stopmotion" | "timelapse" | "docscan" | "music-video" | "interview" | "travel-vlog" | "anim-studio" | "comic" | "audiobook" | "live-stream" | "repair" | "library" | "presentation" | "kids-story" | "ad-product" | "documentary" | "music-practice" | "language" | "shop-live" | "sermon" | "security-cam" | "karaoke-party" | "weather-cards" | "family-archive" | "code-tutorial" | "finance" | "health" | "virtual-bg" | "product-spin" | "event-promo" => {
            // Multi-round-2 D/E/F: colour grading, audio
            // restoration, 360 video. --spec JSON merges under
            // explicit flags.
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            let Some(action) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio {cmd} <action> --source <file> [--out <file>] [--spec spec.json] (see --help)");
                return 1;
            };
            let spec_json: Option<serde_json::Value> = match flag_value(&args, "--spec") {
                Some(p) => match std::fs::read_to_string(&p)
                    .map_err(|e| e.to_string())
                    .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).map_err(|e| e.to_string()))
                {
                    Ok(mut v) => {
                        if let Some(obj) = v.as_object_mut() {
                            obj.entry("action").or_insert_with(|| serde_json::Value::String(action.clone()));
                        }
                        Some(v)
                    }
                    Err(e) => {
                        eprintln!("FAIL {cmd}: [input] --spec {p}: {e}");
                        return 2;
                    }
                },
                None => None,
            };
            let f64_flag = |name: &str| flag_value(&args, name).and_then(|v| v.parse::<f64>().ok());
            let triple = |name: &str| -> Option<[f64; 3]> {
                let v = flag_value(&args, name)?;
                let parts: Vec<f64> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                if parts.len() == 3 { Some([parts[0], parts[1], parts[2]]) } else { None }
            };
            match cmd {
                "grade" => {
                    use ali_studio::grade as g;
                    let mut req: g::GradeRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--reference") { req.reference = Some(v); }
                    if let Some(v) = triple("--lift") { req.lift = v; }
                    if let Some(v) = triple("--gamma") { req.gamma = v; }
                    if let Some(v) = triple("--gain") { req.gain = v; }
                    if let Some(v) = f64_flag("--saturation") { req.saturation = v; }
                    if let Some(v) = f64_flag("--strength") { req.strength = v; }
                    if let Some(v) = flag_value(&args, "--lut-size") { req.lut_size = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--at") { req.at_ms = (v * 1000.0).round() as u64; }
                    match g::run_grade(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "restore" => {
                    use ali_studio::restore as rs;
                    let mut req: rs::RestoreRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = f64_flag("--hum-hz") { req.hum_hz = v; }
                    if let Some(v) = f64_flag("--nr-db") { req.nr_db = v; }
                    if let Some(v) = flag_value(&args, "--preset") { req.preset = v; }
                    if let Some(v) = flag_value(&args, "--steps") {
                        req.steps = v.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
                    }
                    if let Some(v) = f64_flag("--target-lufs") { req.target_lufs = v; }
                    match rs::run_restore(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "tracker" => {
                    use ali_studio::tracker as tr;
                    let mut req: tr::TrackerRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    // Repeatable --point x,y
                    let mut pts: Vec<tr::TrackPoint> = Vec::new();
                    for i in 0..args.len() {
                        if args[i] == "--point" {
                            if let Some(v) = args.get(i + 1) {
                                let parts: Vec<f64> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                                if parts.len() == 2 {
                                    pts.push(tr::TrackPoint { x: parts[0], y: parts[1] });
                                }
                            }
                        }
                    }
                    if !pts.is_empty() { req.points = pts; }
                    if let Some(v) = flag_value(&args, "--patch") { req.patch = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--radius") { req.search_radius = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--min-confidence") { req.min_confidence = v; }
                    if has_flag(&args, "--update-template") { req.update_template = true; }
                    if let Some(v) = flag_value(&args, "--overlay") { req.overlay_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--overlay-width") { req.overlay_width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--text") { req.text = v; }
                    if let Some(v) = f64_flag("--text-size") { req.text_size = v; }
                    if let Some(v) = flag_value(&args, "--color") { req.color = v; }
                    if let Some(v) = f64_flag("--offset-x") { req.offset_x = v; }
                    if let Some(v) = f64_flag("--offset-y") { req.offset_y = v; }
                    if has_flag(&args, "--marker") { req.marker = true; }
                    if has_flag(&args, "--show-occluded") { req.show_occluded = true; }
                    if let Some(v) = f64_flag("--smooth") { req.smooth = v; }
                    if let Some(v) = f64_flag("--zoom") { req.zoom = v; }
                    match tr::run_tracker(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "object-remove" => {
                    use ali_studio::inpaint as ip;
                    let mut req: ip::InpaintRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--mask") {
                        let parts: Vec<f64> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                        if parts.len() == 4 {
                            req.mask_x = parts[0];
                            req.mask_y = parts[1];
                            req.mask_w = parts[2];
                            req.mask_h = parts[3];
                        }
                    }
                    if let Some(v) = flag_value(&args, "--mask-kind") { req.mask_kind = v; }
                    if let Some(v) = flag_value(&args, "--mask-path") { req.mask_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--method") { req.method = v; }
                    if let Some(v) = flag_value(&args, "--feather") { req.feather = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--point") {
                        let parts: Vec<f64> = v.split(',').filter_map(|p| p.trim().parse().ok()).collect();
                        if parts.len() == 2 {
                            req.point = Some(ali_studio::tracker::TrackPoint { x: parts[0], y: parts[1] });
                        }
                    }
                    match ip::run_inpaint(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "green-screen" => {
                    use ali_studio::greenscreen as gs;
                    let mut req: gs::GreenscreenRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--plate") { req.plate_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--key-color") { req.key_color = v; }
                    if let Some(v) = flag_value(&args, "--key-type") { req.key_type = v; }
                    if let Some(v) = f64_flag("--similarity") { req.similarity = v; }
                    if let Some(v) = f64_flag("--blend") { req.blend = v; }
                    if let Some(v) = f64_flag("--despill") { req.despill = v; }
                    if let Some(v) = flag_value(&args, "--choke") { req.choke = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--feather") { req.feather = v; }
                    if let Some(v) = f64_flag("--light-wrap") { req.light_wrap = v; }
                    if let Some(v) = f64_flag("--blur-sigma") { req.blur_sigma = v; }
                    if let Some(v) = f64_flag("--sample-x") { req.sample_x = v; }
                    if let Some(v) = f64_flag("--sample-y") { req.sample_y = v; }
                    match gs::run_greenscreen(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "hdr" => {
                    use ali_studio::hdr as h;
                    let mut req: h::HdrRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--algorithm") { req.algorithm = v; }
                    if let Some(v) = f64_flag("--peak-nits") { req.peak_nits = v; }
                    if let Some(v) = f64_flag("--desat") { req.desat = v; }
                    if let Some(v) = flag_value(&args, "--transfer") { req.transfer = v; }
                    if let Some(v) = f64_flag("--expansion") { req.expansion = v; }
                    if let Some(v) = f64_flag("--at") { req.at_ms = (v * 1000.0).round() as u64; }
                    if has_flag(&args, "--force") { req.force = true; }
                    match h::run_hdr(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "retime" => {
                    use ali_studio::retime as rt;
                    let mut req: rt::RetimeRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = f64_flag("--speed") { req.speed = v; }
                    if let Some(v) = f64_flag("--target-fps") { req.target_fps = v; }
                    if let Some(v) = flag_value(&args, "--mode") { req.mode = v; }
                    if let Some(v) = flag_value(&args, "--mc-mode") { req.mc_mode = v; }
                    if let Some(v) = flag_value(&args, "--me-mode") { req.me_mode = v; }
                    if let Some(v) = flag_value(&args, "--search-param") { req.search_param = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--no-scene-detect") { req.scene_detect = Some(false); }
                    if let Some(v) = flag_value(&args, "--blend-frames") { req.blend_frames = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--interval") { req.interval = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--stabilise") { req.stabilise = v; }
                    if let Some(v) = flag_value(&args, "--stabilize") { req.stabilise = v; }
                    if let Some(v) = f64_flag("--zoom") { req.zoom = v; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio = v; }
                    match rt::run_retime(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "scale" => {
                    use ali_studio::scale as sc;
                    let mut req: sc::ScaleRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--scale") { req.scale = v; }
                    if let Some(v) = flag_value(&args, "--algorithm") { req.algorithm = v; }
                    if let Some(v) = f64_flag("--sharpen") { req.sharpen = v; }
                    if let Some(v) = flag_value(&args, "--denoise") { req.denoise = v; }
                    if let Some(v) = f64_flag("--denoise-strength") { req.denoise_strength = v; }
                    if let Some(v) = flag_value(&args, "--pad-color") { req.pad_color = v; }
                    if let Some(v) = f64_flag("--blur-sigma") { req.blur_sigma = v; }
                    if let Some(v) = f64_flag("--darken") { req.darken = v; }
                    match sc::run_scale(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }

                "podcast" => {
                    use ali_studio::podcast as pod;
                    let mut req: pod::PodcastRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    // Repeatable --track path
                    let mut tracks: Vec<pod::PodcastTrack> = Vec::new();
                    for i in 0..args.len() {
                        if args[i] == "--track" {
                            if let Some(v) = args.get(i + 1) {
                                tracks.push(pod::PodcastTrack { path: v.clone(), ..Default::default() });
                            }
                        }
                    }
                    if !tracks.is_empty() { req.tracks = tracks; }
                    if has_flag(&args, "--align") { req.align = true; }
                    if let Some(v) = f64_flag("--target-lufs") { req.target_lufs = v; }
                    if let Some(v) = flag_value(&args, "--cover") { req.cover = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subtitle") { req.subtitle = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--color") { req.color = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--auto-chapters") { req.auto_chapters = true; }
                    if has_flag(&args, "--remove-fillers") { req.remove_fillers = true; }
                    if let Some(v) = flag_value(&args, "--max-gap-ms") { req.max_gap_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--silence-db") { req.silence_db = v; }
                    if let Some(v) = flag_value(&args, "--min-silence-ms") { req.min_silence_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--min-chapter-ms") { req.min_chapter_ms = v.parse().unwrap_or(0); }
                    match pod::run_podcast(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "tutorial" => {
                    use ali_studio::tutorial as tut;
                    let mut req: tut::TutorialRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--color") { req.color = v; }
                    if let Some(v) = flag_value(&args, "--cursor-radius") { req.cursor_radius = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--click-ms") { req.click_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--max-width") { req.max_width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--max-height") { req.max_height = v.parse().unwrap_or(0); }
                    match tut::run_tutorial(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "dataviz" => {
                    use ali_studio::dataviz as dv;
                    let mut req: dv::DatavizRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--csv") { req.csv_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--json") { req.json_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subtitle") { req.subtitle = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--background") { req.background = v; }
                    if has_flag(&args, "--transparent") { req.transparent = true; }
                    if let Some(v) = flag_value(&args, "--alpha-codec") { req.alpha_codec = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    if let Some(v) = flag_value(&args, "--prefix") { req.prefix = v; }
                    if let Some(v) = flag_value(&args, "--suffix") { req.suffix = v; }
                    if let Some(v) = flag_value(&args, "--decimals") { req.decimals = v.parse().unwrap_or(0); }
                    match dv::run_dataviz(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "map-route" => {
                    use ali_studio::map_route as mr;
                    let mut req: mr::MapRouteRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--gpx") { req.gpx_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--geojson") { req.geojson_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subtitle") { req.subtitle = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--route-color") { req.route_color = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--follow") { req.follow = true; }
                    if let Some(v) = f64_flag("--follow-zoom") { req.follow_zoom = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    match mr::run_map_route(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "lyric-video" => {
                    use ali_studio::lyric_video as lv;
                    let mut req: lv::LyricRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--srt") { req.srt_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--lrc") { req.lrc_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--background") { req.background = v; }
                    if let Some(v) = flag_value(&args, "--accent") { req.accent_color = v; }
                    if let Some(v) = f64_flag("--bpm") { req.bpm = v; }
                    if let Some(v) = flag_value(&args, "--bars") { req.bars = v.parse().unwrap_or(0); }
                    match lv::run_lyric_video(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "sports" => {
                    use ali_studio::sports as sp;
                    let mut req: sp::SportsRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--max-width") { req.max_width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--max-height") { req.max_height = v.parse().unwrap_or(0); }
                    match sp::run_sports(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "whiteboard" => {
                    use ali_studio::whiteboard as wb;
                    let mut req: wb::WhiteboardRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--svg") { req.svg_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--image") { req.image_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--text") { req.text = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--board") { req.board = v; }
                    if has_flag(&args, "--no-hand") { req.hand = false; }
                    if has_flag(&args, "--keep") { req.keep_previous = true; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--draw-ms") { req.draw_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--hold-ms") { req.hold_ms = v.parse().unwrap_or(0); }
                    match wb::run_whiteboard(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "meme" => {
                    use ali_studio::meme as mm;
                    let mut req: mm::MemeRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--second") { req.second_source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--top") { req.top_text = v; }
                    if let Some(v) = flag_value(&args, "--bottom") { req.bottom_text = v; }
                    if let Some(v) = flag_value(&args, "--caption") { req.caption_text = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.caption_style = v; }
                    if let Some(v) = flag_value(&args, "--layout") { req.layout = v; }
                    if let Some(v) = flag_value(&args, "--pip") { req.pip_position = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    match mm::run_meme(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "tour" => {
                    use ali_studio::tour as tr;
                    let mut req: tr::TourRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    // repeatable --photo
                    let mut photos: Vec<tr::TourPhoto> = Vec::new();
                    let mut i = 0;
                    while i < args.len() {
                        if args[i] == "--photo" {
                            if let Some(p) = args.get(i + 1) {
                                photos.push(tr::TourPhoto { path: p.clone(), ..Default::default() });
                            }
                        }
                        i += 1;
                    }
                    if !photos.is_empty() { req.photos = photos; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subtitle") { req.subtitle = v; }
                    if let Some(v) = flag_value(&args, "--price") { req.price = v; }
                    if let Some(v) = flag_value(&args, "--currency") { req.currency = v; }
                    if let Some(v) = flag_value(&args, "--contact") { req.contact = v; }
                    if let Some(v) = flag_value(&args, "--floorplan") { req.floorplan_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--photo-ms") { req.photo_ms = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match tr::run_tour(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }

                "event" => {
                    use ali_studio::event as ev;
                    let mut req: ev::EventRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    let mut photos: Vec<ev::EventPhoto> = Vec::new();
                    let mut i = 0;
                    while i < args.len() {
                        if args[i] == "--photo" {
                            if let Some(p) = args.get(i + 1) {
                                photos.push(ev::EventPhoto { path: p.clone(), ..Default::default() });
                            }
                        }
                        i += 1;
                    }
                    if !photos.is_empty() { req.photos = photos; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subtitle") { req.subtitle = v; }
                    if let Some(v) = flag_value(&args, "--date") { req.date = v; }
                    if let Some(v) = flag_value(&args, "--venue") { req.venue = v; }
                    if let Some(v) = flag_value(&args, "--thanks") { req.thanks = v; }
                    if let Some(v) = flag_value(&args, "--speech") { req.speech_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--target-ms") { req.target_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--photo-ms") { req.photo_ms = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ev::run_event(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "news" => {
                    use ali_studio::news as nw;
                    let mut req: nw::NewsRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--second") { req.second_source = Some(v); }
                    if let Some(v) = flag_value(&args, "--channel") { req.channel = v; }
                    if let Some(v) = flag_value(&args, "--headline") { req.headline = v; }
                    if let Some(v) = flag_value(&args, "--name") { req.name = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--location") { req.location = v; }
                    if let Some(v) = flag_value(&args, "--left-name") { req.left_name = v; }
                    if let Some(v) = flag_value(&args, "--right-name") { req.right_name = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match nw::run_news(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "education" => {
                    use ali_studio::education as ed;
                    let mut req: ed::EducationRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--worksheet") { req.worksheet_output = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subject") { req.subject = v; }
                    if let Some(v) = flag_value(&args, "--countdown") { req.countdown_s = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ed::run_education(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }

                "gaming" => {
                    use ali_studio::gaming as gm;
                    let mut req: gm::GamingRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--facecam") { req.facecam = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--player") { req.player = v; }
                    if let Some(v) = flag_value(&args, "--game") { req.game = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--facecam-position") { req.facecam_position = v; }
                    if has_flag(&args, "--beat-sync") { req.beat_sync = true; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match gm::run_gaming(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "cooking" => {
                    use ali_studio::cooking as ck;
                    let mut req: ck::CookingRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ck::run_cooking(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "fitness" => {
                    use ali_studio::fitness as ft;
                    let mut req: ft::FitnessRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--rounds") { req.rounds = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--rest") { req.rest_s = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--prepare") { req.prepare_s = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ft::run_fitness(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "subtitle-edit" => {
                    use ali_studio::subtitle_editor as se;
                    let mut req: se::SubtitleEditRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--input") { req.input = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--media") { req.media_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--lang") { req.language = v; }
                    if let Some(v) = flag_value(&args, "--snap-window") { req.snap_window_ms = v.parse().unwrap_or(0); }
                    match se::run_subtitle_edit(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "color-match" => {
                    use ali_studio::color_match as cm;
                    let mut req: cm::ColorMatchRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--reference") { req.reference = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = f64_flag("--strength") { req.strength = v; }
                    if let Some(v) = f64_flag("--skin-protect") { req.skin_protect = v; }
                    if let Some(v) = f64_flag("--saturation") { req.saturation = v; }
                    if let Some(v) = f64_flag("--hue-shift") { req.hue_shift_deg = v; }
                    if let Some(v) = f64_flag("--kelvin") { req.kelvin = v; }
                    if let Some(v) = f64_flag("--tint") { req.tint = v; }
                    if let Some(v) = flag_value(&args, "--samples") { req.samples = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--anchor-green") { req.anchor_green = true; }
                    match cm::run_color_match(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "export-farm" => {
                    use ali_studio::export_farm as ef;
                    let mut req: ef::ExportFarmRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--platforms") {
                        req.platforms = v.split(',').map(|p| p.trim().to_string())
                            .filter(|p| !p.is_empty()).collect();
                    }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--description") { req.description = v; }
                    if let Some(v) = flag_value(&args, "--srt") { req.srt_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--fit") { req.fit = v; }
                    if let Some(v) = flag_value(&args, "--lang") { req.language = v; }
                    if has_flag(&args, "--burn-captions") { req.burn_captions = true; }
                    if has_flag(&args, "--no-loudness") { req.loudness = false; }
                    if has_flag(&args, "--no-qc") { req.qc = false; }
                    if has_flag(&args, "--allow-long") { req.allow_long = true; }
                    match ef::run_export_farm(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "privacy" => {
                    use ali_studio::privacy as pv;
                    let mut req: pv::PrivacyRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--strength") { req.strength = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--block") { req.block_px = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--dim") { req.dim = v; }
                    if let Some(v) = flag_value(&args, "--feather") { req.feather = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--no-feather") { req.feather_off = true; }
                    if has_flag(&args, "--labels") { req.show_labels = true; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    match pv::run_privacy(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "visualizer" => {
                    use ali_studio::visualizer as vz;
                    let mut req: vz::VisualizerRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--bg-image") { req.bg_image = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--artist") { req.artist = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--bars") { req.bars = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--particles") { req.particles = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--seed") { req.seed = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--transparent") { req.transparent = true; }
                    match vz::run_visualizer(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "intro-outro" => {
                    use ali_studio::intro_outro as io;
                    let mut req: io::IntroOutroRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--channel") { req.channel = v; }
                    if let Some(v) = flag_value(&args, "--tagline") { req.tagline = v; }
                    if let Some(v) = flag_value(&args, "--logo") { req.logo = Some(v); }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--theme") { req.theme = v; }
                    if let Some(v) = flag_value(&args, "--accent") { req.accent = v; }
                    if let Some(v) = flag_value(&args, "--subscribe-text") { req.subscribe_text = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--transparent") { req.transparent = true; }
                    match io::run_intro_outro(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "stopmotion" => {
                    use ali_studio::stopmotion as sm;
                    let mut req: sm::StopMotionRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--dir") { req.source_dir = Some(v); }
                    let frames = flag_values(&args, "--frame");
                    if !frames.is_empty() { req.frames = frames; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--hold") { req.hold = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--onion") { req.onion = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--onion-opacity") { req.onion_opacity = v; }
                    if has_flag(&args, "--onion-tint") { req.onion_tint = true; }
                    if has_flag(&args, "--no-onion") { req.onion_off = true; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    match sm::run_stopmotion(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "timelapse" => {
                    use ali_studio::timelapse as tl;
                    let mut req: tl::TimelapseRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--dir") { req.source_dir = Some(v); }
                    let frames = flag_values(&args, "--frame");
                    if !frames.is_empty() { req.frames = frames; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--window") { req.window = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--strength") { req.strength = v; }
                    if let Some(v) = f64_flag("--start-gain") { req.start_gain = v; }
                    if let Some(v) = f64_flag("--end-gain") { req.end_gain = v; }
                    if let Some(v) = f64_flag("--warmth") { req.warmth = v; }
                    if let Some(v) = f64_flag("--hold-s") { req.hold_s = v; }
                    if has_flag(&args, "--align") { req.align = true; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    match tl::run_timelapse(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "docscan" => {
                    use ali_studio::docscan as ds;
                    let mut req: ds::DocScanRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    let images = flag_values(&args, "--image");
                    if !images.is_empty() { req.images = images; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = f64_flag("--page-s") { req.page_s = v; }
                    if let Some(v) = flag_value(&args, "--flip-ms") { req.flip_ms = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--highlight") { req.highlight = true; }
                    if has_flag(&args, "--enhance") { req.enhance = true; }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    match ds::run_docscan(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }

                "music-video" => {
                    use ali_studio::music_video as mv;
                    let mut req: mv::MusicVideoRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    let sources = flag_values(&args, "--source");
                    if !sources.is_empty() { req.sources = sources; }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--artist") { req.artist = v; }
                    if let Some(v) = flag_value(&args, "--srt") { req.srt_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--lrc") { req.lrc_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = f64_flag("--bpm") { req.bpm = v; }
                    if let Some(v) = flag_value(&args, "--bars") { req.bars = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--cut-every-beats") { req.cut_every_beats = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--pulse") { req.pulse_strength = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match mv::run_music_video(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "interview" => {
                    use ali_studio::interview as iv;
                    let mut req: iv::InterviewRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--cam-a") { req.cam_a = Some(v); }
                    if let Some(v) = flag_value(&args, "--cam-b") { req.cam_b = Some(v); }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--audio-a") { req.audio_a = Some(v); }
                    if let Some(v) = flag_value(&args, "--audio-b") { req.audio_b = Some(v); }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--name-a") { req.name_a = v; }
                    if let Some(v) = flag_value(&args, "--role-a") { req.role_a = v; }
                    if let Some(v) = flag_value(&args, "--name-b") { req.name_b = v; }
                    if let Some(v) = flag_value(&args, "--role-b") { req.role_b = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--hold-ms") { req.switch_hold_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--threshold") { req.threshold_ratio = v; }
                    if let Some(v) = flag_value(&args, "--offset-b-ms") { req.offset_b_ms = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--no-pip") { req.show_pip = Some(false); }
                    if has_flag(&args, "--pip") { req.show_pip = Some(true); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match iv::run_interview(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "travel-vlog" => {
                    use ali_studio::travel_vlog as tv;
                    let mut req: tv::TravelVlogRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    let sources = flag_values(&args, "--source");
                    if !sources.is_empty() { req.sources = sources; }
                    let photos = flag_values(&args, "--photo");
                    if !photos.is_empty() {
                        req.photos = photos.into_iter().map(|path| tv::TravelPhoto { path, ..Default::default() }).collect();
                    }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--destination") { req.destination = v; }
                    if let Some(v) = flag_value(&args, "--gpx") { req.gpx_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--geojson") { req.geojson_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match tv::run_travel_vlog(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }

                "anim-studio" => {
                    use ali_studio::anim_studio as an;
                    let mut req: an::AnimStudioRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--background") { req.background = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = f64_flag("--walk-speed") { req.walk_speed = v; }
                    if let Some(v) = f64_flag("--stride") { req.stride = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match an::run_anim_studio(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "comic" => {
                    use ali_studio::comic as cm;
                    let mut req: cm::ComicRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--reading") { req.reading = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match cm::run_comic(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "audiobook" => {
                    use ali_studio::audiobook as ab;
                    let mut req: ab::AudiobookRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    let sources = flag_values(&args, "--source");
                    if !sources.is_empty() { req.sources = sources; }
                    if let Some(v) = flag_value(&args, "--cover") { req.cover = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--author") { req.author = v; }
                    if let Some(v) = flag_value(&args, "--narrator") { req.narrator = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = f64_flag("--speed") { req.speed = v; }
                    if let Some(v) = f64_flag("--loudness") { req.loudness_lufs = v; }
                    if let Some(v) = flag_value(&args, "--bitrate") { req.bitrate_kbps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ab::run_audiobook(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "live-stream" => {
                    use ali_studio::live_stream as ls;
                    let mut req: ls::LiveStreamRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--host") { req.host = v; }
                    if let Some(v) = flag_value(&args, "--rtmp-url") { req.rtmp_url = v; }
                    if let Some(v) = flag_value(&args, "--countdown") { req.countdown_s = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--bitrate") { req.bitrate_kbps = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--duration-ms") { req.duration_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--fps") { req.fps = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ls::run_live_stream(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "repair" => {
                    use ali_studio::repair as rp;
                    let mut req: rp::RepairRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--offset-ms") { req.offset_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--drift") { req.drift_factor = v; }
                    if let Some(v) = flag_value(&args, "--deinterlace") { req.deinterlace = v; }
                    if let Some(v) = f64_flag("--target-fps") { req.target_fps = v; }
                    if let Some(v) = flag_value(&args, "--fps-method") { req.fps_method = v; }
                    if has_flag(&args, "--reencode") { req.reencode = true; }
                    match rp::run_repair(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "library" => {
                    use ali_studio::library as lb;
                    let mut req: lb::LibraryRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--dir") { req.source_dir = v; }
                    let files = flag_values(&args, "--file");
                    if !files.is_empty() { req.files = files; }
                    if let Some(v) = flag_value(&args, "--out-dir") { req.output_dir = v; }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--pattern") { req.pattern = v; }
                    if let Some(v) = flag_value(&args, "--mode") { req.mode = v; }
                    if has_flag(&args, "--confirm") { req.confirm = true; }
                    if has_flag(&args, "--recursive") { req.recursive = true; }
                    match lb::run_library(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "presentation" => {
                    use ali_studio::presentation as pr;
                    let mut req: pr::PresentationRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--speaker") { req.speaker_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--speaker-name") { req.speaker_name = v; }
                    if let Some(v) = flag_value(&args, "--pip-corner") { req.pip_corner = v; }
                    if let Some(v) = f64_flag("--pip-frac") { req.pip_frac = v; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--chapters-out") { req.chapters_output = Some(v); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match pr::run_presentation(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "kids-story" => {
                    use ali_studio::kids_story as ks;
                    let mut req: ks::KidsStoryRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--narration") { req.narration_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ks::run_kids_story(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "ad-product" => {
                    use ali_studio::ad_product as ap;
                    let mut req: ap::AdProductRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--product") { req.product = v; }
                    if let Some(v) = flag_value(&args, "--tagline") { req.tagline = v; }
                    if let Some(v) = flag_value(&args, "--price") { req.price = v; }
                    if let Some(v) = flag_value(&args, "--old-price") { req.old_price = v; }
                    if let Some(v) = flag_value(&args, "--cta") { req.cta = v; }
                    if let Some(v) = flag_value(&args, "--logo") { req.logo_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--durations") {
                        req.durations_s = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    }
                    if let Some(v) = flag_value(&args, "--platforms") {
                        req.platforms = v.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect();
                    }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ap::run_ad_product(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }

                "documentary" => {
                    use ali_studio::documentary as dc;
                    let mut req: dc::DocumentaryRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--narration") { req.narration_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--music") { req.music_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--subtitle") { req.subtitle = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match dc::run_documentary(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "music-practice" => {
                    use ali_studio::music_practice as mp;
                    let mut req: mp::MusicPracticeRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = f64_flag("--bpm") { req.bpm = v; }
                    if let Some(v) = flag_value(&args, "--beats") { req.beats_per_bar = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--target-note") { req.target_note = v; }
                    if has_flag(&args, "--with-metronome") { req.with_metronome = true; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match mp::run_music_practice(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "language" => {
                    use ali_studio::language as lg;
                    let mut req: lg::LanguageRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--learner") { req.learner_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match lg::run_language(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "shop-live" => {
                    use ali_studio::shop_live as sl;
                    let mut req: sl::ShopLiveRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--host") { req.host_name = v; }
                    if let Some(v) = flag_value(&args, "--countdown-ms") { req.countdown_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--ticker") { req.ticker_text = v; }
                    if let Some(v) = flag_value(&args, "--code") { req.discount_code = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match sl::run_shop_live(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "sermon" => {
                    use ali_studio::sermon as se;
                    let mut req: se::SermonRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--speaker") { req.speaker = v; }
                    if let Some(v) = f64_flag("--hum-hz") { req.hum_hz = v; }
                    if let Some(v) = f64_flag("--target-lufs") { req.target_lufs = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match se::run_sermon(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "security-cam" => {
                    use ali_studio::security_cam as sc;
                    let mut req: sc::SecurityCamRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--pixel-threshold") { req.pixel_threshold = v.parse().unwrap_or(0); }
                    if let Some(v) = f64_flag("--motion-threshold") { req.motion_threshold = v; }
                    if let Some(v) = flag_value(&args, "--step") { req.timelapse_step = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--motion-only") { req.motion_only = true; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match sc::run_security_cam(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "karaoke-party" => {
                    use ali_studio::karaoke_party as kp;
                    let mut req: kp::KaraokePartyRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--countdown-ms") { req.countdown_ms = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match kp::run_karaoke_party(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "weather-cards" => {
                    use ali_studio::weather_cards as wc;
                    let mut req: wc::WeatherCardsRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--city") { req.city = v; }
                    if let Some(v) = flag_value(&args, "--unit") { req.unit = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match wc::run_weather_cards(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "family-archive" => {
                    use ali_studio::family_archive as fa;
                    let mut req: fa::FamilyArchiveRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--source") { req.source_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if has_flag(&args, "--restore") { req.restore = true; }
                    if let Some(v) = flag_value(&args, "--median-radius") { req.median_radius = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match fa::run_family_archive(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "code-tutorial" => {
                    use ali_studio::code_tutorial as ct;
                    let mut req: ct::CodeTutorialRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--language") { req.language = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    match ct::run_code_tutorial(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "finance" => {
                    use ali_studio::finance as fin;
                    let mut req: fin::FinanceRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match fin::run_finance(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "health" => {
                    use ali_studio::health as he;
                    let mut req: he::HealthRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    if let Some(v) = flag_value(&args, "--meditation-s") { req.meditation_s = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--cycles") { req.cycles = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match he::run_health(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "virtual-bg" => {
                    use ali_studio::virtual_bg as vb;
                    let mut req: vb::VirtualBgRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--plate") { req.plate_path = Some(v); }
                    if let Some(v) = flag_value(&args, "--key-color") { req.key_color = v; }
                    if let Some(v) = f64_flag("--blur-sigma") { req.blur_sigma = v; }
                    if let Some(v) = f64_flag("--light-wrap") { req.light_wrap = v; }
                    if let Some(v) = flag_value(&args, "--relight") { req.relight = v; }
                    if let Some(v) = f64_flag("--intensity") { req.intensity = v; }
                    if let Some(v) = f64_flag("--temperature") { req.temperature = v; }
                    if let Some(v) = f64_flag("--brightness") { req.brightness = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.title = v; }
                    match vb::run_virtual_bg(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "product-spin" => {
                    use ali_studio::product_spin as ps;
                    let mut req: ps::ProductSpinRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--frames-dir") { req.frames_dir = v; }
                    if let Some(v) = flag_value(&args, "--product") { req.product_name = v; }
                    if let Some(v) = flag_value(&args, "--tagline") { req.tagline = v; }
                    if let Some(v) = flag_value(&args, "--price") { req.price = v; }
                    if let Some(v) = f64_flag("--rotations") { req.rotations = v; }
                    if has_flag(&args, "--reverse") { req.reverse = true; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ps::run_product_spin(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "event-promo" => {
                    use ali_studio::event_promo as ep;
                    let mut req: ep::EventPromoRequest = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--title") { req.event_name = v; }
                    if let Some(v) = flag_value(&args, "--date") { req.date_text = v; }
                    if let Some(v) = flag_value(&args, "--venue") { req.venue = v; }
                    if let Some(v) = flag_value(&args, "--tagline") { req.tagline = v; }
                    if let Some(v) = flag_value(&args, "--countdown-s") { req.countdown_s = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--cta") { req.cta = v; }
                    if let Some(v) = flag_value(&args, "--style") { req.style = v; }
                    if let Some(v) = flag_value(&args, "--audio") { req.audio_path = Some(v); }
                    if has_flag(&args, "--fa-digits") { req.fa_digits = true; }
                    match ep::run_event_promo(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                _ => {
                    use ali_studio::video360 as v3;
                    let mut req: v3::Video360Request = match spec_json {
                        Some(v) => match serde_json::from_value(v) {
                            Ok(r) => r,
                            Err(e) => { eprintln!("FAIL {cmd}: [input] --spec: {e}"); return 2; }
                        },
                        None => Default::default(),
                    };
                    req.action = action;
                    if let Some(v) = flag_value(&args, "--source") { req.source = Some(v); }
                    if let Some(v) = flag_value(&args, "--out") { req.output = v; }
                    if let Some(v) = flag_value(&args, "--input") { req.input_projection = v; }
                    if let Some(v) = flag_value(&args, "--output-projection") { req.output_projection = v; }
                    if let Some(v) = f64_flag("--yaw") { req.yaw = v; }
                    if let Some(v) = f64_flag("--pitch") { req.pitch = v; }
                    if let Some(v) = f64_flag("--roll") { req.roll = v; }
                    if let Some(v) = f64_flag("--h-fov") { req.h_fov = v; }
                    if let Some(v) = flag_value(&args, "--width") { req.width = v.parse().unwrap_or(0); }
                    if let Some(v) = flag_value(&args, "--height") { req.height = v.parse().unwrap_or(0); }
                    if has_flag(&args, "--tunnel") { req.tunnel = true; }
                    match v3::run_video360(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
            }
        }
        "contact-sheet" | "duplicates" | "auto-chapters" | "highlight" | "filler-remove" => {
            // Smart-local round: deterministic local rules over
            // measured signals / caller data. No AI model, no weights.
            use ali_studio::smart_local as smart;
            let fail = |e: ali_studio::driver_common::DriverError| {
                eprintln!("FAIL {cmd}: [{}] {e}", e.mcp_kind());
                2
            };
            match cmd {
                "contact-sheet" => {
                    let (Some(source), Some(output)) =
                        (args.get(2).cloned(), flag_value(&args, "--out"))
                    else {
                        eprintln!("usage: ali-studio contact-sheet <file> --out <sheet.png> [--mode interval|scenes] [--count N] [--cols N] [--thumb-width W] [--threshold 0.4] [--no-timestamps]");
                        return 1;
                    };
                    let req = smart::ContactSheetRequest {
                        source,
                        output,
                        mode: flag_value(&args, "--mode").unwrap_or_else(|| "interval".into()),
                        count: flag_value(&args, "--count").and_then(|v| v.parse().ok()).unwrap_or(12),
                        cols: flag_value(&args, "--cols").and_then(|v| v.parse().ok()).unwrap_or(4),
                        thumb_width: flag_value(&args, "--thumb-width").and_then(|v| v.parse().ok()).unwrap_or(320),
                        scene_threshold: flag_value(&args, "--threshold").and_then(|v| v.parse().ok()).unwrap_or(0.4),
                        timestamps: !has_flag(&args, "--no-timestamps"),
                        font_path: flag_value(&args, "--font"),
                    };
                    match smart::contact_sheet(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "duplicates" => {
                    let files: Vec<String> = args[2..]
                        .iter()
                        .take_while(|a| !a.starts_with("--"))
                        .cloned()
                        .collect();
                    if files.len() < 2 {
                        eprintln!("usage: ali-studio duplicates <file1> <file2> [file3...] [--samples N] [--threshold 10]");
                        return 1;
                    }
                    let samples: u32 = flag_value(&args, "--samples")
                        .and_then(|v| v.parse().ok()).unwrap_or(5);
                    let threshold: f64 = flag_value(&args, "--threshold")
                        .and_then(|v| v.parse().ok()).unwrap_or(10.0);
                    match smart::find_duplicates(&files, samples, threshold) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                "auto-chapters" => {
                    let Some(source) = args.get(2).cloned() else {
                        eprintln!("usage: ali-studio auto-chapters <file> [--min-chapter <s>] [--threshold 0.4] [--project <in.aliproject> --out-project <out.aliproject>]");
                        return 1;
                    };
                    let min_ms = (flag_value(&args, "--min-chapter")
                        .and_then(|v| v.parse::<f64>().ok()).unwrap_or(30.0) * 1000.0)
                        .round() as u64;
                    let threshold: f64 = flag_value(&args, "--threshold")
                        .and_then(|v| v.parse().ok()).unwrap_or(0.4);
                    match smart::auto_chapters(std::path::Path::new(&source), min_ms, threshold) {
                        Ok(r) => {
                            if let (Some(proj), Some(out)) = (
                                flag_value(&args, "--project"),
                                flag_value(&args, "--out-project"),
                            ) {
                                match ali_studio::project_file::AliProject::load(
                                    std::path::Path::new(&proj),
                                ) {
                                    Ok(mut p) => {
                                        let fps = p.project.timeline.fps.max(1) as u64;
                                        for ch in &r.chapters {
                                            let frame =
                                                (ch.start_ms * fps) / 1000;
                                            let _ = ali_studio::media::add_marker(
                                                &mut p.project,
                                                frame as i64,
                                                &ch.title,
                                            );
                                        }
                                        if let Err(e) = p.save(std::path::Path::new(&out)) {
                                            eprintln!("FAIL auto-chapters: project save: {e}");
                                            return 2;
                                        }
                                        eprintln!("chapters written as markers -> {out}");
                                    }
                                    Err(e) => {
                                        eprintln!("FAIL auto-chapters: project load: {e}");
                                        return 2;
                                    }
                                }
                            }
                            print_json(&r);
                            0
                        }
                        Err(e) => fail(e),
                    }
                }
                "highlight" => {
                    let Some(source) = args.get(2).cloned() else {
                        eprintln!("usage: ali-studio highlight <file> [--out <reel.mp4>] [--target <s>] [--segment <s>] [--face-boxes <boxes.json>]");
                        return 1;
                    };
                    let face_boxes: Vec<smart::FaceBox> =
                        match flag_value(&args, "--face-boxes") {
                            Some(path) => match read_json_value(&path) {
                                Ok(v) => {
                                    let arr = v.get("face_boxes").unwrap_or(&v).clone();
                                    match serde_json::from_value(arr) {
                                        Ok(b) => b,
                                        Err(e) => {
                                            eprintln!("FAIL highlight: [input] face-boxes JSON: {e}");
                                            return 2;
                                        }
                                    }
                                }
                                Err(e) => {
                                    eprintln!("FAIL highlight: [input] {e}");
                                    return 2;
                                }
                            },
                            None => Vec::new(),
                        };
                    let req = smart::HighlightRequest {
                        source,
                        output: flag_value(&args, "--out"),
                        target_ms: (flag_value(&args, "--target")
                            .and_then(|v| v.parse::<f64>().ok()).unwrap_or(30.0)
                            * 1000.0)
                            .round() as u64,
                        segment_ms: (flag_value(&args, "--segment")
                            .and_then(|v| v.parse::<f64>().ok()).unwrap_or(5.0)
                            * 1000.0)
                            .round() as u64,
                        face_boxes,
                        scene_threshold: flag_value(&args, "--threshold")
                            .and_then(|v| v.parse().ok()).unwrap_or(0.4),
                    };
                    match smart::highlight_reel(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
                _ => {
                    // filler-remove
                    let (Some(source), Some(words_path)) =
                        (args.get(2).cloned(), flag_value(&args, "--words"))
                    else {
                        eprintln!("usage: ali-studio filler-remove <file> --words <words.json> [--out <clean.mp4>] [--pad-ms N] [--max-gap-ms N] [--keep-fillers]");
                        return 1;
                    };
                    let words: Vec<smart::WordTiming> = match read_json_value(&words_path) {
                        Ok(v) => {
                            let arr = v.get("words").unwrap_or(&v).clone();
                            match serde_json::from_value(arr) {
                                Ok(w) => w,
                                Err(e) => {
                                    eprintln!("FAIL filler-remove: [input] words JSON must be [{{start_ms,end_ms,text}}]: {e}");
                                    return 2;
                                }
                            }
                        }
                        Err(e) => {
                            eprintln!("FAIL filler-remove: [input] {e}");
                            return 2;
                        }
                    };
                    let req = smart::FillerRequest {
                        source,
                        output: flag_value(&args, "--out"),
                        words,
                        duration_ms: None,
                        pad_ms: flag_value(&args, "--pad-ms")
                            .and_then(|v| v.parse().ok()).unwrap_or(80),
                        max_gap_ms: flag_value(&args, "--max-gap-ms")
                            .and_then(|v| v.parse().ok()),
                        remove_fillers: !has_flag(&args, "--keep-fillers"),
                    };
                    match smart::filler_removal(&req) {
                        Ok(r) => { print_json(&r); 0 }
                        Err(e) => fail(e),
                    }
                }
            }
        }
        "interchange-export" | "interchange-import" | "subtitle-convert" => {
            // Interchange round: EDL/FCPXML/XMEML/expanded OTIO/CSV
            // timeline exchange + SRT/WebVTT/ASS subtitle conversion.
            // Lossy fields are printed as warnings, never silent.
            let (Some(input), Some(output)) = (args.get(2), args.get(3)) else {
                eprintln!("usage: ali-studio {cmd} <input> <output> [--format F] [--fps N] [--from F] [--to F]");
                return 1;
            };
            let input = PathBuf::from(input);
            let output = PathBuf::from(output);
            let print_report = |r: &ali_studio::interchange::InterchangeReport| {
                println!("{}", r.line());
                for w in &r.warnings {
                    println!("  warning: {w}");
                }
            };
            if cmd == "subtitle-convert" {
                match ali_studio::interchange::convert_subtitles(
                    &input,
                    &output,
                    flag_value(&args, "--from").as_deref(),
                    flag_value(&args, "--to").as_deref(),
                ) {
                    Ok(r) => { print_report(&r); 0 }
                    Err(e) => { eprintln!("FAIL subtitle-convert: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
                }
            } else if cmd == "interchange-export" {
                // Accept .aliproject (full session) or bare project.json.
                let project = match ali_studio::project_file::AliProject::load(&input) {
                    Ok(p) => Ok(p.project),
                    Err(_) => Project::load_json(&input),
                };
                let project = match project {
                    Ok(p) => p,
                    Err(e) => { eprintln!("FAIL interchange-export: [{}] {e}", ali_studio::mcp::error_kind(&e)); return 2; }
                };
                let format = flag_value(&args, "--format")
                    .or_else(|| ali_studio::interchange::detect_format(&output).map(|f| f.to_string()))
                    .unwrap_or_default();
                if format.is_empty() {
                    eprintln!("FAIL interchange-export: [input] cannot detect format from {}; pass --format edl|fcpxml|xmeml|otio|csv", output.display());
                    return 2;
                }
                match ali_studio::interchange::export_timeline(&project, &format, &output) {
                    Ok(r) => { print_report(&r); 0 }
                    Err(e) => { eprintln!("FAIL interchange-export: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
                }
            } else {
                let fps: i32 = flag_value(&args, "--fps")
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(30);
                match ali_studio::interchange::import_timeline(
                    &input,
                    flag_value(&args, "--format").as_deref(),
                    fps,
                ) {
                    Ok((project, r)) => {
                        print_report(&r);
                        let ali = ali_studio::project_file::AliProject::new(project);
                        match ali.save(&output) {
                            Ok(()) => { println!("saved {}", output.display()); 0 }
                            Err(e) => { eprintln!("FAIL interchange-import: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
                        }
                    }
                    Err(e) => { eprintln!("FAIL interchange-import: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
                }
            }
        }
        "inspect" | "probe" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: ali-studio {cmd} <file>");
                return 1;
            };
            match engine
                .inspect(&MediaInput {
                    path: PathBuf::from(file),
                })
                .await
            {
                Ok(r) => {
                    println!("{}", report_line(&r));
                    0
                }
                Err(e) => {
                    eprintln!("FAIL inspect: {e}");
                    2
                }
            }
        }
        "cut" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio cut <in> --from <s> --to <s> --out <file> [--copy]");
                return 1;
            };
            let from = match flag_value(&args, "--from") {
                Some(v) => match parse_f64(&v, "--from") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => {
                    eprintln!("cut needs --from <seconds>");
                    return 1;
                }
            };
            let to = match flag_value(&args, "--to") {
                Some(v) => match parse_f64(&v, "--to") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => {
                    eprintln!("cut needs --to <seconds>");
                    return 1;
                }
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("cut needs --out <file>");
                return 1;
            };
            let accurate = !has_flag(&args, "--copy");
            match engine
                .cut(CutRequest {
                    input: PathBuf::from(&input),
                    start_s: from,
                    end_s: to,
                    output: PathBuf::from(&output),
                    accurate,
                })
                .await
            {
                Ok(r) => {
                    println!(
                        "cut: {input} [{from}..{to}] -> {} mode={} duration={:.3}s",
                        r.output.display(),
                        if r.accurate { "re-encode" } else { "stream-copy" },
                        r.duration_s
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL cut: {e}");
                    2
                }
            }
        }
        "verify" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio verify <file> [--expect <s>] [--tol <s>]");
                return 1;
            };
            let expected = match flag_value(&args, "--expect") {
                Some(v) => match parse_f64(&v, "--expect") {
                    Ok(x) => Some(x),
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => None,
            };
            let tol = match flag_value(&args, "--tol") {
                Some(v) => match parse_f64(&v, "--tol") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 0.05,
            };
            match engine
                .verify(&PathBuf::from(&file), expected, tol)
                .await
            {
                Ok(r) => {
                    println!(
                        "verify: {} duration={:.3}s expected={} decodes_cleanly={}",
                        r.path.display(),
                        r.duration_s,
                        r.expected_s
                            .map(|e| format!("{e:.3}s"))
                            .unwrap_or_else(|| "-".into()),
                        r.decodes_cleanly
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL verify: {e}");
                    2
                }
            }
        }
        "concat" => {
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("usage: ali-studio concat <in1> <in2> [in3...] --out <file>");
                return 1;
            };
            // Inputs are the positional args between the command and --out.
            let out_pos = args.iter().position(|a| a == "--out").unwrap_or(args.len());
            let inputs: Vec<PathBuf> = args[2..out_pos]
                .iter()
                .map(PathBuf::from)
                .collect();
            if inputs.len() < 2 {
                eprintln!("usage: ali-studio concat <in1> <in2> [in3...] --out <file> (needs at least 2 inputs)");
                return 1;
            }
            match engine
                .concat(ConcatRequest {
                    inputs: inputs.clone(),
                    output: PathBuf::from(&output),
                })
                .await
            {
                Ok(r) => {
                    println!(
                        "concat: {} file(s) -> {} duration={:.3}s",
                        inputs.len(),
                        r.output.display(),
                        r.duration_s
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL concat: {e}");
                    2
                }
            }
        }
        "import-otio" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio import-otio <file.otio> [--out <project.json>]");
                return 1;
            };
            // Real import (reads the file itself, so a bad path fails here).
            match Project::from_otio_json(&PathBuf::from(&file)) {
                Ok(imp) => {
                    for w in &imp.warnings {
                        println!("warning: {w}");
                    }
                    println!(
                        "import-otio: {:?} ({} track(s), {} clip(s), {:.3}s)",
                        imp.project.name,
                        imp.project.timeline.tracks.len(),
                        imp.project.timeline.clip_count(),
                        imp.project.timeline.duration_seconds()
                    );
                    if let Some(out) = flag_value(&args, "--out") {
                        match imp.project.to_json() {
                            Ok(json) => match std::fs::write(&out, json) {
                                Ok(()) => println!("import-otio: wrote {out}"),
                                Err(e) => {
                                    eprintln!("FAIL import-otio: cannot write {out}: {e}");
                                    return 2;
                                }
                            },
                            Err(e) => {
                                eprintln!("FAIL import-otio: {e}");
                                return 2;
                            }
                        }
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL import-otio: {e}");
                    2
                }
            }
        }
        "export-otio" => {
            let Some(project_file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio export-otio <project.json> <out.otio.json>");
                return 1;
            };
            let Some(out) = args.get(3).cloned() else {
                eprintln!("usage: ali-studio export-otio <project.json> <out.otio.json>");
                return 1;
            };
            let project = match Project::load_json(&PathBuf::from(&project_file)) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("FAIL export-otio: {e}");
                    return 2;
                }
            };
            match engine.export_otio(project, &PathBuf::from(&out)).await {
                Ok(r) => {
                    println!(
                        "export-otio: {} clip(s), {} track(s), {:.3}s -> {}",
                        r.clips,
                        r.tracks,
                        r.duration_s,
                        r.output.display()
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL export-otio: {e}");
                    2
                }
            }
        }
        "scene-detect" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio scene-detect <file> [--json <scenes.json>]");
                return 1;
            };
            match engine.scene_detect(&PathBuf::from(&input)).await {
                Ok(list) => {
                    let json = list.to_json();
                    println!("{json}");
                    if let Some(out) = flag_value(&args, "--json") {
                        if let Err(e) = std::fs::write(&out, &json) {
                            eprintln!("FAIL scene-detect: cannot write {out}: {e}");
                            return 2;
                        }
                        println!("scene-detect: wrote {out}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL scene-detect: {e}");
                    2
                }
            }
        }
        "silence-trim" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio silence-trim <file> --out <file> [--json <result.json>]");
                return 1;
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("silence-trim needs --out <file>");
                return 1;
            };
            match engine
                .silence_trim(&PathBuf::from(&input), &PathBuf::from(&output))
                .await
            {
                Ok(result) => {
                    let json = result.to_json();
                    println!("{json}");
                    if let Some(out) = flag_value(&args, "--json") {
                        if let Err(e) = std::fs::write(&out, &json) {
                            eprintln!("FAIL silence-trim: cannot write {out}: {e}");
                            return 2;
                        }
                        println!("silence-trim: wrote {out}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL silence-trim: {e}");
                    2
                }
            }
        }
        "caption" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio caption <file> --srt <file.srt> --out <file> [--mode burn|mux] [--transcribe]");
                return 1;
            };
            let Some(srt) = flag_value(&args, "--srt") else {
                eprintln!("caption needs --srt <file.srt>");
                return 1;
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("caption needs --out <file>");
                return 1;
            };
            let mode = flag_value(&args, "--mode").unwrap_or_else(|| "burn".to_string());
            let timeout = match flag_value(&args, "--timeout") {
                Some(v) => match v.parse::<u64>() {
                    Ok(x) => x,
                    Err(_) => {
                        eprintln!("--timeout must be a whole number of seconds, got {v:?}");
                        return 1;
                    }
                },
                None => 300,
            };
            let req = CaptionRequest {
                input: PathBuf::from(&input),
                srt: PathBuf::from(&srt),
                output: PathBuf::from(&output),
                mode: mode.clone(),
                transcribe: has_flag(&args, "--transcribe"),
                timeout_secs: timeout,
                ffmpeg_skill_dir: ffmpeg_skill_dir(),
            };
            match engine.caption(req).await {
                Ok(r) => {
                    let json = r.to_json(&mode);
                    println!("{json}");
                    if let Some(out) = flag_value(&args, "--json") {
                        if let Err(e) = std::fs::write(&out, &json) {
                            eprintln!("FAIL caption: cannot write {out}: {e}");
                            return 2;
                        }
                        println!("caption: wrote {out}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL caption: {e}");
                    2
                }
            }
        }
        "overlay" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio overlay <file> --text <text> --out <file> [--position bottom-right]");
                return 1;
            };
            // Image/video PiP and chromakey are schema-only (Agent L):
            // refuse explicitly as unsupported, do not silently ignore.
            for flag in ["--image", "--video", "--chromakey"] {
                if has_flag(&args, flag) || flag_value(&args, flag).is_some() {
                    eprintln!("FAIL overlay: {flag} is not implemented yet (text overlay only) — unsupported");
                    return 2;
                }
            }
            let Some(text) = flag_value(&args, "--text") else {
                eprintln!("overlay needs --text <text>");
                return 1;
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("overlay needs --out <file>");
                return 1;
            };
            let parse_opt_f64 = |flag: &str| -> Result<Option<f64>, i32> {
                match flag_value(&args, flag) {
                    Some(v) => match parse_f64(&v, flag) {
                        Ok(x) => Ok(Some(x)),
                        Err(e) => {
                            eprintln!("{e}");
                            Err(1)
                        }
                    },
                    None => Ok(None),
                }
            };
            let start_s = match parse_opt_f64("--start") {
                Ok(x) => x,
                Err(c) => return c,
            };
            let end_s = match parse_opt_f64("--end") {
                Ok(x) => x,
                Err(c) => return c,
            };
            let fade_s = match parse_opt_f64("--fade") {
                Ok(x) => x.unwrap_or(0.0),
                Err(c) => return c,
            };
            let opacity = match parse_opt_f64("--opacity") {
                Ok(x) => x.unwrap_or(0.9),
                Err(c) => return c,
            };
            let font_size = match flag_value(&args, "--font-size") {
                Some(v) => match v.parse::<u32>() {
                    Ok(x) => x,
                    Err(_) => {
                        eprintln!("--font-size must be a whole number, got {v:?}");
                        return 1;
                    }
                },
                None => 48,
            };
            let position = flag_value(&args, "--position").unwrap_or_else(|| "bottom-right".to_string());
            let timeout = match flag_value(&args, "--timeout") {
                Some(v) => match v.parse::<u64>() {
                    Ok(x) => x,
                    Err(_) => {
                        eprintln!("--timeout must be a whole number of seconds, got {v:?}");
                        return 1;
                    }
                },
                None => 300,
            };
            let req = OverlayRequest {
                input: PathBuf::from(&input),
                text: text.clone(),
                output: PathBuf::from(&output),
                position: position.clone(),
                margin: 24,
                font_file: flag_value(&args, "--font-file").map(PathBuf::from),
                font_family: flag_value(&args, "--font-family"),
                font_size,
                font_color: flag_value(&args, "--font-color").unwrap_or_else(|| "white".to_string()),
                opacity,
                start_s,
                end_s,
                fade_s,
                timeout_secs: timeout,
            };
            match engine.overlay(req).await {
                Ok(r) => {
                    let json = r.to_json(&text, &position);
                    println!("{json}");
                    if let Some(out) = flag_value(&args, "--json") {
                        if let Err(e) = std::fs::write(&out, &json) {
                            eprintln!("FAIL overlay: cannot write {out}: {e}");
                            return 2;
                        }
                        println!("overlay: wrote {out}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL overlay: {e}");
                    2
                }
            }
        }
        "loudness" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio loudness <file> [--out <file> | --measure-only]");
                return 1;
            };
            let measure_only = has_flag(&args, "--measure-only");
            let output = flag_value(&args, "--out").map(PathBuf::from);
            if !measure_only && output.is_none() {
                eprintln!("loudness needs --out <file> unless --measure-only");
                return 1;
            }
            let parse_opt = |flag: &str, default: f64| -> Result<f64, i32> {
                match flag_value(&args, flag) {
                    Some(v) => match parse_f64(&v, flag) {
                        Ok(x) => Ok(x),
                        Err(e) => {
                            eprintln!("{e}");
                            Err(1)
                        }
                    },
                    None => Ok(default),
                }
            };
            let target = match parse_opt("--target", -14.0) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let tp = match parse_opt("--tp", -1.0) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let lra = match parse_opt("--lra", 11.0) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let timeout = match flag_value(&args, "--timeout") {
                Some(v) => match v.parse::<u64>() {
                    Ok(x) => x,
                    Err(_) => {
                        eprintln!("--timeout must be a whole number of seconds, got {v:?}");
                        return 1;
                    }
                },
                None => 300,
            };
            let req = LoudnessRequest {
                input: PathBuf::from(&input),
                output: output.clone(),
                target_lufs: target,
                true_peak_db: tp,
                lra,
                measure_only,
                timeout_secs: timeout,
                ffmpeg_skill_dir: ffmpeg_skill_dir(),
            };
            match engine.loudness(req.clone()).await {
                Ok(r) => {
                    let json = r.to_json(&req);
                    println!("{json}");
                    if let Some(out) = flag_value(&args, "--json") {
                        if let Err(e) = std::fs::write(&out, &json) {
                            eprintln!("FAIL loudness: cannot write {out}: {e}");
                            return 2;
                        }
                        println!("loudness: wrote {out}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL loudness: {e}");
                    2
                }
            }
        }
        "export" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio export <file> --preset reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav --out <file>");
                return 1;
            };
            let Some(preset) = flag_value(&args, "--preset") else {
                eprintln!("export needs --preset reels|shorts|tiktok|youtube|square|portrait|gif|webp|mp3|wav");
                return 1;
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("export needs --out <file>");
                return 1;
            };
            let fit = flag_value(&args, "--fit").unwrap_or_else(|| "pad".to_string());
            let timeout = match flag_value(&args, "--timeout") {
                Some(v) => match v.parse::<u64>() {
                    Ok(x) => x,
                    Err(_) => {
                        eprintln!("--timeout must be a whole number of seconds, got {v:?}");
                        return 1;
                    }
                },
                None => 300,
            };
            let req = ExportRequest {
                input: PathBuf::from(&input),
                output: PathBuf::from(&output),
                preset,
                fit,
                allow_long: has_flag(&args, "--allow-long"),
                overwrite: has_flag(&args, "--overwrite"),
                timeout_secs: timeout,
                ffmpeg_skill_dir: ffmpeg_skill_dir(),
            };
            match engine.export(req).await {
                Ok(r) => {
                    let json = r.to_json();
                    println!("{json}");
                    if let Some(out) = flag_value(&args, "--json") {
                        if let Err(e) = std::fs::write(&out, &json) {
                            eprintln!("FAIL export: cannot write {out}: {e}");
                            return 2;
                        }
                        println!("export: wrote {out}");
                    }
                    0
                }
                Err(e) => {
                    eprintln!("FAIL export: {e}");
                    2
                }
            }
        }

        "project-save" => {
            // Wrap a bare timeline project.json into .aliproject
            // (timeline + media + pipeline state + shape specs + UI).
            let (Some(input), Some(output)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio project-save <project.json> <out.aliproject> [--preset P] [--source F] [--srt F] [--output F] [--goal G]");
                return 1;
            };
            let project = match Project::load_json(std::path::Path::new(&input)) {
                Ok(p) => p,
                Err(e) => { eprintln!("FAIL project-save: [input] {e}"); return 2; }
            };
            let mut ap = ali_studio::project_file::AliProject::new(project);
            if let Some(v) = flag_value(&args, "--preset") {
                if let Err(e) = ali_studio::tools::export::lookup_preset(&v) {
                    eprintln!("FAIL project-save: [unsupported] {e}");
                    return 2;
                }
                ap.pipeline.preset = v.clone();
                ap.ui.export_preset = v;
            }
            if let Some(v) = flag_value(&args, "--goal") { ap.pipeline.goal = v; }
            if let Some(v) = flag_value(&args, "--source") {
                ap.media.push(ali_studio::project_file::MediaEntry {
                    path: v.clone(), kind: "video".into(), duration_ms: None, detail: String::new(),
                    ..Default::default()
                });
                ap.pipeline.source_path = v;
            }
            if let Some(v) = flag_value(&args, "--srt") { ap.pipeline.srt_path = v; }
            if let Some(v) = flag_value(&args, "--output") { ap.pipeline.output_path = v; }
            match ap.save(std::path::Path::new(&output)) {
                Ok(()) => { println!("saved {output}: {}", ap.summary()); 0 }
                Err(e) => { eprintln!("FAIL project-save: [input] {e}"); 2 }
            }
        }
        "project-load" | "project-info" => {
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio {cmd} <in.aliproject> [--out <project.json>]");
                return 1;
            };
            let ap = match ali_studio::project_file::AliProject::load(std::path::Path::new(&input)) {
                Ok(p) => p,
                Err(e) => { eprintln!("FAIL {cmd}: [input] {e}"); return 2; }
            };
            println!("{}", ap.summary());
            if cmd == "project-load" {
                if let Some(out) = flag_value(&args, "--out") {
                    match ap.project.to_json().and_then(|t| {
                        std::fs::write(&out, t).map_err(ali_studio::VideoError::Io)
                    }) {
                        Ok(()) => println!("timeline project.json written: {out}"),
                        Err(e) => { eprintln!("FAIL project-load: [input] {e}"); return 2; }
                    }
                }
            }
            0
        }
        "shorts" => {
            // Generic shorts shape only (Agent R) — NOT a port of
            // claude-shorts' workflow. Input is a caller-supplied
            // transcript JSON; no audio is read, no transcript invented.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio shorts <transcript.json> --src-w 1920 --src-h 1080 --preset shorts --take 2 --cues 4");
                return 1;
            };
            let segments = match read_segments(&file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("FAIL shorts: {e}");
                    return 1;
                }
            };
            let parse_flag_u32 = |flag: &str, default: u32| -> Result<u32, i32> {
                match flag_value(&args, flag) {
                    Some(v) => parse_u32(&v, flag).map_err(|e| {
                        eprintln!("{e}");
                        1
                    }),
                    None => Ok(default),
                }
            };
            let src_w = match parse_flag_u32("--src-w", 1920) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let src_h = match parse_flag_u32("--src-h", 1080) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let take = match flag_value(&args, "--take") {
                Some(v) => match parse_usize(&v, "--take") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 1,
            };
            let cue_count = match flag_value(&args, "--cues") {
                Some(v) => match parse_usize(&v, "--cues") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 1,
            };
            let preset = flag_value(&args, "--preset").unwrap_or_else(|| "shorts".to_string());
            match engine
                .shorts(ShortsRequest {
                    segments,
                    src_w,
                    src_h,
                    preset,
                    take,
                    cue_count,
                    execute_real: has_flag(&args, "--execute-real"),
                    source_path: flag_value(&args, "--source"),
                    output_dir: flag_value(&args, "--output-dir"),
                    output_path: flag_value(&args, "--out"),
                    work_dir: flag_value(&args, "--work-dir"),
                    karaoke_words: Vec::new(),
                    face_track: Vec::new(),
                })
                .await
            {
                Ok(r) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&r)
                            .unwrap_or_else(|_| format!("shorts: export {:?}", r))
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL shorts: {e}");
                    2
                }
            }
        }
        "transcript-edit" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio transcript-edit <transcript.json> --project NAME --duration-ms 120000 --keep 0,2 --cues 2 [--rendered-ms 20000] [--scene-cuts 0,15000]");
                return 1;
            };
            let segments = match read_segments(&file) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("FAIL transcript-edit: {e}");
                    return 1;
                }
            };
            let Some(project) = flag_value(&args, "--project") else {
                eprintln!("transcript-edit needs --project <name>");
                return 1;
            };
            let duration_ms = match flag_value(&args, "--duration-ms") {
                Some(v) => match parse_u64(&v, "--duration-ms") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => {
                    eprintln!("transcript-edit needs --duration-ms <ms>");
                    return 1;
                }
            };
            let keep = match flag_value(&args, "--keep") {
                Some(v) => match parse_usize_list(&v, "--keep") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => {
                    eprintln!("transcript-edit needs --keep <indices, e.g. 0,2>");
                    return 1;
                }
            };
            let cue_count = match flag_value(&args, "--cues") {
                Some(v) => match parse_usize(&v, "--cues") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 1,
            };
            let rendered_ms = match flag_value(&args, "--rendered-ms") {
                Some(v) => match parse_u64(&v, "--rendered-ms") {
                    Ok(x) => Some(x),
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => None,
            };
            let scene_cuts_ms = match flag_value(&args, "--scene-cuts") {
                Some(v) => match parse_u64_list(&v, "--scene-cuts") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => Vec::new(),
            };
            match engine
                .transcript_edit(TranscriptEditRequest {
                    project,
                    duration_ms,
                    segments,
                    keep,
                    cue_count,
                    rendered_ms,
                    scene_cuts_ms,
                    execute_real: has_flag(&args, "--execute-real"),
                    source_path: flag_value(&args, "--source"),
                    output_path: flag_value(&args, "--out"),
                    work_dir: flag_value(&args, "--work-dir"),
                    vertical: has_flag(&args, "--vertical"),
                })
                .await
            {
                Ok(r) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&r)
                            .unwrap_or_else(|_| format!("transcript-edit: {:?}", r))
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL transcript-edit: {e}");
                    2
                }
            }
        }
        "talking-head" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio talking-head <words.json> --takes <takes.json> --src-w 1920 --src-h 1080 --style clean [--approve]");
                return 1;
            };
            let words = match read_words(&file) {
                Ok(w) => w,
                Err(e) => {
                    eprintln!("FAIL talking-head: {e}");
                    return 1;
                }
            };
            let Some(takes_file) = flag_value(&args, "--takes") else {
                eprintln!("talking-head needs --takes <takes.json>");
                return 1;
            };
            let takes = match read_takes(&takes_file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("FAIL talking-head: {e}");
                    return 1;
                }
            };
            let parse_flag_u32 = |flag: &str, default: u32| -> Result<u32, i32> {
                match flag_value(&args, flag) {
                    Some(v) => parse_u32(&v, flag).map_err(|e| {
                        eprintln!("{e}");
                        1
                    }),
                    None => Ok(default),
                }
            };
            let src_w = match parse_flag_u32("--src-w", 1920) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let src_h = match parse_flag_u32("--src-h", 1080) {
                Ok(x) => x,
                Err(c) => return c,
            };
            let style = flag_value(&args, "--style").unwrap_or_else(|| "clean".to_string());
            // Approval gate: render refuses unless --approve is passed.
            // Say so plainly here instead of letting the engine report
            // "cancelled" (which is what an explicit decline means).
            let approved = has_flag(&args, "--approve");
            if !approved {
                eprintln!("FAIL talking-head: approval required — pass --approve to render (the pipeline stops at Styled without it; declining cancels it)");
                return 2;
            }
            match engine
                .talking_head(TalkingHeadRequest {
                    src_w,
                    src_h,
                    words,
                    takes,
                    style,
                    approved,
                    execute_real: has_flag(&args, "--execute-real"),
                    source_path: flag_value(&args, "--source"),
                    output_path: flag_value(&args, "--out"),
                    work_dir: flag_value(&args, "--work-dir"),
                })
                .await
            {
                Ok(r) => {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&r)
                            .unwrap_or_else(|_| format!("talking-head: render {:?}", r))
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL talking-head: {e}");
                    2
                }
            }
        }
        "take-one" => {
            // Rust-form workflow shape only (Agent S) — NOT a port of
            // take-one's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio take-one <spec.json> [--request-paid elevenlabs]");
                return 1;
            };
            let mut req: TakeOneRequest = match read_request(&file, "take-one spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL take-one: {e}");
                    return 1;
                }
            };
            if let Some(name) = flag_value(&args, "--request-paid") {
                req.request_paid = Some(name);
            }
            match engine.take_one(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL take-one: {e}");
                    2
                }
            }
        }
        "herk-edit" => {
            // Rust-form workflow shape only (Agent S) — the 4-step shape
            // from the inventory summary, NOT the 15 skills / 406 cards.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio herk-edit <spec.json>");
                return 1;
            };
            let req: HerkEditRequest = match read_request(&file, "herk-edit spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL herk-edit: {e}");
                    return 1;
                }
            };
            match engine.herk_edit(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL herk-edit: {e}");
                    2
                }
            }
        }
        "motion-skills" => {
            // Rust-form hub shape only (Agent S) — routes one of the
            // hub's 19 packs; gated lanes are refused, never guessed.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio motion-skills <spec.json>");
                return 1;
            };
            let req: MotionSkillsRequest = match read_request(&file, "motion-skills spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL motion-skills: {e}");
                    return 1;
                }
            };
            match engine.motion_skills(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL motion-skills: {e}");
                    2
                }
            }
        }
        "promo-film" => {
            // Rust-form workflow shape only (Agent S) — NOT a port of
            // Mort1d's code. Score synthesis / HTML render are refused.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio promo-film <spec.json>");
                return 1;
            };
            let req: PromoFilmRequest = match read_request(&file, "promo-film spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL promo-film: {e}");
                    return 1;
                }
            };
            match engine.promo_film(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL promo-film: {e}");
                    2
                }
            }
        }
        "resolve-adapter" => {
            // Rust-form adapter (Agent S): routes a Resolve MCP call to
            // an Ali Studio op or refuses it. Resolve is never called.
            if args.get(2).map(|s| s.as_str()) == Some("capabilities") {
                let report = capability_report();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report)
                        .unwrap_or_else(|_| format!("{report:?}"))
                );
                return 0;
            }
            let (Some(tool), Some(action)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio resolve-adapter <tool> <action> [--param k=v ...] | resolve-adapter capabilities");
                return 1;
            };
            let mut call = ResolveCall::new(tool, action);
            // Params in either form: `--param k=v` or `--param=k=v`.
            let mut i = 4;
            while i < args.len() {
                if let Some(v) = args[i].strip_prefix("--param=") {
                    if let Some((k, val)) = v.split_once('=') {
                        call = call.with(k, val);
                    }
                    i += 1;
                } else if args[i] == "--param" && i + 1 < args.len() {
                    if let Some((k, val)) = args[i + 1].split_once('=') {
                        call = call.with(k, val);
                    }
                    i += 2;
                } else {
                    i += 1;
                }
            }
            match engine.resolve_adapter(call).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL resolve-adapter: {e}");
                    2
                }
            }
        }
        "uncut-edit" => {
            // Rust-form workflow shape only (Agent S) — NOT a port of
            // Uncut's code. macOS-only parts and paid generators are
            // refused; transcribe is refused.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio uncut-edit <spec.json>");
                return 1;
            };
            let req: UncutRequest = match read_request(&file, "uncut-edit spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL uncut-edit: {e}");
                    return 1;
                }
            };
            match engine.uncut_edit(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL uncut-edit: {e}");
                    2
                }
            }
        }
        "declarative-edit" => {
            // editly's idea in Rust form (Agent S): renders the JSON5
            // spec to a real MP4 with ffmpeg and verifies it. This is
            // the only round-2 command that touches real media.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio declarative-edit <spec.json5> [--workdir <dir>] [--timeout <s>]");
                return 1;
            };
            let spec_text = match std::fs::read_to_string(&file) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("FAIL declarative-edit: cannot read {file}: {e}");
                    return 1;
                }
            };
            let workdir = flag_value(&args, "--workdir")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("declarative-work"));
            let timeout_secs = match flag_value(&args, "--timeout") {
                Some(v) => match parse_u64(&v, "--timeout") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 300,
            };
            match engine
                .declarative_edit(DeclarativeEditRequest {
                    spec_text,
                    workdir,
                    timeout_secs,
                })
                .await
            {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL declarative-edit: {e}");
                    2
                }
            }
        }
        "motion-plan" => {
            // Rust-form workflow shape only (Agent T) — NOT a port of
            // the motion-design skill's text. Input is a
            // caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio motion-plan <spec.json>");
                return 1;
            };
            let req: MotionPlanRequest = match read_request(&file, "motion-plan spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL motion-plan: {e}");
                    return 1;
                }
            };
            match engine.motion_plan(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL motion-plan: {e}");
                    2
                }
            }
        }
        "yap-studio" => {
            // Rust-form workflow shape only (Agent T) — NOT a port of
            // yap-studio's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio yap-studio <spec.json>");
                return 1;
            };
            let req: YapRequest = match read_request(&file, "yap-studio spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL yap-studio: {e}");
                    return 1;
                }
            };
            match engine.yap_studio(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL yap-studio: {e}");
                    2
                }
            }
        }
        "transcribe-cpp" => {
            // whisper.cpp subprocess driver (Agent T). Draft timing;
            // the binary and model are never downloaded — a missing
            // one is MissingTool, exit 2.
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio transcribe-cpp <input> --model <ggml.bin> --lang fa [--binary <whisper-cli>] [--out <out.srt>] [--threads N] [--timeout S]");
                return 1;
            };
            let model = flag_value(&args, "--model").map(PathBuf::from);
            let binary = flag_value(&args, "--binary").map(PathBuf::from);
            let lang = match flag_value(&args, "--lang") {
                Some(l) if l.eq_ignore_ascii_case("auto") => Language::Auto,
                Some(l) => Language::Code(l),
                None => Language::Auto,
            };
            let threads = match flag_value(&args, "--threads") {
                Some(v) => match parse_usize(&v, "--threads") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 0,
            };
            let timeout_secs = match flag_value(&args, "--timeout") {
                Some(v) => match parse_u64(&v, "--timeout") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 0,
            };
            let out_srt = flag_value(&args, "--out").map(PathBuf::from);
            match engine
                .transcribe_cpp(TranscribeCppRequest {
            execute_real: false,
                    input: PathBuf::from(&input),
                    opts: TranscribeOptions {
                        binary,
                        model,
                        language: lang,
                        split_on_word: true,
                        threads,
                        timeout_secs,
                    },
                    out_srt,
                })
                .await
            {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL transcribe-cpp: {e}");
                    2
                }
            }
        }
        "vawe-render" => {
            // vawe Lane A render (Agent T): seek(t) HTML -> Chrome
            // screenshots -> ffmpeg MP4, verified with ffprobe.
            let Some(html) = flag_value(&args, "--html") else {
                eprintln!("usage: ali-studio vawe-render --html <scene.html> --out <out.mp4> --duration 2 [--fps 30] [--width 640] [--height 360]");
                return 1;
            };
            let Some(out) = flag_value(&args, "--out") else {
                eprintln!("vawe-render needs --out <file>");
                return 1;
            };
            let duration_s = match flag_value(&args, "--duration") {
                Some(v) => match parse_f64(&v, "--duration") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => {
                    eprintln!("vawe-render needs --duration <seconds>");
                    return 1;
                }
            };
            let fps = match flag_value(&args, "--fps") {
                Some(v) => match parse_u32(&v, "--fps") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 30,
            };
            let width = match flag_value(&args, "--width") {
                Some(v) => match parse_u32(&v, "--width") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 640,
            };
            let height = match flag_value(&args, "--height") {
                Some(v) => match parse_u32(&v, "--height") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 360,
            };
            match engine
                .vawe_render(VaweRequest {
                    html: PathBuf::from(&html),
                    out: PathBuf::from(&out),
                    duration_s,
                    fps,
                    width,
                    height,
                })
                .await
            {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL vawe-render: {e}");
                    2
                }
            }
        }
        "frame-motion" => {
            // Rust-form deterministic render shape only (Agent T) —
            // NOT a port of frame-motion's code. Input is a
            // caller-supplied spec JSON; render_out renders via vawe.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio frame-motion <spec.json>");
                return 1;
            };
            let req: FrameMotionRequest = match read_request(&file, "frame-motion spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL frame-motion: {e}");
                    return 1;
                }
            };
            match engine.frame_motion(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL frame-motion: {e}");
                    2
                }
            }
        }
        "remotion-render" => {
            // Remotion Lane B plan only (Agent T) — licence-gated,
            // command recorded never executed; no real Remotion
            // render has run here.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio remotion-render <spec.json> [--eligibility individual]");
                return 1;
            };
            let mut req: RemotionRequest = match read_request(&file, "remotion-render spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL remotion-render: {e}");
                    return 1;
                }
            };
            if let Some(name) = flag_value(&args, "--eligibility") {
                req.eligibility = Some(name);
            }
            match engine.remotion_render(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL remotion-render: {e}");
                    2
                }
            }
        }
        "thumbnail" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // thumbforge's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio thumbnail <spec.json>");
                return 1;
            };
            let req: ThumbnailRequest = match read_request(&file, "thumbnail spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL thumbnail: {e}");
                    return 1;
                }
            };
            match engine.thumbnail(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL thumbnail: {e}");
                    2
                }
            }
        }
        "explainer-canvas" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // motion-canvas's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio explainer-canvas <spec.json>");
                return 1;
            };
            let req: ExplainerCanvasRequest = match read_request(&file, "explainer-canvas spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL explainer-canvas: {e}");
                    return 1;
                }
            };
            match engine.explainer_canvas(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL explainer-canvas: {e}");
                    2
                }
            }
        }
        "vedit-edit" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // vedit's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio vedit-edit <spec.json>");
                return 1;
            };
            let req: VeditRequest = match read_request(&file, "vedit-edit spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL vedit-edit: {e}");
                    return 1;
                }
            };
            match engine.vedit_edit(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL vedit-edit: {e}");
                    2
                }
            }
        }
        "ripclips" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // ripclips' code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio ripclips <spec.json>");
                return 1;
            };
            let req: RipClipsRequest = match read_request(&file, "ripclips spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL ripclips: {e}");
                    return 1;
                }
            };
            match engine.ripclips(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL ripclips: {e}");
                    2
                }
            }
        }
        "explainroo" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // explainroo's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio explainroo <spec.json>");
                return 1;
            };
            let req: ExplainrooRequest = match read_request(&file, "explainroo spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL explainroo: {e}");
                    return 1;
                }
            };
            match engine.explainroo(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL explainroo: {e}");
                    2
                }
            }
        }
        "makemyclip" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // makemyclip's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio makemyclip <spec.json>");
                return 1;
            };
            let req: MakeMyClipRequest = match read_request(&file, "makemyclip spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL makemyclip: {e}");
                    return 1;
                }
            };
            match engine.makemyclip(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL makemyclip: {e}");
                    2
                }
            }
        }
        "rank-clips" => {
            // Rust-form local-only ranking only (Agent U) — NOT a port
            // of autoclip's code; scores are local, NOT LLM scores.
            // Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio rank-clips <spec.json>");
                return 1;
            };
            let req: RankClipsRequest = match read_request(&file, "rank-clips spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL rank-clips: {e}");
                    return 1;
                }
            };
            match engine.rank_clips(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL rank-clips: {e}");
                    2
                }
            }
        }
        "html-anim" => {
            // Rust-form workflow shape only (Agent U) — NOT a port of
            // html-animation's code. Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio html-anim <spec.json>");
                return 1;
            };
            let req: HtmlAnimRequest = match read_request(&file, "html-anim spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL html-anim: {e}");
                    return 1;
                }
            };
            match engine.html_anim(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL html-anim: {e}");
                    2
                }
            }
        }
        "transcribe-fast" => {
            // faster-whisper draft driver (Agent U). Draft timing
            // ("rough" on every segment); the model is a local path
            // only and is never downloaded — a missing one is
            // MissingTool, exit 2.
            let Some(input) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio transcribe-fast <input> --model <model> --lang fa [--python <python>] [--sidecar <transcribe.py>] [--out <out.srt>] [--timeout S]");
                return 1;
            };
            let Some(model) = flag_value(&args, "--model") else {
                eprintln!("transcribe-fast needs --model <local model path>");
                return 1;
            };
            let lang = flag_value(&args, "--lang");
            let python = flag_value(&args, "--python");
            let sidecar = flag_value(&args, "--sidecar");
            let timeout_secs = match flag_value(&args, "--timeout") {
                Some(v) => match parse_u64(&v, "--timeout") {
                    Ok(x) => x,
                    Err(e) => {
                        eprintln!("{e}");
                        return 1;
                    }
                },
                None => 0,
            };
            let out_srt = flag_value(&args, "--out");
            match engine
                .transcribe_fast(TranscribeFastRequest {
            execute_real: false,
                    input,
                    model,
                    lang,
                    python,
                    sidecar,
                    timeout_secs,
                    out_srt,
                })
                .await
            {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL transcribe-fast: {e}");
                    2
                }
            }
        }
        "montage" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // OpenMontage's code (AGPLv3: never copied, never invoked).
            // Input is a caller-supplied spec JSON.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio montage <spec.json>");
                return 1;
            };
            let req: MontageRequest = match read_request(&file, "montage spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL montage: {e}");
                    return 1;
                }
            };
            match engine.montage(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL montage: {e}");
                    2
                }
            }
        }
        "openmotion" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // OpenMotion's code. Licence Apache-2.0 per secondary
            // sources only, NOT verified from the LICENSE file.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio openmotion <spec.json>");
                return 1;
            };
            let req: OpenMotionRequest = match read_request(&file, "openmotion spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL openmotion: {e}");
                    return 1;
                }
            };
            match engine.openmotion(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL openmotion: {e}");
                    2
                }
            }
        }
        "chatcut" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // OpenChatCut's code (AGPL-3.0-or-later: never copied).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio chatcut <spec.json>");
                return 1;
            };
            let req: OpenChatCutRequest = match read_request(&file, "chatcut spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL chatcut: {e}");
                    return 1;
                }
            };
            match engine.chatcut(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL chatcut: {e}");
                    2
                }
            }
        }
        "motlab" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // motlab's code. Real render runs the published
            // @motlab/cli, never vendored here.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio motlab <spec.json>");
                return 1;
            };
            let req: MotlabRequest = match read_request(&file, "motlab spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL motlab: {e}");
                    return 1;
                }
            };
            match engine.motlab(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL motlab: {e}");
                    2
                }
            }
        }
        "hypit-clone" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // Hypit's code (modified Apache-2.0: no multi-tenant SaaS,
            // no commercial redistribution without a licence).
            // Face-swap / identity generation and copying reference
            // footage are refused Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio hypit-clone <spec.json>");
                return 1;
            };
            let req: HypitRequest = match read_request(&file, "hypit-clone spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL hypit-clone: {e}");
                    return 1;
                }
            };
            match engine.hypit_clone(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL hypit-clone: {e}");
                    2
                }
            }
        }
        "baocut" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // BaoCut's code (source-available Community License:
            // commercialising the software itself needs a separate
            // licence).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio baocut <spec.json>");
                return 1;
            };
            let req: BaoCutRequest = match read_request(&file, "baocut spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL baocut: {e}");
                    return 1;
                }
            };
            match engine.baocut(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL baocut: {e}");
                    2
                }
            }
        }
        "kinetograph" => {
            // Rust-form workflow shape only (Agent W) — NOT a port of
            // kinetograph's code. Lane K: third render lane, plan
            // only (no GPU compositor here); real render stays
            // Unsupported until the binary is installed AND a GPU
            // compositor is available.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio kinetograph <spec.json>");
                return 1;
            };
            let req: KinetographRequest = match read_request(&file, "kinetograph spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL kinetograph: {e}");
                    return 1;
                }
            };
            match engine.kinetograph(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL kinetograph: {e}");
                    2
                }
            }
        }
        "storyline" => {
            // Rust-form workflow shape only (Agent X, round 6) — NOT a
            // port of FireRed-OpenStoryline's code. Intention-driven
            // editing; LLM generation stays Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio storyline <spec.json>");
                return 1;
            };
            let req: StorylineRequest = match read_request(&file, "storyline spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL storyline: {e}");
                    return 1;
                }
            };
            match engine.storyline(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL storyline: {e}");
                    2
                }
            }
        }
        "pireel" => {
            // Rust-form workflow shape only (Agent X, round 6) — NOT a
            // port of Pireel's code (AGPL-3.0). Editor workbench;
            // transcribe stays Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio pireel <spec.json>");
                return 1;
            };
            let req: PireelRequest = match read_request(&file, "pireel spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL pireel: {e}");
                    return 1;
                }
            };
            match engine.pireel(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL pireel: {e}");
                    2
                }
            }
        }
        "gsap-timeline" => {
            // Rust-form workflow shape only (Agent X, round 6) — NOT a
            // port of GSAP's code; the GSAP runtime is never vendored
            // or executed (proprietary licence). Timeline/tween/ease
            // as pure functions of frame, rendered by Lane A.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio gsap-timeline <spec.json>");
                return 1;
            };
            let req: GsapTimelineRequest = match read_request(&file, "gsap-timeline spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL gsap-timeline: {e}");
                    return 1;
                }
            };
            match engine.gsap_timeline(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL gsap-timeline: {e}");
                    2
                }
            }
        }
        "opentake" => {
            // Rust-form workflow shape only (Agent X, round 6) — NOT a
            // port of OpenTake's code (GPL-3.0). Project flow +
            // capability-filtered tool routing; generation,
            // transcription, semantic search and the wgpu compositor
            // stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio opentake <spec.json>");
                return 1;
            };
            let req: OpenTakeRequest = match read_request(&file, "opentake spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL opentake: {e}");
                    return 1;
                }
            };
            match engine.opentake(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL opentake: {e}");
                    2
                }
            }
        }
        "lossless-cut" => {
            // Rust-form workflow shape only (Agent X, round 6) — NOT a
            // port of LosslessCut's code (GPL-2.0). Stream-copy cut
            // plans only; smart cut and effects stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio lossless-cut <spec.json>");
                return 1;
            };
            let req: LosslessCutRequest = match read_request(&file, "lossless-cut spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL lossless-cut: {e}");
                    return 1;
                }
            };
            match engine.lossless_cut(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL lossless-cut: {e}");
                    2
                }
            }
        }
        "oxframe" => {
            // Rust-form workflow shape only (Agent X, round 6) — NOT a
            // port of oxframe's code. Lane C: the Rust-native render
            // lane (plan only here — no oxframe runtime, no GPU).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio oxframe <spec.json>");
                return 1;
            };
            let req: OxframeRequest = match read_request(&file, "oxframe spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL oxframe: {e}");
                    return 1;
                }
            };
            match engine.oxframe(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL oxframe: {e}");
                    2
                }
            }
        }
        "concat-project" => {
            // Rust-form workflow shape only (Agent Z, round 7) — NOT a
            // port of Concat's code (AGPL-3.0-or-later). Plain `concat`
            // is already the engine multi-file concat command, so the
            // Concat workflow shape is `concat-project` to avoid
            // shadowing it. Transcribe / TTS / background removal /
            // enhance / voice isolation stay Unsupported; speed != 1.0
            // and non-cross_dissolve transitions refuse the render plan.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio concat-project <spec.json>");
                return 1;
            };
            let req: ConcatProjectRequest = match read_request(&file, "concat-project spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL concat-project: {e}");
                    return 1;
                }
            };
            match engine.concat_project(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL concat-project: {e}");
                    2
                }
            }
        }
        "picasso-suite" => {
            // Rust-form workflow shape only (Agent Z, round 7) — NOT a
            // port of Picasso Suite's code (GPL-3.0-or-later). Real
            // colour grading, real per-track mixing, .drp import and
            // FCP XML / AAF / EDL export stay Unsupported; speed != 1.0
            // and multicam stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio picasso-suite <spec.json>");
                return 1;
            };
            let req: PicassoSuiteRequest = match read_request(&file, "picasso-suite spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL picasso-suite: {e}");
                    return 1;
                }
            };
            match engine.picasso_suite(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL picasso-suite: {e}");
                    2
                }
            }
        }
        "autosubs" => {
            // Rust-form workflow shape only (Agent Z, round 7) — NOT a
            // port of AutoSubs' code (MIT). Transcribe, diarization,
            // translation and send-to-editor stay Unsupported (no model
            // weights, no editor); MMS word alignment stays Unsupported
            // (CC BY-NC weights, never downloaded).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio autosubs <spec.json>");
                return 1;
            };
            let req: AutoSubsRequest = match read_request(&file, "autosubs spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL autosubs: {e}");
                    return 1;
                }
            };
            match engine.autosubs(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL autosubs: {e}");
                    2
                }
            }
        }
        "lottie-author" => {
            // Rust-form workflow shape only (Agent AA, round 8) — NOT
            // a port of diffusionstudio/lottie's code (MIT). The Lottie
            // scene becomes a Lane A job (light player build only);
            // expressions are refused Unsupported, remote assets Input.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio lottie-author <spec.json>");
                return 1;
            };
            let req: LottieAuthorRequest = match read_request(&file, "lottie-author spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL lottie-author: {e}");
                    return 1;
                }
            };
            match engine.lottie_author(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL lottie-author: {e}");
                    2
                }
            }
        }
        "stickman" => {
            // Rust-form workflow shape only (Agent AA, round 8) — NOT
            // a port of stickman-video-director's code (MIT). Code
            // Engine renders locally (Lane A plan); Model Engine
            // delivers prompts. Voiceover / image / video-model
            // generation and the SFX library stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio stickman <spec.json>");
                return 1;
            };
            let req: StickmanRequest = match read_request(&file, "stickman spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL stickman: {e}");
                    return 1;
                }
            };
            match engine.stickman(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL stickman: {e}");
                    2
                }
            }
        }
        "musetalk" => {
            // Rust-form workflow shape only (Agent AA, round 8) — NOT
            // a port of MuseTalk's code (MIT). Lane D (model-inference
            // lane): consent hard gate first — a real person without
            // valid written consent is refused Cancelled. Inference,
            // training and realtime stay Unsupported; unmeasured sync
            // is NotMeasured.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio musetalk <spec.json>");
                return 1;
            };
            let req: MuseTalkRequest = match read_request(&file, "musetalk spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL musetalk: {e}");
                    return 1;
                }
            };
            match engine.musetalk(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL musetalk: {e}");
                    2
                }
            }
        }
        "eyes-index" => {
            // Rust-form workflow shape only (Agent AA, round 8) — NOT
            // a port of claude-eyes' code (MIT). Local video indexer:
            // five tracks from caller-supplied measurements, search,
            // editing DNA. Transcribe and OCR stay Unsupported; URL
            // indexing stays Unsupported (yt-dlp invoke-only).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio eyes-index <spec.json>");
                return 1;
            };
            let req: EyesIndexRequest = match read_request(&file, "eyes-index spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL eyes-index: {e}");
                    return 1;
                }
            };
            match engine.eyes_index(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL eyes-index: {e}");
                    2
                }
            }
        }
        "whisperx" => {
            // Rust-form workflow shape only (Agent AA, round 8) — NOT
            // a port of WhisperX's code (BSD-2-Clause). Word-timestamp
            // + diarization shape over caller-supplied VAD intervals
            // and segments. transcribe stays Unsupported (no engine,
            // no weights); fa word timings are refused NotMeasured
            // until the listed HF candidate is tested on real Persian
            // speech; --no_align gives segment-level rough timing.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio whisperx <spec.json>");
                return 1;
            };
            let req: WhisperXRequest = match read_request(&file, "whisperx spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL whisperx: {e}");
                    return 1;
                }
            };
            match engine.whisperx(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL whisperx: {e}");
                    2
                }
            }
        }
        "hyperframes" => {
            // Rust-form workflow shape only (Agent AB, round 9) — NOT
            // a port of heygen-com/hyperframes' code (Apache-2.0).
            // HTML composition + seek adapters + lint + frame.md tokens
            // -> Lane A render plan. Wall-clock animation and CDN
            // fetches are refused by lint as input errors; cloud/Lambda
            // render, Studio Pro and share stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio hyperframes <spec.json>");
                return 1;
            };
            let req: HyperframesRequest = match read_request(&file, "hyperframes spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL hyperframes: {e}");
                    return 1;
                }
            };
            match engine.hyperframes(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL hyperframes: {e}");
                    2
                }
            }
        }
        "shotcut" => {
            // Rust-form workflow shape only (Agent AB, round 9) — NOT
            // a port of Shotcut's code (GPL-3.0; original re-expression
            // only). Playlist -> timeline -> filters -> cross-dissolve
            // only -> review -> export plan + CMX3600 EDL -> verify ->
            // deliver. Speed != 1.0, MLT render, GPU effects, wipes
            // and multicam stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio shotcut <spec.json>");
                return 1;
            };
            let req: ShotcutRequest = match read_request(&file, "shotcut spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL shotcut: {e}");
                    return 1;
                }
            };
            match engine.shotcut(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL shotcut: {e}");
                    2
                }
            }
        }
        "kdenlive" => {
            // Rust-form workflow shape only (Agent AB, round 9) — NOT
            // a port of Kdenlive's code (GPL-3.0; original re-expression
            // only). Bin -> proxies -> multitrack timeline -> 3-point
            // edit -> effects -> subtitles (caller transcript only) ->
            // review -> render plan -> verify -> deliver. Speed != 1.0,
            // MLT render, wipes, multicam and transcribe stay
            // Unsupported (no weights).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio kdenlive <spec.json>");
                return 1;
            };
            let req: KdenliveRequest = match read_request(&file, "kdenlive spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL kdenlive: {e}");
                    return 1;
                }
            };
            match engine.kdenlive(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL kdenlive: {e}");
                    2
                }
            }
        }
        "olive" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of Olive's code (GPL-3.0; original re-expression
            // only). Media -> timeline -> razor / ripple / slide / slip
            // -> node graph -> audio mix -> review -> export plan ->
            // verify -> deliver. VST and audio stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio olive <spec.json>");
                return 1;
            };
            let req: OliveRequest = match read_request(&file, "olive spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL olive: {e}");
                    return 1;
                }
            };
            match engine.olive(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL olive: {e}");
                    2
                }
            }
        }
        "natron" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of Natron's code (GPL-2.0; original re-expression
            // only). Node graph (Kahn topo order, exactly one Write
            // node) -> keyframe curves (pure function of frame) ->
            // review -> render plan as data -> deliver. OpenFx and
            // keyer nodes stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio natron <spec.json>");
                return 1;
            };
            let req: NatronRequest = match read_request(&file, "natron spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL natron: {e}");
                    return 1;
                }
            };
            match engine.natron(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL natron: {e}");
                    2
                }
            }
        }
        "blender-vse" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of Blender VSE's code (GPL-3.0; original
            // re-expression only). Strips -> soft / hard cut -> effect
            // strips routed -> proxy plan -> review -> render plan ->
            // verify -> deliver. Speed != 1.0 stays Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio blender-vse <spec.json>");
                return 1;
            };
            let req: BlenderVseRequest = match read_request(&file, "blender-vse spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL blender-vse: {e}");
                    return 1;
                }
            };
            match engine.blender_vse(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL blender-vse: {e}");
                    2
                }
            }
        }
        "obs" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of OBS Studio's code (GPL-2.0; original
            // re-expression only). Scenes / sources / filters ->
            // session (Studio Mode, preview, transition) -> recording
            // plan (ffmpeg argv as data) -> verify -> stream plan
            // recorded as refused. Streaming / go_live and live
            // capture stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio obs <spec.json>");
                return 1;
            };
            let req: ObsRequest = match read_request(&file, "obs spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL obs: {e}");
                    return 1;
                }
            };
            match engine.obs(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL obs: {e}");
                    2
                }
            }
        }
        "openshot" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of OpenShot's code (GPL-3.0; original
            // re-expression only). Frame-accurate razor cuts -> Bezier
            // keyframes -> effects -> titles + SRT -> review ->
            // export plan -> audio mix -> deliver. Speed != 1.0,
            // chroma key, 3D titles and hardware encode stay
            // Unsupported; transcribe stays Unsupported (no weights).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio openshot <spec.json>");
                return 1;
            };
            let req: OpenShotRequest = match read_request(&file, "openshot spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL openshot: {e}");
                    return 1;
                }
            };
            match engine.openshot(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL openshot: {e}");
                    2
                }
            }
        }
        "flowblade" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of Flowblade's code (GPL-3.0; original
            // re-expression only). Insert editing -> Range Log ->
            // compositors / wipes / filters (catalog as data) -> batch
            // queue -> review -> render plan (ffmpeg argv as data) ->
            // deliver. MLT render, GPU encoding, generators and G'Mic
            // stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio flowblade <spec.json>");
                return 1;
            };
            let req: FlowbladeRequest = match read_request(&file, "flowblade spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL flowblade: {e}");
                    return 1;
                }
            };
            match engine.flowblade(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL flowblade: {e}");
                    2
                }
            }
        }
        "pitivi" => {
            // Rust-form workflow shape only (Agent AC, round 10) — NOT
            // a port of Pitivi's code (LGPL-2.1; original re-expression
            // only). Layers -> linked clips -> magnetic snap ->
            // frame-exact split -> CrossDissolve transitions -> titles
            // -> Ken Burns -> audio curves -> review -> render preset
            // -> render plan -> verify -> deliver. Object tracking,
            // beat detection, auto-align, nested timelines and GES
            // render stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio pitivi <spec.json>");
                return 1;
            };
            let req: PitiviRequest = match read_request(&file, "pitivi spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL pitivi: {e}");
                    return 1;
                }
            };
            match engine.pitivi(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL pitivi: {e}");
                    2
                }
            }
        }
        "motion" => {
            // Rust-form workflow shape only (Agent AB, round 9) — NOT
            // a port of motiondivision/motion's code (MIT core).
            // Paused timeline, springs time-integrated at 240 Hz, seek
            // contract controls.time = frame / fps. Wall-clock loops,
            // Date.now(), unseeded randomness and network fetches at
            // render time are refused Input by SceneSpec validation;
            // Motion+ stays Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio motion <spec.json>");
                return 1;
            };
            let req: MotionRequest = match read_request(&file, "motion spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL motion: {e}");
                    return 1;
                }
            };
            match engine.motion(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL motion: {e}");
                    2
                }
            }
        }
        "lottie-render" => {
            // Rust-form workflow shape only (Agent AB, round 9) — NOT
            // a port of airbnb/lottie-web's code (MIT). Seekable
            // player (goToAndStop) + Lane A render plan, light build
            // only. The full build is refused Unsupported (it contains
            // one eval(, the light build zero); expressions and remote
            // assets are refused; a failed frame check delivers
            // nothing.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio lottie-render <spec.json>");
                return 1;
            };
            let req: LottiePlayerRequest = match read_request(&file, "lottie-render spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL lottie-render: {e}");
                    return 1;
                }
            };
            match engine.lottie_render(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL lottie-render: {e}");
                    2
                }
            }
        }
        "threejs" => {
            // Rust-form workflow shape only (Agent AB, round 9) — NOT
            // a port of CloudAI-X/threejs-skills' code (MIT). 13 skills
            // as data -> seekable scene spec (three@0.186, vendored
            // locally) -> source scan -> frame check -> Lane A render
            // plan -> review -> deliver. The real WebGL2 render stays
            // in the work dir (no GPU / SwiftShader here); the crate
            // produces the plan only.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio threejs <spec.json>");
                return 1;
            };
            let req: ThreeJsRequest = match read_request(&file, "threejs spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL threejs: {e}");
                    return 1;
                }
            };
            match engine.threejs(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL threejs: {e}");
                    2
                }
            }
        }
        "manim" => {
            // Rust-form workflow shape only (Agent AD, round 11) — NOT
            // a port of Manim Community Edition's Python code (MIT).
            // Scene -> construct (play / wait) -> review (bar 8/10,
            // max 3 rounds) -> Lane A render plan (exact ffmpeg
            // command as data) -> deliver, verified only from a
            // caller-supplied measurement. Tex / MathTex and 3-D /
            // OpenGL stay Unsupported (no TeX, no GPU here).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio manim <spec.json>");
                return 1;
            };
            let req: ManimRequest = match read_request(&file, "manim spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL manim: {e}");
                    return 1;
                }
            };
            match engine.manim(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL manim: {e}");
                    2
                }
            }
        }
        "animejs" => {
            // Rust-form workflow shape only (Agent AD, round 11) — NOT
            // a port of juliangarnier/anime's code (MIT, v5.0.0).
            // Tweens (31 easings, stagger, loops) on a timeline,
            // every value a pure function of frame -> frame check ->
            // Lane A render plan -> deliver. Wall-clock playback,
            // draggable, scroll observers and live randomness stay
            // Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio animejs <spec.json>");
                return 1;
            };
            let req: AnimejsRequest = match read_request(&file, "animejs spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL animejs: {e}");
                    return 1;
                }
            };
            match engine.animejs(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL animejs: {e}");
                    2
                }
            }
        }
        "rive" => {
            // Rust-form workflow shape only (Agent AD, round 11) — NOT
            // a port of rive-app/rive-runtime's C++ code (MIT) and it
            // does NOT decode .riv files. Artboard + state machine
            // driven by an ahead-of-time input schedule, a pure
            // function of frame -> frame check -> Lane A render plan
            // -> review -> deliver. Live inputs, .riv decoding and
            // GPU vector rendering stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio rive <spec.json>");
                return 1;
            };
            let req: RiveRequest = match read_request(&file, "rive spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL rive: {e}");
                    return 1;
                }
            };
            match engine.rive(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL rive: {e}");
                    2
                }
            }
        }
        "kokoro-tts" => {
            // Rust-form workflow shape only (Agent AD, round 11) — NOT
            // a port of hexgrad/kokoro's Python code (Apache-2.0 code
            // + weights). Text -> chunks -> synthesis plan -> audio
            // plan (24 kHz mono, mix under video at -14 LUFS).
            // synthesize() stays Unsupported (no ~325 MB weights
            // downloaded, no model runs); Persian (fa) is refused
            // Input (Kokoro has no fa language).
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio kokoro-tts <spec.json>");
                return 1;
            };
            let req: KokoroRequest = match read_request(&file, "kokoro-tts spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL kokoro-tts: {e}");
                    return 1;
                }
            };
            match engine.kokoro_tts(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL kokoro-tts: {e}");
                    2
                }
            }
        }
        "openvideogen" => {
            // Rust-form workflow shape only (Agent AD, round 11) — NOT
            // a port of ParisNeo/OpenVideoGen's code (Apache-2.0).
            // Job-queue shape ONLY: validate -> queue -> Loading ->
            // Generating (only when the caller attests the weights
            // licence was verified) -> Completed only from a
            // caller-supplied, already-generated file. generate()
            // stays Unsupported; video generation is out of scope.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio openvideogen <spec.json>");
                return 1;
            };
            let req: OpenVideoGenRequest = match read_request(&file, "openvideogen spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL openvideogen: {e}");
                    return 1;
                }
            };
            match engine.openvideogen(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL openvideogen: {e}");
                    2
                }
            }
        }
        "diffusion-editor" => {
            // Rust-form workflow shape only (Agent AD, round 11) — NOT
            // a port of diffusionstudio/editor's code (MPL-2.0). Open
            // a JSX stage/scene project -> canvas write-back edits ->
            // structural check -> review (bar 8/10, max 3 rounds) ->
            // export plan (container-codec swap rules) -> deliver.
            // The running app, transcribe, generate / job, listen,
            // segment and fonts stay Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio diffusion-editor <spec.json>");
                return 1;
            };
            let req: DiffusionEditorRequest = match read_request(&file, "diffusion-editor spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL diffusion-editor: {e}");
                    return 1;
                }
            };
            match engine.diffusion_editor(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL diffusion-editor: {e}");
                    2
                }
            }
        }
        "opencut" => {
            // Rust-form workflow shape only (Agent AE, round 12) — NOT
            // a port of OpenCut's code (MIT). Project -> media import
            // -> multitrack timeline edit (split/trim/ripple, text,
            // cross-dissolve) -> review (bar 8/10, max 3 rounds) ->
            // export plan (reels/shorts/tiktok) -> deliver. Plugins
            // are declarations routed to Ali Studio ops or refused;
            // transcribe and AI generation (paid fal.ai) stay
            // Unsupported.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio opencut <spec.json>");
                return 1;
            };
            let req: OpenCutRequest = match read_request(&file, "opencut spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL opencut: {e}");
                    return 1;
                }
            };
            match engine.opencut(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL opencut: {e}");
                    2
                }
            }
        }
        "vsdc" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio vsdc <spec.json>");
                return 1;
            };
            let req: VsdcRequest = match read_request(&file, "vsdc spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL vsdc: {e}");
                    return 1;
                }
            };
            match engine.vsdc(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL vsdc: {e}");
                    2
                }
            }
        }
        "davinci-resolve" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio davinci-resolve <spec.json>");
                return 1;
            };
            let req: DavinciResolveRequest = match read_request(&file, "davinci-resolve spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL davinci-resolve: {e}");
                    return 1;
                }
            };
            match engine.davinci_resolve(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL davinci-resolve: {e}");
                    2
                }
            }
        }
        "avid" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio avid <spec.json>");
                return 1;
            };
            let req: AvidRequest = match read_request(&file, "avid spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL avid: {e}");
                    return 1;
                }
            };
            match engine.avid(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL avid: {e}");
                    2
                }
            }
        }
        "grease-pencil" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio grease-pencil <spec.json>");
                return 1;
            };
            let req: GreasePencilRequest = match read_request(&file, "grease-pencil spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL grease-pencil: {e}");
                    return 1;
                }
            };
            match engine.grease_pencil(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL grease-pencil: {e}");
                    2
                }
            }
        }
        "krita-animation" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio krita-animation <spec.json>");
                return 1;
            };
            let req: KritaAnimationRequest = match read_request(&file, "krita-animation spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL krita-animation: {e}");
                    return 1;
                }
            };
            match engine.krita_animation(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL krita-animation: {e}");
                    2
                }
            }
        }
        "opentoonz" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio opentoonz <spec.json>");
                return 1;
            };
            let req: OpenToonzRequest = match read_request(&file, "opentoonz spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL opentoonz: {e}");
                    return 1;
                }
            };
            match engine.opentoonz(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL opentoonz: {e}");
                    2
                }
            }
        }
        "synfig" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio synfig <spec.json>");
                return 1;
            };
            let req: SynfigRequest = match read_request(&file, "synfig spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL synfig: {e}");
                    return 1;
                }
            };
            match engine.synfig(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL synfig: {e}");
                    2
                }
            }
        }
        "pencil2d" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio pencil2d <spec.json>");
                return 1;
            };
            let req: Pencil2dRequest = match read_request(&file, "pencil2d spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL pencil2d: {e}");
                    return 1;
                }
            };
            match engine.pencil2d(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL pencil2d: {e}");
                    2
                }
            }
        }
        "tupitube" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio tupitube <spec.json>");
                return 1;
            };
            let req: TupiTubeRequest = match read_request(&file, "tupitube spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL tupitube: {e}");
                    return 1;
                }
            };
            match engine.tupitube(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL tupitube: {e}");
                    2
                }
            }
        }
        "wick" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio wick <spec.json>");
                return 1;
            };
            let req: WickRequest = match read_request(&file, "wick spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL wick: {e}");
                    return 1;
                }
            };
            match engine.wick(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL wick: {e}");
                    2
                }
            }
        }
        "enve" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio enve <spec.json>");
                return 1;
            };
            let req: EnveRequest = match read_request(&file, "enve spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL enve: {e}");
                    return 1;
                }
            };
            match engine.enve(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL enve: {e}");
                    2
                }
            }
        }
        "glaxnimate" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio glaxnimate <spec.json>");
                return 1;
            };
            let req: GlaxnimateRequest = match read_request(&file, "glaxnimate spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL glaxnimate: {e}");
                    return 1;
                }
            };
            match engine.glaxnimate(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL glaxnimate: {e}");
                    2
                }
            }
        }
        "tahoma2d" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio tahoma2d <spec.json>");
                return 1;
            };
            let req: Tahoma2dRequest = match read_request(&file, "tahoma2d spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL tahoma2d: {e}");
                    return 1;
                }
            };
            match engine.tahoma2d(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL tahoma2d: {e}");
                    2
                }
            }
        }
        "aseprite" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio aseprite <spec.json>");
                return 1;
            };
            let req: AsepriteRequest = match read_request(&file, "aseprite spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL aseprite: {e}");
                    return 1;
                }
            };
            match engine.aseprite(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL aseprite: {e}");
                    2
                }
            }
        }
        "piskel" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio piskel <spec.json>");
                return 1;
            };
            let req: PiskelRequest = match read_request(&file, "piskel spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL piskel: {e}");
                    return 1;
                }
            };
            match engine.piskel(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL piskel: {e}");
                    2
                }
            }
        }
        "libresprite" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio libresprite <spec.json>");
                return 1;
            };
            let req: LibreSpriteRequest = match read_request(&file, "libresprite spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL libresprite: {e}");
                    return 1;
                }
            };
            match engine.libresprite(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL libresprite: {e}");
                    2
                }
            }
        }
        "media-import" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio media-import <file> [--thumb-dir DIR]");
                return 1;
            };
            let thumb = flag_value(&args, "--thumb-dir").map(PathBuf::from);
            match ali_studio::media::import_media(std::path::Path::new(&file), thumb.as_deref()) {
                Ok(item) => print_json(&item),
                Err(e) => { eprintln!("FAIL media-import: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "waveform" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio waveform <file> [buckets]");
                return 1;
            };
            let buckets: usize = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(256);
            match ali_studio::media::waveform_peaks(std::path::Path::new(&file), buckets) {
                Ok(w) => print_json(&w),
                Err(e) => { eprintln!("FAIL waveform: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "proxy" => {
            let (Some(file), Some(dir)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio proxy <file> <out-dir>");
                return 1;
            };
            match ali_studio::media::make_proxy(std::path::Path::new(&file), std::path::Path::new(&dir)) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL proxy: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "chapters-youtube" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio chapters-youtube <project.aliproject>");
                return 1;
            };
            match ali_studio::project_file::AliProject::load(std::path::Path::new(&file))
                .and_then(|ap| ali_studio::media::youtube_chapters_text(&ap.project))
            {
                Ok(text) => { print!("{text}"); 0 }
                Err(e) => { eprintln!("FAIL chapters-youtube: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "chapters-embed" => {
            let (Some(input), Some(output), Some(file)) =
                (args.get(2).cloned(), args.get(3).cloned(), args.get(4).cloned())
            else {
                eprintln!("usage: ali-studio chapters-embed <in.mp4> <out.mp4> <project.aliproject>");
                return 1;
            };
            let r = ali_studio::project_file::AliProject::load(std::path::Path::new(&file))
                .and_then(|ap| ali_studio::media::embed_chapters(
                    std::path::Path::new(&input), std::path::Path::new(&output), &ap.project));
            match r {
                Ok(n) => { println!("embedded {n} chapter(s) -> {output} (verified by ffprobe)"); 0 }
                Err(e) => { eprintln!("FAIL chapters-embed: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "relink" => {
            let (Some(file), Some(dir)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio relink <project.aliproject> <dir>");
                return 1;
            };
            let path = std::path::Path::new(&file);
            let r = ali_studio::project_file::AliProject::load(path).and_then(|mut ap| {
                let rep = ali_studio::media::relink_missing(
                    &mut ap.project, &mut ap.media, std::path::Path::new(&dir))?;
                ap.save(path)?;
                Ok(rep)
            });
            match r {
                Ok(rep) => print_json(&rep),
                Err(e) => { eprintln!("FAIL relink: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "lut-apply" => {
            let (Some(input), Some(cube), Some(output)) =
                (args.get(2).cloned(), args.get(3).cloned(), args.get(4).cloned())
            else {
                eprintln!("usage: ali-studio lut-apply <in.mp4> <look.cube> <out.mp4> [--intensity 0..1]");
                return 1;
            };
            let intensity: f64 = flag_value(&args, "--intensity")
                .and_then(|v| v.parse().ok()).unwrap_or(1.0);
            match ali_studio::color_audio::apply_lut(
                std::path::Path::new(&input), std::path::Path::new(&cube),
                std::path::Path::new(&output), intensity) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL lut-apply: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "scopes" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio scopes <file> [at-ms] [out-dir]");
                return 1;
            };
            let at_ms: u64 = args.get(3).and_then(|v| v.parse().ok()).unwrap_or(0);
            let dir = args.get(4).cloned().unwrap_or_else(|| "ali-studio-scopes".into());
            match ali_studio::color_audio::scopes(
                std::path::Path::new(&file), at_ms, std::path::Path::new(&dir)) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL scopes: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "duck" => {
            let (Some(voice), Some(music), Some(output)) =
                (args.get(2).cloned(), args.get(3).cloned(), args.get(4).cloned())
            else {
                eprintln!("usage: ali-studio duck <voice> <music> <out> [--loudness streaming|podcast|broadcast] [--music-gain-db N] [--ratio N] [--threshold N]");
                return 1;
            };
            let mut params = ali_studio::color_audio::DuckParams::default();
            if let Some(v) = flag_value(&args, "--loudness") {
                match ali_studio::color_audio::LoudnessPreset::parse(&v) {
                    Ok(p) => params.loudness = p,
                    Err(e) => { eprintln!("FAIL duck: [input] {e}"); return 2; }
                }
            }
            if let Some(v) = flag_value(&args, "--music-gain-db").and_then(|v| v.parse().ok()) {
                params.music_gain_db = v;
            }
            if let Some(v) = flag_value(&args, "--ratio").and_then(|v| v.parse().ok()) {
                params.ratio = v;
            }
            if let Some(v) = flag_value(&args, "--threshold").and_then(|v| v.parse().ok()) {
                params.threshold = v;
            }
            match ali_studio::color_audio::duck_music(
                std::path::Path::new(&voice), std::path::Path::new(&music),
                std::path::Path::new(&output), &params) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL duck: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "voice-clean" => {
            let (Some(input), Some(output)) = (args.get(2).cloned(), args.get(3).cloned())
            else {
                eprintln!("usage: ali-studio voice-clean <in> <out> [--loudness streaming|podcast|broadcast] [--gate-db N] [--deess 0..1]");
                return 1;
            };
            let mut params = ali_studio::color_audio::VoiceCleanParams::default();
            if let Some(v) = flag_value(&args, "--loudness") {
                match ali_studio::color_audio::LoudnessPreset::parse(&v) {
                    Ok(p) => params.loudness = p,
                    Err(e) => { eprintln!("FAIL voice-clean: [input] {e}"); return 2; }
                }
            }
            if let Some(v) = flag_value(&args, "--gate-db").and_then(|v| v.parse().ok()) {
                params.gate_threshold_db = v;
            }
            if let Some(v) = flag_value(&args, "--deess").and_then(|v| v.parse().ok()) {
                params.deess = v;
            }
            match ali_studio::color_audio::clean_voice(
                std::path::Path::new(&input), std::path::Path::new(&output), &params) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL voice-clean: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "multicam-sync" => {
            let (Some(reference), Some(other)) = (args.get(2).cloned(), args.get(3).cloned())
            else {
                eprintln!("usage: ali-studio multicam-sync <reference> <other>");
                return 1;
            };
            match ali_studio::color_audio::multicam_sync(
                std::path::Path::new(&reference), std::path::Path::new(&other)) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL multicam-sync: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "multicam-render" => {
            let (Some(reference), Some(other), Some(output)) =
                (args.get(2).cloned(), args.get(3).cloned(), args.get(4).cloned())
            else {
                eprintln!("usage: ali-studio multicam-render <reference> <other> <out.mp4> --switches 0:0,2000:1 [--end-ms N] [--loudness PRESET]");
                return 1;
            };
            let Some(sw) = flag_value(&args, "--switches") else {
                eprintln!("usage: ali-studio multicam-render <reference> <other> <out.mp4> --switches 0:0,2000:1");
                return 1;
            };
            let mut switches = Vec::new();
            for part in sw.split(',') {
                let mut it = part.split(':');
                let parsed = (|| {
                    let at_ms: u64 = it.next()?.trim().parse().ok()?;
                    let angle: u8 = it.next()?.trim().parse().ok()?;
                    Some(ali_studio::color_audio::AngleSwitch { at_ms, angle })
                })();
                match parsed {
                    Some(s) => switches.push(s),
                    None => {
                        eprintln!("FAIL multicam-render: [input] bad switch {part:?} (want at_ms:angle)");
                        return 2;
                    }
                }
            }
            let end_ms: Option<u64> = flag_value(&args, "--end-ms").and_then(|v| v.parse().ok());
            let loudness = match flag_value(&args, "--loudness") {
                Some(v) => match ali_studio::color_audio::LoudnessPreset::parse(&v) {
                    Ok(p) => p,
                    Err(e) => { eprintln!("FAIL multicam-render: [input] {e}"); return 2; }
                },
                None => ali_studio::color_audio::LoudnessPreset::Streaming,
            };
            match ali_studio::color_audio::multicam_render(
                std::path::Path::new(&reference), std::path::Path::new(&other),
                &switches, end_ms, loudness, std::path::Path::new(&output)) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL multicam-render: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "beats" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio beats <file> [--min-interval-ms N] [--sensitivity N] [--project in.aliproject]");
                return 1;
            };
            let min_interval: u64 = flag_value(&args, "--min-interval-ms")
                .and_then(|v| v.parse().ok()).unwrap_or(250);
            let sensitivity: f64 = flag_value(&args, "--sensitivity")
                .and_then(|v| v.parse().ok()).unwrap_or(6.0);
            let r = ali_studio::color_audio::detect_beats(
                std::path::Path::new(&file), min_interval, sensitivity);
            match r {
                Ok(beats) => {
                    if let Some(proj) = flag_value(&args, "--project") {
                        let path = std::path::Path::new(&proj);
                        let saved = ali_studio::project_file::AliProject::load(path)
                            .and_then(|mut ap| {
                                let added = ali_studio::color_audio::beats_to_markers(
                                    &mut ap.project, &beats.beats_ms);
                                ap.save(path)?;
                                Ok(added)
                            });
                        match saved {
                            Ok(added) => eprintln!(
                                "beats: {added} cut marker(s) added to {proj}"),
                            Err(e) => {
                                eprintln!("FAIL beats: [{}] {e}", ali_studio::mcp::error_kind(&e));
                                return 2;
                            }
                        }
                    }
                    print_json(&beats)
                }
                Err(e) => { eprintln!("FAIL beats: [{}] {e}", ali_studio::mcp::error_kind(&e)); 2 }
            }
        }
        "decorate" => {
            // Titles/subtitles/watermark/stabilize/speed-ramp stage
            // over caller media (titles-batch round). Spec JSON =
            // DecorateSpec; result JSON measured from the file.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio decorate <spec.json>");
                return 1;
            };
            let spec: ali_studio::decorate::DecorateSpec = match read_request(&file, "decorate spec") {
                Ok(r) => r,
                Err(e) => { eprintln!("FAIL decorate: {e}"); return 1; }
            };
            match ali_studio::decorate::run_decorate(&spec) {
                Ok(r) => print_json(&r),
                Err(e) => { eprintln!("FAIL decorate: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "batch-add" => {
            let (Some(queue_file), Some(id), Some(kind), Some(spec_file)) =
                (args.get(2).cloned(), args.get(3).cloned(), args.get(4).cloned(), args.get(5).cloned())
            else {
                eprintln!("usage: ali-studio batch-add <queue.json> <job-id> <pipeline|shape|decorate|project> <spec.json|project.aliproject>");
                return 1;
            };
            let job = if kind == "project" {
                ali_studio::batch::BatchJob::project(&id, &spec_file)
            } else {
                match read_json_value(&spec_file) {
                    Ok(v) => ali_studio::batch::BatchJob::new(&id, &kind, v),
                    Err(e) => { eprintln!("FAIL batch-add: {e}"); return 1; }
                }
            };
            let path = std::path::Path::new(&queue_file);
            let mut queue = match ali_studio::batch::BatchQueue::load_or_new(path) {
                Ok(q) => q,
                Err(e) => { eprintln!("FAIL batch-add: [{}] {e}", e.mcp_kind()); return 2; }
            };
            match queue.add(job).and_then(|()| queue.save(path)) {
                Ok(()) => {
                    println!("queued {id} ({kind}) in {queue_file}: {} job(s)", queue.jobs.len());
                    0
                }
                Err(e) => { eprintln!("FAIL batch-add: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "batch-run" => {
            // Sequential queue run with resume: done jobs skipped,
            // status persisted after every job. Exit 0 only when
            // every job is done; 2 when any failed/cancelled remain
            // (partial failure is never reported as success).
            let Some(queue_file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio batch-run <queue.json> [--retry-failed] [--workers N]");
                return 1;
            };
            let path = std::path::Path::new(&queue_file);
            let retry = has_flag(&args, "--retry-failed");
            let workers: usize = flag_value(&args, "--workers")
                .and_then(|v| v.parse().ok()).unwrap_or(1);
            match ali_studio::batch::run_batch_parallel(
                path, retry, workers, None, Some(&|line: String| println!("{line}"))) {
                Ok(s) => {
                    println!("{}", serde_json::to_string_pretty(&s).unwrap_or_default());
                    if s.failed == 0 && s.cancelled == 0 && s.queued == 0 { 0 } else { 2 }
                }
                Err(e) => { eprintln!("FAIL batch-run: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "batch-status" => {
            let Some(queue_file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio batch-status <queue.json>");
                return 1;
            };
            let path = std::path::Path::new(&queue_file);
            match ali_studio::batch::BatchQueue::load(path) {
                Ok(q) => {
                    for j in &q.jobs {
                        println!("{} {} {} attempts={}{}", j.id, j.kind, j.status, j.attempts,
                            j.error.as_deref().map(|e| format!(" error={e}")).unwrap_or_default());
                    }
                    print_json(&q.summary(path, 0))
                }
                Err(e) => { eprintln!("FAIL batch-status: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "templates" => {
            let dir = flag_value(&args, "--dir");
            let infos = ali_studio::templates::list_templates(
                dir.as_deref().map(std::path::Path::new));
            print_json(&infos)
        }
        "template-new" => {
            let (Some(id), Some(out)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio template-new <id|file.alitemplate.json> <out.aliproject> [--name NAME] [--source FILE]");
                return 1;
            };
            match ali_studio::templates::instantiate(
                &id, flag_value(&args, "--name").as_deref(),
                flag_value(&args, "--source").as_deref())
                .and_then(|ap| ap.save(std::path::Path::new(&out))
                    .map_err(|e| ali_studio::driver_common::DriverError::Input(e.to_string()))
                    .map(|()| ap))
            {
                Ok(ap) => { println!("template {id} -> {out}: {}", ap.summary()); 0 }
                Err(e) => { eprintln!("FAIL template-new: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "template-save" => {
            let (Some(project_file), Some(dir)) =
                (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio template-save <project.aliproject> <dir> [--name NAME] [--description TEXT]");
                return 1;
            };
            let ap = match ali_studio::project_file::AliProject::load(
                std::path::Path::new(&project_file)) {
                Ok(ap) => ap,
                Err(e) => { eprintln!("FAIL template-save: {e}"); return 2; }
            };
            let name = flag_value(&args, "--name").unwrap_or_else(|| ap.name.clone());
            match ali_studio::templates::save_user_template(
                &ap, std::path::Path::new(&dir), &name,
                &flag_value(&args, "--description").unwrap_or_default())
            {
                Ok(path) => { println!("template saved: {}", path.display()); 0 }
                Err(e) => { eprintln!("FAIL template-save: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "encoders" => {
            for line in ali_studio::hwaccel::doctor_lines() {
                println!("{line}");
            }
            print_json(&ali_studio::hwaccel::detect_encoders())
        }
        "preset-save" => {
            let (Some(file), Some(name)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio preset-save <presets.json> <name> [--export PRESET] [--loudness PRESET] [--effects effects.json] [--decorate decorate.json]");
                return 1;
            };
            let effects = match flag_value(&args, "--effects") {
                Some(f) => match read_json_value(&f) {
                    Ok(serde_json::Value::Array(a)) => a,
                    Ok(_) => { eprintln!("FAIL preset-save: --effects file must be a JSON array"); return 1; }
                    Err(e) => { eprintln!("FAIL preset-save: {e}"); return 1; }
                },
                None => Vec::new(),
            };
            let decorate = match flag_value(&args, "--decorate") {
                Some(f) => match read_json_value(&f) {
                    Ok(v) => Some(v),
                    Err(e) => { eprintln!("FAIL preset-save: {e}"); return 1; }
                },
                None => None,
            };
            let preset = ali_studio::presets::UserPreset {
                name: name.clone(),
                export_preset: flag_value(&args, "--export"),
                loudness_preset: flag_value(&args, "--loudness"),
                effects, decorate,
                note: flag_value(&args, "--note").unwrap_or_default(),
            };
            let path = std::path::Path::new(&file);
            let result = ali_studio::presets::PresetStore::load_or_new(path)
                .and_then(|mut store| {
                    let replaced = store.upsert(preset)?;
                    store.save(path)?;
                    Ok(replaced)
                });
            match result {
                Ok(replaced) => {
                    println!("preset {name:?} {} in {file}",
                        if replaced { "replaced" } else { "saved" });
                    0
                }
                Err(e) => { eprintln!("FAIL preset-save: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "preset-list" => {
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio preset-list <presets.json>");
                return 1;
            };
            match ali_studio::presets::PresetStore::load(std::path::Path::new(&file)) {
                Ok(store) => print_json(&store.presets),
                Err(e) => { eprintln!("FAIL preset-list: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "preset-show" => {
            let (Some(file), Some(name)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio preset-show <presets.json> <name>");
                return 1;
            };
            match ali_studio::presets::PresetStore::load(std::path::Path::new(&file))
                .and_then(|s| s.get(&name).cloned())
            {
                Ok(p) => print_json(&p),
                Err(e) => { eprintln!("FAIL preset-show: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "preset-delete" => {
            let (Some(file), Some(name)) = (args.get(2).cloned(), args.get(3).cloned()) else {
                eprintln!("usage: ali-studio preset-delete <presets.json> <name>");
                return 1;
            };
            let path = std::path::Path::new(&file);
            let result = ali_studio::presets::PresetStore::load(path)
                .and_then(|mut store| { store.delete(&name)?; store.save(path) });
            match result {
                Ok(()) => { println!("preset {name:?} deleted from {file}"); 0 }
                Err(e) => { eprintln!("FAIL preset-delete: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "preset-apply" => {
            let (Some(file), Some(name), Some(spec_file), Some(out)) = (
                args.get(2).cloned(), args.get(3).cloned(),
                args.get(4).cloned(), args.get(5).cloned()) else {
                eprintln!("usage: ali-studio preset-apply <presets.json> <name> <spec.json> <out.json>");
                return 1;
            };
            let result = ali_studio::presets::PresetStore::load(std::path::Path::new(&file))
                .and_then(|s| s.get(&name).cloned())
                .and_then(|preset| {
                    let mut spec = read_json_value(&spec_file)
                        .map_err(ali_studio::driver_common::DriverError::Input)?;
                    preset.apply_to_spec(&mut spec)?;
                    std::fs::write(&out, serde_json::to_string_pretty(&spec)
                        .unwrap_or_default())
                        .map_err(|e| ali_studio::driver_common::DriverError::Input(
                            format!("write {out}: {e}")))?;
                    Ok(spec)
                });
            match result {
                Ok(spec) => print_json(&spec),
                Err(e) => { eprintln!("FAIL preset-apply: [{}] {e}", e.mcp_kind()); 2 }
            }
        }
        "pipeline" => {
            // Rust-form workflow shape only (round 13) — NOT a port.
            let Some(file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio pipeline <spec.json>");
                return 1;
            };
            let req: PipelineRequest = match read_request(&file, "pipeline spec") {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("FAIL pipeline: {e}");
                    return 1;
                }
            };
            match engine.pipeline(req).await {
                Ok(r) => print_json(&r),
                Err(e) => {
                    eprintln!("FAIL pipeline: {e}");
                    2
                }
            }
        }
        "render" => {
            let Some(project_file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio render <project.json> --out <file>");
                return 1;
            };
            let Some(output) = flag_value(&args, "--out") else {
                eprintln!("render needs --out <file>");
                return 1;
            };
            let project = match Project::load_json(&PathBuf::from(&project_file)) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("FAIL render: {e}");
                    return 2;
                }
            };
            println!(
                "render: project {:?} ({} clip(s), {:.3}s) -> {output}",
                project.name,
                project.timeline.clip_count(),
                project.timeline.duration_seconds()
            );
            match engine
                .render(RenderRequest {
                    project,
                    output: PathBuf::from(&output),
                    progress: None,
                    cancel: None,
                })
                .await
            {
                Ok(r) => {
                    println!(
                        "render: {} duration={:.3}s",
                        r.output.display(),
                        r.duration_s
                    );
                    0
                }
                Err(e) => {
                    eprintln!("FAIL render: {e}");
                    2
                }
            }
        }
        "mcp-http" => {
            // MCP over HTTP, 127.0.0.1 only, Bearer token auth.
            // Token generated per run unless --token supplied;
            // printed once for the owner to paste into the client.
            let port: u16 = match flag_value(&args, "--port") {
                Some(v) => match v.parse() {
                    Ok(p) => p,
                    Err(_) => {
                        eprintln!("usage: ali-studio mcp-http [--port 8765] [--token TOKEN]");
                        return 1;
                    }
                },
                None => 8765,
            };
            let token = flag_value(&args, "--token")
                .unwrap_or_else(ali_studio::mcp_http::generate_token);
            match ali_studio::mcp_http::start_http_server(engine, port, token.clone()) {
                Ok((addr, handle)) => {
                    println!("{PRODUCT_NAME} MCP over HTTP listening on http://{addr}/mcp");
                    println!("Authorization: Bearer {token}");
                    println!("127.0.0.1 only, plain HTTP (loopback). Ctrl-C to stop. Treat the token like a password.");
                    let _ = handle.join();
                    0
                }
                Err(e) => {
                    eprintln!("FAIL mcp-http: cannot bind 127.0.0.1:{port}: {e}");
                    2
                }
            }
        }
        "plugins" | "plugin-example" | "plugin-run" => {
            let dir = flag_value(&args, "--dir").map(PathBuf::from)
                .unwrap_or_else(ali_studio::plugins::plugins_dir);
            if cmd == "plugin-example" {
                return match ali_studio::plugins::write_example(&dir) {
                    Ok(path) => {
                        println!("example plugin written: {}", path.display());
                        println!("run it: ali-studio plugin-run probe-json --arg input=<media-file> --consent");
                        0
                    }
                    Err(e) => {
                        eprintln!("FAIL plugin-example: {e}");
                        2
                    }
                };
            }
            let found = ali_studio::plugins::discover_plugins(&dir);
            if cmd == "plugins" {
                println!("plugins dir: {}{}", found.dir,
                    if found.dir_exists { "" } else { " (does not exist yet; create it or run plugin-example)" });
                for p in &found.plugins {
                    println!("  {} {} — {} [argv: {}] timeout={}s",
                        p.name, p.plugin_version, p.description,
                        p.command.join(" "), p.timeout_s);
                    for a in &p.args {
                        println!("      --arg {}=<{}>{}", a.name, a.kind,
                            if a.required { " (required)" } else { "" });
                    }
                }
                for (path, err) in &found.errors {
                    println!("  INVALID {path}: {err}");
                }
                if found.plugins.is_empty() && found.errors.is_empty() {
                    println!("  (none; ali-studio plugin-example writes one)");
                }
                return 0;
            }
            // plugin-run
            let Some(name) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio plugin-run <name> [--dir DIR] [--arg k=v ...] --consent");
                return 1;
            };
            let Some(manifest) = found.plugins.iter().find(|p| p.name == name) else {
                eprintln!("FAIL plugin-run: no plugin {name:?} in {} ({} discovered)",
                    found.dir, found.plugins.len());
                return 2;
            };
            let mut values = std::collections::BTreeMap::new();
            let mut i = 0;
            while i < args.len() {
                if args[i] == "--arg" {
                    match args.get(i + 1).and_then(|kv| kv.split_once('=')) {
                        Some((k, v)) => {
                            values.insert(k.to_string(), v.to_string());
                        }
                        None => {
                            eprintln!("usage: --arg name=value");
                            return 1;
                        }
                    }
                    i += 1;
                }
                i += 1;
            }
            if !has_flag(&args, "--consent") {
                match manifest.consent_prompt(&values) {
                    Ok(prompt) => {
                        println!("{}", serde_json::to_string_pretty(&prompt).unwrap());
                        eprintln!("Nothing ran. Re-run with --consent if you trust this plugin.");
                    }
                    Err(e) => eprintln!("FAIL plugin-run: {e}"),
                }
                return 2;
            }
            match ali_studio::plugins::run_plugin(manifest, &values, true) {
                Ok(r) => {
                    print!("{}", r.stdout);
                    if !r.stderr.is_empty() {
                        eprint!("{}", r.stderr);
                    }
                    println!("plugin {} exit={:?} duration={}ms{}",
                        r.plugin, r.exit_code, r.duration_ms,
                        if r.timed_out { " TIMED OUT (killed)" } else { "" });
                    if r.timed_out || r.exit_code != Some(0) { 2 } else { 0 }
                }
                Err(e) => {
                    eprintln!("FAIL plugin-run: {e}");
                    2
                }
            }
        }
        "review-list" | "review-add" | "review-resolve" | "review-reopen"
        | "review-delete" | "review-reply" | "review-export" => {
            let Some(project_file) = args.get(2).cloned() else {
                eprintln!("usage: ali-studio {cmd} <project.aliproject> ...");
                return 1;
            };
            let path = PathBuf::from(&project_file);
            let mut project = match ali_studio::project_file::AliProject::load(&path) {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("FAIL {cmd}: {e}");
                    return 2;
                }
            };
            let fps = project.project.timeline.fps;
            let fail = |e: ali_studio::VideoError| -> i32 {
                eprintln!("FAIL {cmd}: {e}");
                2
            };
            match cmd {
                "review-list" => {
                    println!("{}: {} comment(s), {} open, fps {fps}",
                        project.name, project.comments.len(),
                        ali_studio::review::open_count(&project));
                    for c in &project.comments {
                        let tc = match c.end_frame {
                            Some(end) => format!("{}-{}",
                                ali_studio::review::timecode(c.frame, fps),
                                ali_studio::review::timecode(end, fps)),
                            None => ali_studio::review::timecode(c.frame, fps),
                        };
                        println!("  [{}] {} {} {}: {}", c.id, tc, c.status, c.author, c.text);
                        for r in &c.replies {
                            println!("      reply {}: {}", r.author, r.text);
                        }
                    }
                    0
                }
                "review-add" => {
                    let frame: i64 = match flag_value(&args, "--frame").and_then(|v| v.parse().ok()) {
                        Some(f) => f,
                        None => {
                            eprintln!("usage: ali-studio review-add <project> --frame N --author NAME --text TEXT");
                            return 1;
                        }
                    };
                    match ali_studio::review::add_comment(&mut project, frame,
                        flag_value(&args, "--end-frame").and_then(|v| v.parse().ok()),
                        &flag_value(&args, "--author").unwrap_or_default(),
                        &flag_value(&args, "--text").unwrap_or_default(),
                        &flag_value(&args, "--at").unwrap_or_default())
                    {
                        Ok(id) => match project.save(&path) {
                            Ok(()) => {
                                println!("comment {id} at {} added to {project_file}",
                                    ali_studio::review::timecode(frame, fps));
                                0
                            }
                            Err(e) => fail(e),
                        },
                        Err(e) => fail(e),
                    }
                }
                "review-export" => {
                    let Some(out) = args.get(3).cloned() else {
                        eprintln!("usage: ali-studio review-export <project.aliproject> <out.html>");
                        return 1;
                    };
                    match std::fs::write(&out, ali_studio::review::review_sheet_html(&project)) {
                        Ok(()) => {
                            println!("review sheet: {out} ({} comment(s), {} open)",
                                project.comments.len(),
                                ali_studio::review::open_count(&project));
                            0
                        }
                        Err(e) => {
                            eprintln!("FAIL review-export: {e}");
                            2
                        }
                    }
                }
                _ => {
                    let Some(id) = args.get(3).cloned() else {
                        eprintln!("usage: ali-studio {cmd} <project.aliproject> <id>");
                        return 1;
                    };
                    let result = match cmd {
                        "review-resolve" => ali_studio::review::set_status(&mut project, &id, "resolved"),
                        "review-reopen" => ali_studio::review::set_status(&mut project, &id, "open"),
                        "review-delete" => ali_studio::review::delete_comment(&mut project, &id),
                        _ => ali_studio::review::add_reply(&mut project, &id,
                            &flag_value(&args, "--author").unwrap_or_default(),
                            &flag_value(&args, "--text").unwrap_or_default(),
                            &flag_value(&args, "--at").unwrap_or_default()),
                    };
                    match result.and_then(|()| project.save(&path)) {
                        Ok(()) => {
                            println!("{cmd} {id} done ({project_file})");
                            0
                        }
                        Err(e) => fail(e),
                    }
                }
            }
        }
        other => {
            eprintln!("unknown command: {other}\n{}", usage());
            1
        }
    }
}

#[tokio::main]
async fn main() {
    ali_studio::crash::install_panic_hook("ali-studio");
    std::process::exit(run().await);
}
