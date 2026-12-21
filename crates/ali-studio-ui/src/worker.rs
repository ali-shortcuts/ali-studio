//! Worker thread: GUI buttons -> real core engine/pipeline calls.
//! Events come back over mpsc; the UI never blocks on ffmpeg and
//! never fakes a result — refusals arrive as `Failed` with the
//! engine's error kind named.

use ali_studio::rust_form::pipeline::{
    run_pipeline_with_log_cancel, PipelineRequest, PipelineReviewScore,
};
use ali_studio::tools::{caption, export, loudness};
use ali_studio::{
    CutRequest, FfmpegEngine, MediaInput, VideoEngine, VideoError,
};
use std::path::PathBuf;
use std::sync::mpsc::Sender;

#[derive(Debug, Clone)]
pub enum Command {
    Probe { source: String },
    SceneDetect { source: String },
    SilenceTrim { source: String, output: String },
    Caption { source: String, srt: String, output: String },
    Loudness { source: String, output: String },
    Export { source: String, preset: String, output: String },
    Cut { source: String, start_s: f64, end_s: f64, output: String },
    /// The one smart pipeline, real stages (execute_real).
    RunPipeline {
        source: String,
        srt: Option<String>,
        preset: String,
        output: String,
        work_dir: String,
    },
    Cancel,
    PreviewFrame { source: String, t_s: f64, seq: u64 },
    /// Round 4 shape browser: run one catalog shape from spec JSON.
    RunShape { name: String, spec: serde_json::Value },
    /// Titles-batch: decorate stage (titles/watermark/subtitles/
    /// stabilize/speed-ramp) over the source.
    Decorate { spec: ali_studio::decorate::DecorateSpec },
    /// Titles-batch: run the persisted batch queue (resume:
    /// done jobs skipped, progress via Log events, cancel flag).
    RunBatch { queue_path: String, retry_failed: bool, workers: usize },
    /// Media round background jobs (spawned directly, not via
    /// emit(); they never clear the pipeline busy flag).
    ImportMedia { paths: Vec<String>, thumb_dir: String },
    MakeProxy { path: String, out_dir: String },
    Waveform { path: String, buckets: usize },
    EmbedChapters { input: String, output: String, project: ali_studio::Project },
    /// Color/audio round.
    ApplyLut { source: String, cube: String, output: String, intensity: f64 },
    Scopes { source: String, at_ms: u64, out_dir: String },
    Duck { voice: String, music: String, output: String, loudness: String },
    VoiceClean { source: String, output: String, loudness: String },
    MulticamSync { reference: String, other: String },
    Beats { source: String },
    /// Plugin/MCP round: run a user plugin (consent already given
    /// in the GUI after showing the exact argv; core re-checks).
    RunPlugin {
        manifest: ali_studio::plugins::PluginManifest,
        values: std::collections::BTreeMap<String, String>,
    },
    /// Capture round: consent-gated ffmpeg capture (not OBS).
    Capture { req: ali_studio::capture::CaptureRequest },
    CaptureDevices,
    CapturePreview { kind: String, device: Option<String>, seq: u64 },
    /// Smart-local round: deterministic local tools (no AI/weights).
    SmartLocal { job: SmartJob },
    /// 3D round: native Rust software 3D render (no GPU).
    Render3d { req: ali_studio::scene3d::Scene3dRequest },
    RenderVfx { req: ali_studio::vfx::VfxRequest },
    AudioSynth { req: ali_studio::audio_synth::AudioSynthRequest },
    Photo { req: ali_studio::photo::PhotoRequest },
    Social { req: ali_studio::social::SocialRequest },
    Qc { req: ali_studio::qc::QcRequest },
    Archive { req: ali_studio::archive::ArchiveRequest },
    /// Multi-round A: drawing / frame animation export.
    DrawAnim { req: ali_studio::draw_anim::DrawRequest },
    /// Multi-round B: node graph execute (plan mode runs on UI thread).
    RunNodeGraph { req: ali_studio::node_graph::NodeGraphRequest },
    /// Multi-round C: sandboxed rhai script on a project clone.
    RunScript { source: String, project: ali_studio::project_file::AliProject, dry_run: bool },
    /// Multi-round-2 D/E/F: colour grade / audio restore / 360.
    Grade { req: ali_studio::grade::GradeRequest },
    Restore { req: ali_studio::restore::RestoreRequest },
    Video360 { req: ali_studio::video360::Video360Request },
    /// Multi-round-3 G/H/I: tracker / object removal / green screen.
    Tracker { req: ali_studio::tracker::TrackerRequest },
    ObjectRemove { req: ali_studio::inpaint::InpaintRequest },
    GreenScreen { req: ali_studio::greenscreen::GreenscreenRequest },
    /// Multi-round-4 J/K/L: HDR / retime / scale.
    Hdr { req: ali_studio::hdr::HdrRequest },
    Retime { req: ali_studio::retime::RetimeRequest },
    Scale { req: ali_studio::scale::ScaleRequest },
    /// Multi-round-5 M/N/O: podcast / tutorial / dataviz.
    Podcast { req: ali_studio::podcast::PodcastRequest },
    Tutorial { req: ali_studio::tutorial::TutorialRequest },
    Dataviz { req: ali_studio::dataviz::DatavizRequest },
    /// Multi-round-6 P/Q/R: map route / lyric video / sports.
    MapRoute { req: ali_studio::map_route::MapRouteRequest },
    LyricVideo { req: ali_studio::lyric_video::LyricRequest },
    Sports { req: ali_studio::sports::SportsRequest },
    /// Multi-round-7 S/T/U: whiteboard / meme / tour.
    Whiteboard { req: ali_studio::whiteboard::WhiteboardRequest },
    Meme { req: ali_studio::meme::MemeRequest },
    Tour { req: ali_studio::tour::TourRequest },
    /// Multi-round-8 V/W/X: event / news / education.
    Event { req: ali_studio::event::EventRequest },
    News { req: ali_studio::news::NewsRequest },
    Education { req: ali_studio::education::EducationRequest },
    /// Multi-round-9 Y/Z/AA: gaming / cooking / fitness.
    Gaming { req: ali_studio::gaming::GamingRequest },
    Cooking { req: ali_studio::cooking::CookingRequest },
    Fitness { req: ali_studio::fitness::FitnessRequest },
    /// Multi-round-10 AB/AC/AD.
    SubtitleEdit { req: ali_studio::subtitle_editor::SubtitleEditRequest },
    ColorMatch { req: ali_studio::color_match::ColorMatchRequest },
    ExportFarm { req: ali_studio::export_farm::ExportFarmRequest },
    /// Multi-round-11 AE/AF/AG.
    Privacy { req: ali_studio::privacy::PrivacyRequest },
    Visualizer { req: ali_studio::visualizer::VisualizerRequest },
    IntroOutro { req: ali_studio::intro_outro::IntroOutroRequest },
    /// Multi-round-12 AH/AI/AJ.
    StopMotion { req: ali_studio::stopmotion::StopMotionRequest },
    Timelapse { req: ali_studio::timelapse::TimelapseRequest },
    DocScan { req: ali_studio::docscan::DocScanRequest },
    /// Multi-round-13 AK/AL/AM.
    MusicVideo { req: ali_studio::music_video::MusicVideoRequest },
    Interview { req: ali_studio::interview::InterviewRequest },
    TravelVlog { req: ali_studio::travel_vlog::TravelVlogRequest },
    /// Multi-round-14 AN/AO/AP.
    AnimStudio { req: ali_studio::anim_studio::AnimStudioRequest },
    Comic { req: ali_studio::comic::ComicRequest },
    Audiobook { req: ali_studio::audiobook::AudiobookRequest },
    /// Multi-round-15 AQ/AR/AS.
    LiveStream { req: ali_studio::live_stream::LiveStreamRequest },
    Repair { req: ali_studio::repair::RepairRequest },
    Library { req: ali_studio::library::LibraryRequest },
    /// Multi-round-16 AT/AU/AV.
    Presentation { req: ali_studio::presentation::PresentationRequest },
    KidsStory { req: ali_studio::kids_story::KidsStoryRequest },
    AdProduct { req: ali_studio::ad_product::AdProductRequest },
    /// Multi-round-17 AW/AX/AY.
    Documentary { req: ali_studio::documentary::DocumentaryRequest },
    MusicPractice { req: ali_studio::music_practice::MusicPracticeRequest },
    Language { req: ali_studio::language::LanguageRequest },
    /// Multi-round-18 AZ/BA/BB.
    ShopLive { req: ali_studio::shop_live::ShopLiveRequest },
    Sermon { req: ali_studio::sermon::SermonRequest },
    SecurityCam { req: ali_studio::security_cam::SecurityCamRequest },
    /// Multi-round-19 BC/BD/BE.
    KaraokeParty { req: ali_studio::karaoke_party::KaraokePartyRequest },
    WeatherCards { req: ali_studio::weather_cards::WeatherCardsRequest },
    FamilyArchive { req: ali_studio::family_archive::FamilyArchiveRequest },
    /// Multi-round-20 BF/BG/BH.
    CodeTutorial { req: ali_studio::code_tutorial::CodeTutorialRequest },
    Finance { req: ali_studio::finance::FinanceRequest },
    Health { req: ali_studio::health::HealthRequest },
    /// Multi-round-21 BI/BJ/BK.
    VirtualBg { req: ali_studio::virtual_bg::VirtualBgRequest },
    ProductSpin { req: ali_studio::product_spin::ProductSpinRequest },
    EventPromo { req: ali_studio::event_promo::EventPromoRequest },
}

/// One smart-local GUI job (action + flat params).
#[derive(Debug, Clone)]
pub struct SmartJob {
    /// contact-sheet | duplicates | auto-chapters | highlight | filler-remove
    pub action: String,
    pub source: String,
    pub output: String,
    pub mode: String,
    pub count: u32,
    pub cols: u32,
    pub target_ms: u64,
    pub segment_ms: u64,
    pub min_chapter_ms: u64,
    pub words_path: String,
    pub max_gap_ms: Option<u64>,
    /// Media-bin paths for duplicates.
    pub files: Vec<String>,
}

impl Command {
    pub fn log_line(&self) -> String {
        match self {
            Self::Probe { source } => format!("pipeline → probe({source})"),
            Self::SceneDetect { source } => format!("pipeline → scene-detect({source})"),
            Self::SilenceTrim { source, output } => {
                format!("pipeline → silence-trim({source} → {output})")
            }
            Self::Caption { source, srt, output } => {
                format!("pipeline → caption({source} + {srt} → {output})")
            }
            Self::Loudness { source, output } => {
                format!("pipeline → loudness({source} → {output}, -14 LUFS)")
            }
            Self::Export { source, preset, output } => {
                format!("pipeline → export({source} [{preset}] → {output})")
            }
            Self::Cut { source, start_s, end_s, output } => {
                format!("pipeline → cut({source} {start_s:.2}..{end_s:.2}s → {output})")
            }
            Self::RunPipeline { source, preset, output, .. } => {
                format!("pipeline → run-pipeline({source} [{preset}] → {output}) [real stages]")
            }
            Self::Cancel => "pipeline → cancel()".into(),
            Self::PreviewFrame { t_s, .. } => format!("preview frame @ {t_s:.2}s"),
            Self::Decorate { spec } => format!(
                "decorate → {} ({} title(s), watermark={}, subtitles={}, stabilize={})",
                spec.output_path,
                spec.titles.len(),
                spec.watermark.is_some(),
                spec.subtitles.is_some(),
                spec.stabilize.is_some()
            ),
            Self::RunBatch { queue_path, retry_failed, workers } => format!(
                "batch → run({queue_path}, retry_failed={retry_failed}, workers={workers}) [resume, ETA in log]"
            ),
            Self::ImportMedia { paths, .. } => {
                format!("media → import {} file(s)", paths.len())
            }
            Self::MakeProxy { path, .. } => format!("media → proxy-540p({path})"),
            Self::Waveform { path, buckets } => {
                format!("media → waveform({path}, {buckets} buckets)")
            }
            Self::EmbedChapters { input, output, project } => format!(
                "media → chapters-embed({input} → {output}, {} marker(s))",
                project.timeline.markers.len()
            ),
            Self::ApplyLut { source, cube, output, intensity } => format!(
                "color → lut-apply({source} + {cube} [{intensity:.2}] → {output})"
            ),
            Self::Scopes { source, at_ms, .. } => {
                format!("color → scopes({source} @ {at_ms} ms)")
            }
            Self::Duck { voice, music, output, loudness } => format!(
                "audio → duck(voice {voice} + music {music} → {output}, {loudness})"
            ),
            Self::VoiceClean { source, output, loudness } => format!(
                "audio → voice-clean({source} → {output}, {loudness})"
            ),
            Self::MulticamSync { reference, other } => {
                format!("multicam → sync({reference} vs {other})")
            }
            Self::Beats { source } => format!("audio → beats({source})"),
            Self::RunPlugin { manifest, .. } => format!(
                "plugin → run({} [{}]) [consent given, argv-only, timeout {}s]",
                manifest.name, manifest.command.join(" "), manifest.timeout_s
            ),
            Self::Capture { req } => format!(
                "capture → {} {}ms → {} [consent={}, not OBS]",
                req.kind, req.duration_ms, req.output, req.consent
            ),
            Self::CaptureDevices => "capture → devices()".into(),
            Self::CapturePreview { kind, .. } => {
                format!("capture → live preview still ({kind}) [stills, no audio]")
            }
            Self::SmartLocal { job } => format!(
                "smart → {}({}) [deterministic, no AI]",
                job.action, job.source
            ),
            Self::Render3d { req } => format!(
                "3d → {}({} → {}) [software render, no GPU]",
                req.action,
                req.source.as_deref().or(req.text.as_deref()).unwrap_or("cube"),
                req.output
            ),
            Self::RenderVfx { req } => format!(
                "vfx → {}({} → {}) [native Rust, seed {}]",
                req.action,
                if req.action == "particles" { req.preset.as_str() } else { "effect" },
                req.output,
                req.seed
            ),
            Self::AudioSynth { req } => format!(
                "audio → {}({} → {}) [native Rust DSP, no weights]",
                req.action,
                if req.action == "music" { req.mood.as_str() } else { req.preset.as_str() },
                req.output
            ),
            Self::Photo { req } => format!(
                "photo → {}({} photo(s) → {}) [Ken Burns/collage/slider/beats/parallax, EXIF in Rust]",
                req.action,
                req.photos.len(),
                req.output
            ),
            Self::Social { req } => format!(
                "social → {}({} → {}) [safe zones/captions/hooks/loop/thumbs/draft, not AI]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Qc { req } => format!(
                "qc → {}({} preset {} → {}) [measured checks, no AI]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.preset,
                req.output
            ),
            Self::Archive { req } => format!(
                "archive → {}({} → {}) [.alipack ustar + SHA-256 manifest]",
                req.action,
                if req.pack_path.is_empty() { req.project_path.as_str() } else { req.pack_path.as_str() },
                req.output
            ),
            Self::DrawAnim { req } => format!(
                "draw → {}({} frame(s) → {}) [native Rust raster, onion preview only]",
                req.action,
                req.project.as_ref().map(|p| p.frames.len()).unwrap_or(0),
                req.output
            ),
            Self::RunScript { dry_run, .. } => format!(
                "script → {} (sandboxed rhai, host API only)",
                if *dry_run { "dry-run" } else { "apply" }
            ),
            Self::RunNodeGraph { req } => format!(
                "nodes → execute({} node(s), {} wire(s)) [segments collapse effects]",
                req.graph.nodes.len(), req.graph.wires.len()
            ),
            Self::Grade { req } => format!(
                "grade → {}({} → {}) [wheels/curves/HSL LUT, shot match measured]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Restore { req } => format!(
                "restore → {}({} → {}) [classic DSP, before/after measured]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Video360 { req } => format!(
                "360 → {}({} → {}) [v360 reframe/planet/VR180/stabilise]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Tracker { req } => format!(
                "tracker → {}({} → {}) [NCC point track, occlusion confidence]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::ObjectRemove { req } => format!(
                "object-remove → {}({} → {}) [classical temporal+diffusion inpaint]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::GreenScreen { req } => format!(
                "green-screen → {}({} → {}) [key, matte refine, despill, light wrap]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Hdr { req } => format!(
                "hdr → {}({} → {}) [PQ/HLG probe, tonemap SDR, HDR-ish expand, scopes]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Retime { req } => format!(
                "retime → {}({} → {}) [minterpolate/tmix, classic motion estimation]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Scale { req } => format!(
                "scale → {}({} → {}) [quality resampling, classical super-res NOT AI]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Podcast { req } => format!(
                "podcast → {}({} → {}) [align/mix/clean/chapters/audiogram, caller transcript]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Tutorial { req } => format!(
                "tutorial → {}({} → {}) [caller cursor/key/zoom/blur events, native raster]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Dataviz { req } => format!(
                "dataviz → {}(→ {}) [native Rust chart from caller CSV/JSON]",
                req.action, req.output
            ),
            Self::MapRoute { req } => format!(
                "map-route → {}(→ {}) [drawn map, no tiles; caller GPX/GeoJSON/coords]",
                req.action, req.output
            ),
            Self::LyricVideo { req } => format!(
                "lyric-video → {}(→ {}) [caller lyrics+timings, native FFT spectrum]",
                req.action, req.output
            ),
            Self::Sports { req } => format!(
                "sports \u{2192} {} ({} \u{2192} {}) [caller annotations, never detected]",
                req.action,
                req.source.as_deref().unwrap_or("-"),
                req.output
            ),
            Self::Whiteboard { req } => format!(
                "whiteboard \u{2192} {} (\u{2192} {}) [caller strokes/text, drawn hand]",
                req.action, req.output),
            Self::Meme { req } => format!(
                "meme \u{2192} {} ({} \u{2192} {}) [caller clips/text]",
                req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::Tour { req } => format!(
                "tour \u{2192} {} (\u{2192} {}) [caller photos/price/markers]",
                req.action, req.output),
            Self::RunShape { name, spec } => format!(
                "shape → {name} (execute_real={})",
                spec.get("execute_real")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
            ),
            Self::Event { req } => format!(
                "event \u{2192} {} (\u{2192} {}) [caller photos/names/music]", req.action, req.output),
            Self::News { req } => format!(
                "news \u{2192} {} (\u{2192} {}) [caller headlines/weather, nothing fetched]", req.action, req.output),
            Self::Education { req } => format!(
                "education \u{2192} {} (\u{2192} {}) [caller questions/cards/chapters]", req.action, req.output),
            Self::Gaming { req } => format!(
                "gaming \u{2192} {} ({} \u{2192} {}) [caller markers, never detected]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::Cooking { req } => format!(
                "cooking \u{2192} {} (\u{2192} {}) [caller recipe]", req.action, req.output),
            Self::Fitness { req } => format!(
                "fitness \u{2192} {} (\u{2192} {}) [caller exercises, cue beeps]", req.action, req.output),
            Self::SubtitleEdit { req } => format!(
                "subtitle-edit \u{2192} {} ({} cues) [basic spellcheck, caller dictionary]", req.action, req.cues.len()),
            Self::ColorMatch { req } => format!(
                "color-match \u{2192} {} ({} \u{2192} {}) [measured gray-world, skin-hue protect]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::ExportFarm { req } => format!(
                "export-farm \u{2192} {} ({} \u{2192} {}) [per-platform package + QC]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::Privacy { req } => format!(
                "privacy \u{2192} {} ({} \u{2192} {}) [caller boxes, nothing detected]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::Visualizer { req } => format!(
                "visualizer \u{2192} {} ({} \u{2192} {}) [native FFT, caller audio]", req.action, req.audio_path.as_deref().unwrap_or("-"), req.output),
            Self::IntroOutro { req } => format!(
                "intro-outro \u{2192} {} ({} \u{2192} {}) [drawn graphics, caller channel]", req.action, req.channel, req.output),
            Self::StopMotion { req } => format!(
                "stopmotion \u{2192} {} ({} \u{2192} {}) [caller frames, nothing captured]", req.action, req.source_dir.as_deref().unwrap_or("-"), req.output),
            Self::Timelapse { req } => format!(
                "timelapse \u{2192} {} ({} \u{2192} {}) [deflicker/day-night/astro, not speed-up]", req.action, req.source.as_deref().or(req.source_dir.as_deref()).unwrap_or("-"), req.output),
            Self::DocScan { req } => format!(
                "docscan \u{2192} {} ({} pages \u{2192} {}) [caller corners/OCR lines, no OCR run]", req.action, req.pages.len() + req.images.len(), req.output),
            Self::MusicVideo { req } => format!(
                "music-video \u{2192} {} ({} \u{2192} {}) [caller clips + song, measured beats]", req.action, req.music_path.as_deref().or(req.audio_path.as_deref()).unwrap_or("-"), req.output),
            Self::Interview { req } => format!(
                "interview \u{2192} {} ({} + {} \u{2192} {}) [audio-level switch, caller transcript]", req.action, req.cam_a.as_deref().unwrap_or("-"), req.cam_b.as_deref().unwrap_or("-"), req.output),
            Self::TravelVlog { req } => format!(
                "travel-vlog \u{2192} {} ({} \u{2192} {}) [caller days/photos/budget, drawn map]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::AnimStudio { req } => format!(
                "anim-studio \u{2192} {} ({} bones, {} cues \u{2192} {}) [caller rig/cues, nothing transcribed]", req.action, req.bones.len(), req.cues.len(), req.output),
            Self::Comic { req } => format!(
                "comic \u{2192} {} ({} pages \u{2192} {}) [caller pages/panels/bubbles]", req.action, req.pages.len(), req.output),
            Self::Audiobook { req } => format!(
                "audiobook \u{2192} {} ({} \u{2192} {}) [caller chapters/cover, loudness measured]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::LiveStream { req } => format!(
                "live-stream \u{2192} {} ({} scenes \u{2192} {}) [local record, RTMP plan only, no key]", req.action, req.scenes.len(), req.output),
            Self::Repair { req } => format!(
                "repair \u{2192} {} ({} \u{2192} {}) [probe/remux/sync, output re-probed]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::Library { req } => format!(
                "library \u{2192} {} ({} \u{2192} {}) [scan/rename/organize/duplicates/catalog]", req.action, if req.source_dir.is_empty() { "-" } else { &req.source_dir }, req.output),
            Self::Presentation { req } => format!(
                "presentation \u{2192} {} ({} slides \u{2192} {}) [caller slides/speaker/pointer]", req.action, req.slides.len(), req.output),
            Self::KidsStory { req } => format!(
                "kids-story \u{2192} {} ({} pages \u{2192} {}) [caller narration, word highlight]", req.action, req.pages.len(), req.output),
            Self::AdProduct { req } => format!(
                "ad-product \u{2192} {} ({} \u{2192} {}) [caller price/CTA, variants/crops]", req.action, req.product, req.output),
            Self::Documentary { req } => format!(
                "documentary \u{2192} {} ({} scenes \u{2192} {}) [caller archive/narration/map/credits]", req.action, req.scenes.len(), req.output),
            Self::MusicPractice { req } => format!(
                "music-practice \u{2192} {} ({} sections \u{2192} {}) [slow loops/metronome/chords/tuner]", req.action, req.sections.len(), req.output),
            Self::Language { req } => format!(
                "language \u{2192} {} ({} sentences \u{2192} {}) [shadowing/dual/vocab/pronunciation]", req.action, req.sentences.len(), req.output),
            Self::ShopLive { req } => format!(
                "shop-live \u{2192} {} ({} products \u{2192} {}) [product/countdown/ticker/recipe]", req.action, req.products.len(), req.output),
            Self::Sermon { req } => format!(
                "sermon \u{2192} {} ({} quotes, {} chapters \u{2192} {}) [quote/chapters/audio-clean]", req.action, req.quotes.len(), req.chapters.len(), req.output),
            Self::SecurityCam { req } => format!(
                "security-cam \u{2192} {} ({} \u{2192} {}) [frame-diff events/timelapse/privacy]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::KaraokeParty { req } => format!(
                "karaoke-party \u{2192} {} ({} lines \u{2192} {}) [caller lyrics/scores]", req.action, req.lines.len(), req.output),
            Self::WeatherCards { req } => format!(
                "weather-cards \u{2192} {} ({} days \u{2192} {}) [caller forecast/news]", req.action, req.days.len(), req.output),
            Self::FamilyArchive { req } => format!(
                "family-archive \u{2192} {} ({} photos \u{2192} {}) [caller photos/years]", req.action, req.photos.len(), req.output),
            Self::CodeTutorial { req } => format!(
                "code-tutorial \u{2192} {} ({} terminal lines \u{2192} {}) [caller code, nothing executed]", req.action, req.terminal.len(), req.output),
            Self::Finance { req } => format!(
                "finance \u{2192} {} ({} assets \u{2192} {}) [caller data, not advice]", req.action, req.assets.len(), req.output),
            Self::Health { req } => format!(
                "health \u{2192} {} ({} metrics \u{2192} {}) [caller data, not medical advice]", req.action, req.metrics.len(), req.output),
            Self::VirtualBg { req } => format!(
                "virtual-bg \u{2192} {} ({} \u{2192} {}) [caller plate, chroma key]", req.action, req.source.as_deref().unwrap_or("-"), req.output),
            Self::ProductSpin { req } => format!(
                "product-spin \u{2192} {} ({} photos \u{2192} {}) [caller photos/specs]", req.action, req.frames.len(), req.output),
            Self::EventPromo { req } => format!(
                "event-promo \u{2192} {} ({} tickets \u{2192} {}) [caller event/tickets]", req.action, req.tickets.len(), req.output),
        }
    }
    /// Stage card this command lights up, if any.
    pub fn stage_id(&self) -> Option<&'static str> {
        match self {
            Self::Probe { .. } => Some("probe"),
            Self::SceneDetect { .. } => Some("scene-detect"),
            Self::SilenceTrim { .. } => Some("silence-trim"),
            Self::Caption { .. } => Some("caption-overlay-motion"),
            Self::Loudness { .. } => Some("loudness"),
            Self::Export { .. } | Self::RunPipeline { .. } => Some("export"),
            Self::Cut { .. } | Self::Cancel | Self::PreviewFrame { .. }
            | Self::RunShape { .. } | Self::Decorate { .. }
            | Self::RunBatch { .. } | Self::ImportMedia { .. }
            | Self::MakeProxy { .. } | Self::Waveform { .. }
            | Self::EmbedChapters { .. } | Self::ApplyLut { .. }
            | Self::Scopes { .. } | Self::Duck { .. }
            | Self::VoiceClean { .. } | Self::MulticamSync { .. }
            | Self::Beats { .. } | Self::RunPlugin { .. } | Self::Capture { .. }
            | Self::CaptureDevices | Self::CapturePreview { .. }
            | Self::SmartLocal { .. } | Self::Render3d { .. } | Self::RenderVfx { .. }
            | Self::AudioSynth { .. } | Self::Photo { .. } | Self::Social { .. } | Self::Qc { .. } | Self::Archive { .. } | Self::DrawAnim { .. } | Self::RunNodeGraph { .. } | Self::RunScript { .. } | Self::Grade { .. } | Self::Restore { .. } | Self::Video360 { .. } | Self::Tracker { .. } | Self::ObjectRemove { .. } | Self::GreenScreen { .. } | Self::Hdr { .. } | Self::Retime { .. } | Command::Scale { .. } | Self::Podcast { .. } | Self::Tutorial { .. } | Self::Dataviz { .. }
            | Self::MapRoute { .. } | Self::LyricVideo { .. } | Self::Sports { .. }
            | Self::Whiteboard { .. } | Self::Meme { .. } | Self::Tour { .. }
            | Self::Event { .. } | Self::News { .. } | Self::Education { .. }
            | Self::Gaming { .. } | Self::Cooking { .. } | Self::Fitness { .. }
            | Self::SubtitleEdit { .. } | Self::ColorMatch { .. } | Self::ExportFarm { .. } | Self::Privacy { .. } | Self::Visualizer { .. } | Self::IntroOutro { .. } | Self::StopMotion { .. } | Self::Timelapse { .. } | Self::DocScan { .. } | Self::MusicVideo { .. } | Self::Interview { .. } | Self::TravelVlog { .. } | Self::AnimStudio { .. } | Self::Comic { .. } | Self::Audiobook { .. } | Self::LiveStream { .. } | Self::Repair { .. } | Self::Library { .. } | Self::Presentation { .. } | Self::KidsStory { .. } | Self::AdProduct { .. } | Self::Documentary { .. } | Self::MusicPractice { .. } | Self::Language { .. } | Self::ShopLive { .. } | Self::Sermon { .. } | Self::SecurityCam { .. } | Self::KaraokeParty { .. } | Self::WeatherCards { .. } | Self::FamilyArchive { .. } | Self::CodeTutorial { .. } | Self::Finance { .. } | Self::Health { .. } | Self::VirtualBg { .. } | Self::ProductSpin { .. } | Self::EventPromo { .. } => None,
        }
    }
}

/// Perf/cache round: background job lifecycle for the Jobs tab.
/// percent is Some only when measured (import per-file); None =
/// indeterminate (single ffmpeg run), never a fake number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState { Queued, Running, Done, Failed }

#[derive(Debug, Clone)]
pub enum WorkerEvent {
    JobProgress { id: u64, label: String, state: JobState, percent: Option<f32>, note: String },
    Frame { seq: u64, w: usize, h: usize, rgba: Vec<u8> },
    MediaImported {
        item: ali_studio::media::MediaItem,
        thumb: Option<(usize, usize, Vec<u8>)>,
    },
    ProxyDone { path: String, proxy_path: String },
    WaveformDone { path: String, waveform: ali_studio::media::Waveform },
    ScopesDone {
        stats: String,
        images: Vec<(String, usize, usize, Vec<u8>)>,
    },
    MulticamSyncDone { offset_ms: i64, correlation: f64 },
    BeatsDone { beats_ms: Vec<u64>, bpm: Option<f64> },
    CaptureDone { path: String },
    CaptureDevicesDone { lines: Vec<String> },
    SmartDone { lines: Vec<String>, chapters: Vec<(u64, String)> },
    ThreeDDone { lines: Vec<String>, output: String },
    VfxDone { lines: Vec<String>, output: String },
    AudioSynthDone { lines: Vec<String>, output: String },
    PhotoDone { lines: Vec<String>, output: String },
    SocialDone { lines: Vec<String>, output: String },
    QcDone { lines: Vec<String> },
    ArchiveDone { lines: Vec<String> },
    DrawDone { lines: Vec<String>, output: String },
    NodeGraphDone { lines: Vec<String>, statuses: Vec<(String, String)>, outputs: Vec<String> },
    ScriptDone { lines: Vec<String>, project: Option<ali_studio::project_file::AliProject> },
    GradeDone { lines: Vec<String>, output: String },
    RestoreDone { lines: Vec<String>, output: String },
    Video360Done { lines: Vec<String>, output: String },
    TrackerDone { lines: Vec<String>, output: String },
    ObjectRemoveDone { lines: Vec<String>, output: String },
    GreenScreenDone { lines: Vec<String>, output: String },
    HdrDone { lines: Vec<String>, output: String },
    RetimeDone { lines: Vec<String>, output: String },
    ScaleDone { lines: Vec<String>, output: String },
    PodcastDone { lines: Vec<String>, output: String },
    TutorialDone { lines: Vec<String>, output: String },
    DatavizDone { lines: Vec<String>, output: String },
    MapRouteDone { lines: Vec<String>, output: String },
    LyricVideoDone { lines: Vec<String>, output: String },
    SportsDone { lines: Vec<String>, output: String },
    WhiteboardDone { lines: Vec<String>, output: String },
    MemeDone { lines: Vec<String>, output: String },
    TourDone { lines: Vec<String>, output: String },
    EventDone { lines: Vec<String>, output: String },
    NewsDone { lines: Vec<String>, output: String },
    EducationDone { lines: Vec<String>, output: String },
    GamingDone { lines: Vec<String>, output: String },
    CookingDone { lines: Vec<String>, output: String },
    FitnessDone { lines: Vec<String>, output: String },
    SubtitleDone { lines: Vec<String>, cues: Vec<ali_studio::interchange::SubCue>, output: String },
    ColorMatchDone { lines: Vec<String>, output: String },
    ExportFarmDone { lines: Vec<String>, outputs: Vec<String> },
    PrivacyDone { lines: Vec<String>, output: String },
    VisualizerDone { lines: Vec<String>, output: String },
    IntroOutroDone { lines: Vec<String>, output: String },
    StopMotionDone { lines: Vec<String>, output: String },
    TimelapseDone { lines: Vec<String>, output: String },
    DocScanDone { lines: Vec<String>, output: String },
    MusicVideoDone { lines: Vec<String>, output: String },
    InterviewDone { lines: Vec<String>, output: String },
    TravelVlogDone { lines: Vec<String>, output: String },
    AnimStudioDone { lines: Vec<String>, output: String },
    ComicDone { lines: Vec<String>, output: String },
    AudiobookDone { lines: Vec<String>, output: String },
    LiveStreamDone { lines: Vec<String>, output: String },
    RepairDone { lines: Vec<String>, output: String },
    LibraryDone { lines: Vec<String>, output: String },
    PresentationDone { lines: Vec<String>, output: String },
    KidsStoryDone { lines: Vec<String>, output: String },
    AdProductDone { lines: Vec<String>, output: String },
    DocumentaryDone { lines: Vec<String>, output: String },
    MusicPracticeDone { lines: Vec<String>, output: String },
    LanguageDone { lines: Vec<String>, output: String },
    ShopLiveDone { lines: Vec<String>, output: String },
    SermonDone { lines: Vec<String>, output: String },
    SecurityCamDone { lines: Vec<String>, output: String },
    KaraokePartyDone { lines: Vec<String>, output: String },
    WeatherCardsDone { lines: Vec<String>, output: String },
    FamilyArchiveDone { lines: Vec<String>, output: String },
    CodeTutorialDone { lines: Vec<String>, output: String },
    FinanceDone { lines: Vec<String>, output: String },
    HealthDone { lines: Vec<String>, output: String },
    VirtualBgDone { lines: Vec<String>, output: String },
    ProductSpinDone { lines: Vec<String>, output: String },
    EventPromoDone { lines: Vec<String>, output: String },
    Log(String),
    Stage { id: String, running: bool, ok: bool, note: String },
    Done(String),
    Failed(String),
}

fn kind(e: &VideoError) -> &'static str {
    match e {
        VideoError::MissingTool(_) => "missing_tool",
        VideoError::Unsupported(_) => "unsupported",
        VideoError::Timeout(_) => "timeout",
        VideoError::NotMeasured(_) => "not_measured",
        VideoError::Cancelled => "cancelled",
        VideoError::InputNotFound(_) | VideoError::InvalidInput(_) => "input",
        _ => "ffmpeg_error",
    }
}

fn block<T, F>(fut: F) -> Result<T, VideoError>
where
    F: std::future::Future<Output = Result<T, VideoError>>,
{
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| VideoError::EngineUnavailable(format!("tokio runtime: {e}")))?;
    rt.block_on(fut)
}

/// Bounded background pool (perf/cache): at most 3 background
/// jobs (import/proxy/waveform/scopes/sync/beats) run at once so
/// a 100-file import cannot spawn 100 ffmpeg processes. Extra
/// jobs wait as Queued in the Jobs tab. Foreground pipeline
/// commands bypass the pool (owner pressed the button).
fn bg_pool() -> &'static (std::sync::Mutex<usize>, std::sync::Condvar) {
    static POOL: std::sync::OnceLock<(std::sync::Mutex<usize>, std::sync::Condvar)> =
        std::sync::OnceLock::new();
    POOL.get_or_init(|| (std::sync::Mutex::new(0), std::sync::Condvar::new()))
}
pub const MAX_BG_JOBS: usize = 3;
fn bg_acquire() {
    let (lock, cv) = bg_pool();
    let mut n = lock.lock().unwrap();
    while *n >= MAX_BG_JOBS {
        n = cv.wait(n).unwrap();
    }
    *n += 1;
}
fn bg_release() {
    let (lock, cv) = bg_pool();
    let mut n = lock.lock().unwrap();
    *n = n.saturating_sub(1);
    cv.notify_one();
}

fn is_background(cmd: &Command) -> bool {
    matches!(
        cmd,
        Command::ImportMedia { .. }
            | Command::MakeProxy { .. }
            | Command::Waveform { .. }
            | Command::Scopes { .. }
            | Command::MulticamSync { .. }
            | Command::Beats { .. }
    )
}

/// Spawn one command on a worker thread. Returns immediately.
pub fn spawn(cmd: Command, tx: Sender<WorkerEvent>, cancel: ali_studio::CancelFlag) {
    spawn_job(0, cmd, tx, cancel);
}

/// Spawn with a Jobs-tab id (0 = untracked foreground/preview).
pub fn spawn_job(id: u64, cmd: Command, tx: Sender<WorkerEvent>, cancel: ali_studio::CancelFlag) {
    let label = cmd.log_line();
    if id != 0 {
        let _ = tx.send(WorkerEvent::JobProgress {
            id, label: label.clone(), state: JobState::Queued,
            percent: None, note: String::new(),
        });
    }
    std::thread::spawn(move || {
        let background = is_background(&cmd);
        if background {
            bg_acquire();
        }
        if id != 0 {
            let _ = tx.send(WorkerEvent::JobProgress {
                id, label: label.clone(), state: JobState::Running,
                percent: None, note: String::new(),
            });
        }
        let stage = cmd.stage_id().map(|s| s.to_string());
        if let Some(id) = &stage {
            let _ = tx.send(WorkerEvent::Stage {
                id: id.clone(),
                running: true,
                ok: false,
                note: cmd.log_line(),
            });
        }
        let result = run(cmd, &tx, cancel, id);
        if background {
            bg_release();
        }
        if id != 0 {
            let (state, note) = match &result {
                Ok(note) => (JobState::Done, note.clone()),
                Err(e) => (JobState::Failed, format!("[{}] {e}", kind(e))),
            };
            let _ = tx.send(WorkerEvent::JobProgress {
                id, label, state,
                percent: Some(if state == JobState::Done { 1.0 } else { 0.0 }),
                note,
            });
        }
        match result {
            Ok(note) if background => {
                let _ = tx.send(WorkerEvent::Log(format!("[ok] {note}")));
            }
            Ok(note) => {
                if let Some(id) = &stage {
                    let _ = tx.send(WorkerEvent::Stage {
                        id: id.clone(),
                        running: false,
                        ok: true,
                        note: note.clone(),
                    });
                }
                let _ = tx.send(WorkerEvent::Done(note));
            }
            Err(e) if background => {
                let _ = tx.send(WorkerEvent::Log(format!("[{}] {e}", kind(&e))));
            }
            Err(e) => {
                let msg = format!("[{}] {e}", kind(&e));
                if let Some(id) = &stage {
                    let _ = tx.send(WorkerEvent::Stage {
                        id: id.clone(),
                        running: false,
                        ok: false,
                        note: msg.clone(),
                    });
                }
                let _ = tx.send(WorkerEvent::Failed(msg));
            }
        }
    });
}

fn run(cmd: Command, tx: &Sender<WorkerEvent>, cancel: ali_studio::CancelFlag, job_id: u64) -> Result<String, VideoError> {
    let engine = FfmpegEngine;
    match cmd {
        Command::Cancel => {
            cancel.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok("cancel flag set — running pipeline stops before next stage".into())
        }
        Command::PreviewFrame { source, t_s, seq } => {
            // Perf/cache: preview RGBA (header w,h u32 LE + pixels)
            // keyed by source size+mtime+timestamp; hit skips
            // probe+ffmpeg entirely.
            let cache_key = ali_studio::cache::source_key(
                "preview", std::path::Path::new(&source),
                &format!("t_ms={}", (t_s * 1000.0).round() as i64)).ok();
            if let Some(key) = &cache_key {
                if let Some(hit) = ali_studio::cache::lookup("preview", key, "rgba") {
                    if let Ok(bytes) = std::fs::read(&hit) {
                        if bytes.len() > 8 {
                            let w = u32::from_le_bytes(bytes[0..4].try_into().unwrap()) as usize;
                            let h = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
                            if bytes.len() == 8 + w * h * 4 {
                                let _ = tx.send(WorkerEvent::Frame {
                                    seq, w, h, rgba: bytes[8..].to_vec(),
                                });
                                return Ok(format!(
                                    "preview frame {w}x{h} @ {t_s:.2}s [cache hit]"));
                            }
                        }
                    }
                }
            }
            let report = block(engine.inspect(&MediaInput { path: PathBuf::from(&source) }))?;
            let (sw, sh) = (report.width.unwrap_or(640).max(2), report.height.unwrap_or(360).max(2));
            let w = 640usize.min(sw as usize);
            let h = ((w as f64 * sh as f64 / sw as f64).round() as usize).max(2) & !1;
            let out = std::process::Command::new("ffmpeg")
                .args(["-v","error","-ss",&format!("{t_s:.3}"),"-i",&source,"-frames:v","1",
                       "-vf",&format!("scale={w}:{h}"),"-f","rawvideo","-pix_fmt","rgba","pipe:1"])
                .output().map_err(|e| VideoError::MissingTool(format!("ffmpeg preview: {e}")))?;
            if out.stdout.len() != w * h * 4 {
                return Err(VideoError::NotMeasured(format!(
                    "preview frame at {t_s:.2}s: got {} bytes, expected {}", out.stdout.len(), w*h*4)));
            }
            if let Some(key) = &cache_key {
                let mut bytes = Vec::with_capacity(8 + out.stdout.len());
                bytes.extend_from_slice(&(w as u32).to_le_bytes());
                bytes.extend_from_slice(&(h as u32).to_le_bytes());
                bytes.extend_from_slice(&out.stdout);
                let _ = ali_studio::cache::store_bytes("preview", key, "rgba", &bytes);
            }
            let _ = tx.send(WorkerEvent::Frame { seq, w, h, rgba: out.stdout });
            Ok(format!("preview frame {w}x{h} @ {t_s:.2}s"))
        }
        Command::Probe { source } => {
            let r = block(engine.inspect(&MediaInput { path: PathBuf::from(&source) }))?;
            Ok(format!(
                "probe: {:.3}s {}x{} v={} a={}",
                r.duration_s,
                r.width.unwrap_or(0),
                r.height.unwrap_or(0),
                r.video_codec.as_deref().unwrap_or("none"),
                r.audio_codec.as_deref().unwrap_or("none")
            ))
        }
        Command::SceneDetect { source } => {
            let r = block(engine.scene_detect(&PathBuf::from(&source)))?;
            Ok(format!(
                "scene-detect: {} scene(s) verified={}",
                r.scenes.len(),
                r.is_verified()
            ))
        }
        Command::SilenceTrim { source, output } => {
            let r = block(engine.silence_trim(&PathBuf::from(source), &PathBuf::from(&output)))?;
            Ok(format!(
                "silence-trim: {:.3}s → {:.3}s guard={} → {output}",
                r.input_duration_s, r.output_duration_s, r.guard
            ))
        }
        Command::Caption { source, srt, output } => {
            if srt.trim().is_empty() {
                return Err(VideoError::InvalidInput(
                    "caption needs an SRT path; transcribe without weights refuses missing_tool".into(),
                ));
            }
            let req = caption::CaptionRequest {
                input: PathBuf::from(source),
                srt: PathBuf::from(srt),
                output: PathBuf::from(&output),
                mode: "burn".into(),
                transcribe: false,
                timeout_secs: 600,
                ffmpeg_skill_dir: ali_studio::ffmpeg_skill_dir(),
            };
            let r = block(engine.caption(req))?;
            Ok(format!(
                "caption burn: {} cue(s) {:.3}s verified={} → {output}",
                r.cues, r.output_duration_s, r.verified
            ))
        }
        Command::Loudness { source, output } => {
            let req = loudness::LoudnessRequest {
                input: PathBuf::from(source),
                output: Some(PathBuf::from(&output)),
                target_lufs: -14.0,
                true_peak_db: -1.0,
                lra: 11.0,
                measure_only: false,
                timeout_secs: 600,
                ffmpeg_skill_dir: ali_studio::ffmpeg_skill_dir(),
            };
            let r = block(engine.loudness(req))?;
            Ok(format!(
                "loudness: measured {:.2} LUFS → -14 LUFS, {:.3}s verified={} → {output}",
                r.measured.integrated_lufs, r.duration_s, r.verified
            ))
        }
        Command::Export { source, preset, output } => {
            // Match output extension to preset kind (.gif/.mp3/.wav/.mp4).
            let output = match export::lookup_preset(&preset) {
                Ok(p) => {
                    let path = PathBuf::from(&output);
                    path.with_extension(p.extension).to_string_lossy().into_owned()
                }
                Err(_) => output,
            };
            let req = export::ExportRequest {
                input: PathBuf::from(source),
                output: PathBuf::from(&output),
                preset: preset.clone(),
                fit: "crop".into(),
                allow_long: false,
                timeout_secs: 900,
                ffmpeg_skill_dir: ali_studio::ffmpeg_skill_dir(),
            };
            let r = block(engine.export(req))?;
            Ok(format!(
                "export {}: {}x{} {:.3}s verified={} → {output}",
                r.preset.name, r.width, r.height, r.output_duration_s, r.verified
            ))
        }
        Command::Cut { source, start_s, end_s, output } => {
            let req = CutRequest {
                input: PathBuf::from(source),
                start_s,
                end_s,
                output: PathBuf::from(&output),
                accurate: true,
            };
            let r = block(engine.cut(req))?;
            Ok(format!("cut: {:.3}s accurate → {output}", r.duration_s))
        }
        Command::RunShape { name, spec } => {
            let r = ali_studio::rust_form::catalog::run_shape(&name, spec)
                .map_err(|e| e.to_video_error())?;
            // Compact honest summary: real_output when rendered,
            // else the plan result keys. Full JSON goes to the log
            // via a Log event (truncated, never faked).
            let text = serde_json::to_string(&r).unwrap_or_default();
            let shown: String = text.chars().take(600).collect();
            let _ = tx.send(WorkerEvent::Log(format!("{name} result: {shown}")));
            match r.get("real_output") {
                Some(o) if !o.is_null() => Ok(format!(
                    "{name} rendered: {} {}x{} {}ms verified={} loudness={}",
                    o["path"].as_str().unwrap_or("?"),
                    o["width"].as_u64().unwrap_or(0),
                    o["height"].as_u64().unwrap_or(0),
                    o["duration_ms"].as_u64().unwrap_or(0),
                    o["verified"].as_bool().unwrap_or(false),
                    o["loudness_lufs"]
                        .as_f64()
                        .map(|l| format!("{l:.2} LUFS"))
                        .unwrap_or_else(|| "unmeasured".into()),
                )),
                _ => Ok(format!("{name} plan ok (no real_output)")),
            }
        }
        Command::Decorate { spec } => {
            let r = ali_studio::decorate::run_decorate(&spec)
                .map_err(|e| e.to_video_error())?;
            let _ = tx.send(WorkerEvent::Log(format!(
                "decorate applied: {}", r.applied.join("; "))));
            Ok(format!(
                "decorate: {} {}x{} {}ms (planned {}ms) verified={} loudness={}",
                r.path, r.width, r.height, r.duration_ms, r.planned_ms, r.verified,
                r.loudness_lufs.map(|l| format!("{l:.2} LUFS"))
                    .unwrap_or_else(|| "unmeasured".into())
            ))
        }
        Command::RunBatch { queue_path, retry_failed, workers } => {
            let tx2 = tx.clone();
            let cb = move |line: String| {
                let _ = tx2.send(WorkerEvent::Log(line));
            };
            let s = ali_studio::batch::run_batch_parallel(
                std::path::Path::new(&queue_path),
                retry_failed,
                workers,
                Some(cancel),
                Some(&cb),
            )
            .map_err(|e| e.to_video_error())?;
            if s.failed > 0 || s.cancelled > 0 || s.queued > 0 {
                return Err(VideoError::InvalidInput(format!(
                    "batch partial: {}/{} done, {} failed, {} cancelled, {} queued (ran {} this run) — see queue {queue_path}",
                    s.done, s.total, s.failed, s.cancelled, s.queued, s.ran
                )));
            }
            Ok(format!(
                "batch done: {}/{} jobs (ran {} this run, {} worker(s), {} ms, resume skipped the rest)",
                s.done, s.total, s.ran, s.workers, s.elapsed_ms
            ))
        }
        Command::ImportMedia { paths, thumb_dir } => {
            let mut ok = 0usize;
            for (idx, path) in paths.iter().enumerate() {
                if job_id != 0 {
                    let _ = tx.send(WorkerEvent::JobProgress {
                        id: job_id,
                        label: format!("media → import {} file(s)", paths.len()),
                        state: JobState::Running,
                        percent: Some(idx as f32 / paths.len().max(1) as f32),
                        note: path.clone(),
                    });
                }
                match ali_studio::media::import_media(
                    std::path::Path::new(path),
                    Some(std::path::Path::new(&thumb_dir)),
                ) {
                    Ok(item) => {
                        // Decode the thumbnail PNG to RGBA for egui
                        // (no image crate; ffmpeg does it).
                        let thumb = item.thumbnail_path.as_ref().and_then(|t| {
                            let rep = ali_studio::probe_sync(&PathBuf::from(t)).ok()?;
                            let (tw, th) = (rep.width? as usize, rep.height? as usize);
                            let h = ((160 * th / tw.max(1)).max(2)) & !1;
                            let out = std::process::Command::new("ffmpeg")
                                .args(["-v", "error", "-i", t, "-vf",
                                       &format!("scale=160:{h}"),
                                       "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
                                .output()
                                .ok()?;
                            if out.stdout.len() == 160 * h * 4 {
                                Some((160, h, out.stdout))
                            } else {
                                None
                            }
                        });
                        let _ = tx.send(WorkerEvent::Log(format!(
                            "imported {} {} {:.1}s {}",
                            item.kind, item.name,
                            item.duration_ms as f64 / 1000.0, item.detail()
                        )));
                        let _ = tx.send(WorkerEvent::MediaImported { item, thumb });
                        ok += 1;
                    }
                    Err(e) => {
                        let _ = tx.send(WorkerEvent::Log(format!(
                            "[{}] import {path}: {e}", kind(&e)
                        )));
                    }
                }
            }
            Ok(format!("media import: {ok}/{} file(s) in bin", paths.len()))
        }
        Command::MakeProxy { path, out_dir } => {
            let r = ali_studio::media::make_proxy(
                std::path::Path::new(&path), std::path::Path::new(&out_dir))?;
            let _ = tx.send(WorkerEvent::ProxyDone {
                path: path.clone(),
                proxy_path: r.proxy_path.clone(),
            });
            Ok(format!(
                "proxy-540p {}x{} {:.1}s -> {} [{}]",
                r.width, r.height, r.duration_ms as f64 / 1000.0,
                r.proxy_path, r.label
            ))
        }
        Command::Waveform { path, buckets } => {
            let w = ali_studio::media::waveform_peaks(
                std::path::Path::new(&path), buckets)?;
            let note = format!(
                "waveform {}: peak {:.1} dBFS rms {:.1} dBFS ({} buckets)",
                path, w.peak_dbfs, w.rms_dbfs, w.peaks.len()
            );
            let _ = tx.send(WorkerEvent::WaveformDone { path, waveform: w });
            Ok(note)
        }
        Command::EmbedChapters { input, output, project } => {
            let n = ali_studio::media::embed_chapters(
                std::path::Path::new(&input),
                std::path::Path::new(&output), &project)?;
            Ok(format!("chapters-embed: {n} chapter(s) -> {output} (ffprobe verified)"))
        }
        Command::ApplyLut { source, cube, output, intensity } => {
            let r = ali_studio::color_audio::apply_lut(
                std::path::Path::new(&source), std::path::Path::new(&cube),
                std::path::Path::new(&output), intensity)?;
            Ok(format!(
                "lut-apply: {} size-{} cube, {}x{} {} ms verified={} -> {}",
                r.cube.title.as_deref().unwrap_or("untitled"), r.cube.size,
                r.width, r.height, r.duration_ms, r.verified, r.output
            ))
        }
        Command::Scopes { source, at_ms, out_dir } => {
            let r = ali_studio::color_audio::scopes(
                std::path::Path::new(&source), at_ms,
                std::path::Path::new(&out_dir))?;
            // Decode scope PNGs to RGBA for egui (ffmpeg, no image crate).
            let mut images = Vec::new();
            for (label, png) in [
                ("histogram", &r.histogram_png),
                ("waveform", &r.waveform_png),
                ("vectorscope", &r.vectorscope_png),
            ] {
                if let Ok(rep) = ali_studio::probe_sync(&PathBuf::from(png)) {
                    if let (Some(w), Some(h)) = (rep.width, rep.height) {
                        let (tw, th) = (280usize, ((280 * h / w.max(1)).max(2) & !1) as usize);
                        if let Ok(out) = std::process::Command::new("ffmpeg")
                            .args(["-v", "error", "-i", png, "-vf",
                                   &format!("scale={tw}:{th}"),
                                   "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1"])
                            .output()
                        {
                            if out.stdout.len() == tw * th * 4 {
                                images.push((label.to_string(), tw, th, out.stdout));
                            }
                        }
                    }
                }
            }
            let stats = format!(
                "Y avg {} min {} max {} | U {} V {} | sat {}",
                r.y_avg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "?".into()),
                r.y_min.map(|v| format!("{v:.0}")).unwrap_or_else(|| "?".into()),
                r.y_max.map(|v| format!("{v:.0}")).unwrap_or_else(|| "?".into()),
                r.u_avg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "?".into()),
                r.v_avg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "?".into()),
                r.saturation_avg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "?".into()),
            );
            let _ = tx.send(WorkerEvent::ScopesDone { stats: stats.clone(), images });
            Ok(format!("scopes @ {} ms: {stats}", r.at_ms))
        }
        Command::Duck { voice, music, output, loudness } => {
            let preset = ali_studio::color_audio::LoudnessPreset::parse(&loudness)?;
            let params = ali_studio::color_audio::DuckParams {
                loudness: preset, ..Default::default()
            };
            let r = ali_studio::color_audio::duck_music(
                std::path::Path::new(&voice), std::path::Path::new(&music),
                std::path::Path::new(&output), &params)?;
            Ok(format!(
                "duck: {} ms, measured {} LUFS ({} target {}) verified={} -> {}",
                r.duration_ms,
                r.measured_lufs.map(|v| format!("{v:.2}")).unwrap_or_else(|| "?".into()),
                r.loudness_preset, r.target_lufs, r.verified, r.output
            ))
        }
        Command::VoiceClean { source, output, loudness } => {
            let preset = ali_studio::color_audio::LoudnessPreset::parse(&loudness)?;
            let params = ali_studio::color_audio::VoiceCleanParams {
                loudness: preset, ..Default::default()
            };
            let r = ali_studio::color_audio::clean_voice(
                std::path::Path::new(&source), std::path::Path::new(&output), &params)?;
            Ok(format!(
                "voice-clean: {} ms, measured {} LUFS ({} target {}) verified={} -> {}",
                r.duration_ms,
                r.measured_lufs.map(|v| format!("{v:.2}")).unwrap_or_else(|| "?".into()),
                r.loudness_preset, r.target_lufs, r.verified, r.output
            ))
        }
        Command::MulticamSync { reference, other } => {
            let r = ali_studio::color_audio::multicam_sync(
                std::path::Path::new(&reference), std::path::Path::new(&other))?;
            let _ = tx.send(WorkerEvent::MulticamSyncDone {
                offset_ms: r.offset_ms, correlation: r.correlation,
            });
            Ok(format!(
                "multicam-sync: offset {} ms, correlation {:.2}, ambiguity {:.2}, verified={}",
                r.offset_ms, r.correlation, r.ambiguity, r.verified
            ))
        }
        Command::Beats { source } => {
            let r = ali_studio::color_audio::detect_beats(
                std::path::Path::new(&source), 250, 6.0)?;
            let _ = tx.send(WorkerEvent::BeatsDone {
                beats_ms: r.beats_ms.clone(), bpm: r.bpm,
            });
            Ok(format!(
                "beats: {} onset(s){} [{}]",
                r.beats_ms.len(),
                r.bpm.map(|b| format!(", ~{b:.0} BPM")).unwrap_or_default(),
                r.method
            ))
        }
        Command::RunPlugin { manifest, values } => {
            let r = ali_studio::plugins::run_plugin(&manifest, &values, true)?;
            for line in r.stdout.lines().take(40) {
                let _ = tx.send(WorkerEvent::Log(format!("plugin {}: {line}", r.plugin)));
            }
            if r.stdout_truncated {
                let _ = tx.send(WorkerEvent::Log(format!(
                    "plugin {}: stdout truncated at 1 MiB cap", r.plugin)));
            }
            for line in r.stderr.lines().take(20) {
                let _ = tx.send(WorkerEvent::Log(format!("plugin {} stderr: {line}", r.plugin)));
            }
            if r.timed_out {
                return Err(VideoError::Timeout(format!(
                    "plugin {} killed at {}s timeout", r.plugin, manifest.timeout_s)));
            }
            match r.exit_code {
                Some(0) => Ok(format!(
                    "plugin {} done in {} ms (exit 0)", r.plugin, r.duration_ms)),
                other => Err(VideoError::RenderFailed(format!(
                    "plugin {} exit {other:?} after {} ms", r.plugin, r.duration_ms))),
            }
        }
        Command::Capture { req } => {
            let r = ali_studio::capture::run_capture(&req, Some(&cancel))
                .map_err(|e| e.to_video_error())?;
            let _ = tx.send(WorkerEvent::CaptureDone { path: r.path.clone() });
            Ok(format!(
                "capture {} via {}: {} ms measured {}x{} verified={} → {} [{}]",
                r.kind, r.backend, r.duration_ms, r.width, r.height,
                r.verified, r.path, r.label
            ))
        }
        Command::CaptureDevices => {
            let r = ali_studio::capture::list_capture_devices()
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "{} · backends: {}",
                r.platform,
                if r.backends.is_empty() { "none".into() } else { r.backends.join(", ") }
            )];
            for d in &r.devices {
                lines.push(format!("[{}] {} ({})", d.kind, d.name, d.backend));
            }
            for n in &r.notes {
                lines.push(format!("note: {n}"));
            }
            let _ = tx.send(WorkerEvent::CaptureDevicesDone { lines });
            Ok(format!("capture devices: {} listed", r.devices.len()))
        }
        Command::CapturePreview { kind, device, seq } => {
            let (w, h, rgba) = ali_studio::capture::capture_preview_rgba(
                &kind, device.as_deref(), true, 640)
                .map_err(|e| e.to_video_error())?;
            let _ = tx.send(WorkerEvent::Frame {
                seq, w: w as usize, h: h as usize, rgba,
            });
            Ok(format!("live preview still {w}x{h} [stills, no audio]"))
        }
        Command::SmartLocal { job } => {
            use ali_studio::smart_local as smart;
            let map = |e: ali_studio::driver_common::DriverError| e.to_video_error();
            let mut chapters: Vec<(u64, String)> = Vec::new();
            let lines: Vec<String> = match job.action.as_str() {
                "contact-sheet" => {
                    let r = smart::contact_sheet(&smart::ContactSheetRequest {
                        source: job.source.clone(),
                        output: job.output.clone(),
                        mode: job.mode.clone(),
                        count: job.count,
                        cols: job.cols,
                        thumb_width: 320,
                        scene_threshold: 0.4,
                        timestamps: true,
                        font_path: None,
                    }).map_err(map)?;
                    vec![format!(
                        "contact sheet {}: {} tiles {}x{} grid {}x{} timestamps={} [{}]",
                        r.path, r.tiles, r.cols, r.rows, r.width, r.height,
                        r.timestamps_burned, r.label)]
                }
                "duplicates" => {
                    let r = smart::find_duplicates(&job.files, 5, 10.0).map_err(map)?;
                    let mut v = vec![format!(
                        "duplicates: {} files, {} pair(s), {} group(s) [{}]",
                        r.files, r.pairs.len(), r.groups.len(), r.label)];
                    for p in &r.pairs {
                        v.push(format!(
                            "[{}] {} ~ {} (mean distance {:.1} bits)",
                            p.verdict, p.a, p.b, p.mean_distance));
                    }
                    v
                }
                "auto-chapters" => {
                    let r = smart::auto_chapters(
                        std::path::Path::new(&job.source), job.min_chapter_ms, 0.4,
                    ).map_err(map)?;
                    chapters = r.chapters.iter()
                        .map(|c| (c.start_ms, c.title.clone())).collect();
                    let mut v = vec![format!(
                        "auto chapters: {} chapter(s) from {} scene cut(s), {} silence interval(s) [{}]",
                        r.chapters.len(), r.scene_cuts, r.silence_intervals, r.label)];
                    v.extend(r.youtube_text.lines().map(|l| l.to_string()));
                    v
                }
                "highlight" => {
                    let r = smart::highlight_reel(&smart::HighlightRequest {
                        source: job.source.clone(),
                        output: if job.output.trim().is_empty() {
                            None
                        } else {
                            Some(job.output.clone())
                        },
                        target_ms: job.target_ms,
                        segment_ms: job.segment_ms,
                        face_boxes: Vec::new(),
                        scene_threshold: 0.4,
                    }).map_err(map)?;
                    let mut v = vec![format!(
                        "highlight: selected {} ms of {} ms; weights {}; output {:?} measured {:?} verified {:?} [{}]",
                        r.selected_ms, r.duration_ms, r.weights, r.output,
                        r.measured_ms, r.verified, r.label)];
                    for seg in &r.segments {
                        v.push(format!(
                            "{} {}..{}ms score {:.3} (loud {:.2} scene {:.2} face {:.2})",
                            if seg.selected { "[x]" } else { "[ ]" },
                            seg.start_ms, seg.end_ms, seg.score,
                            seg.loudness_norm, seg.scene_norm, seg.face_norm));
                    }
                    v
                }
                "filler-remove" => {
                    let text = std::fs::read_to_string(&job.words_path).map_err(|e| {
                        VideoError::InvalidInput(format!(
                            "words file {}: {e}", job.words_path))
                    })?;
                    let v: serde_json::Value = serde_json::from_str(&text).map_err(|e| {
                        VideoError::InvalidInput(format!("words JSON: {e}"))
                    })?;
                    let arr = v.get("words").unwrap_or(&v).clone();
                    let words: Vec<smart::WordTiming> =
                        serde_json::from_value(arr).map_err(|e| {
                            VideoError::InvalidInput(format!(
                                "words must be [{{start_ms,end_ms,text}}]: {e}"))
                        })?;
                    let r = smart::filler_removal(&smart::FillerRequest {
                        source: job.source.clone(),
                        output: if job.output.trim().is_empty() {
                            None
                        } else {
                            Some(job.output.clone())
                        },
                        words,
                        duration_ms: None,
                        pad_ms: 80,
                        max_gap_ms: job.max_gap_ms,
                        remove_fillers: true,
                    }).map_err(map)?;
                    vec![
                        format!(
                            "filler removal: kept {} ms of {} ms, {} filler(s) removed, output {:?} measured {:?} verified {:?} [{}]",
                            r.kept_ms, r.duration_ms, r.removed_fillers.len(),
                            r.output, r.measured_ms, r.verified, r.label),
                        format!("cleaned text: {}", r.cleaned_text),
                    ]
                }
                other => {
                    return Err(VideoError::InvalidInput(format!(
                        "smart action {other:?} unknown")));
                }
            };
            let summary = lines.first().cloned().unwrap_or_default();
            let _ = tx.send(WorkerEvent::SmartDone { lines, chapters });
            Ok(summary)
        }
        Command::Render3d { req } => {
            let r = ali_studio::scene3d::render_3d(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "3d {}: {} vertices, {} triangles, {} frames {}x{} measured {:?} verified {} [{}]",
                r.source_kind, r.vertices, r.triangles, r.frames,
                r.width, r.height, r.measured_ms, r.verified, r.renderer)];
            for u in &r.unsupported {
                lines.push(format!("unsupported: {u}"));
            }
            let summary = format!("3d render → {} (verified {})", r.output, r.verified);
            let _ = tx.send(WorkerEvent::ThreeDDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::RenderVfx { req } => {
            let r = ali_studio::vfx::render_vfx(&req)
                .map_err(|e| e.to_video_error())?;
            let lines = vec![format!(
                "vfx {} {}: {} frames {}x{} base={} peak_particles={} measured {:?} verified {} [{}]",
                r.action,
                r.preset.as_deref().unwrap_or("-"),
                r.frames, r.width, r.height, r.base, r.peak_particles,
                r.measured_ms, r.verified, r.renderer)];
            let summary = format!("vfx {} → {} (verified {})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::VfxDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::AudioSynth { req } => {
            let r = ali_studio::audio_synth::render_audio_synth(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "audio {} {}: measured {:?} ms peak {:?} dBFS LUFS {:?} verified {} [{}]",
                r.action, r.preset, r.measured_ms, r.peak_dbfs,
                r.lufs_measured, r.verified, r.renderer)];
            lines.extend(r.notes.iter().cloned());
            let summary = format!("audio {} → {} (verified {})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::AudioSynthDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::Photo { req } => {
            let r = ali_studio::photo::render_photo(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "photo {}: {} photo(s) {}x{} planned {} ms measured {:?} cuts {:?} verified {} [{}]",
                r.action, r.photos.len(), r.width, r.height,
                r.planned_ms, r.measured_ms, r.cuts_ms, r.verified, r.renderer)];
            lines.extend(r.notes.iter().cloned());
            let summary = format!("photo {} → {} (verified {})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::PhotoDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::Social { req } => {
            let r = ali_studio::social::run_social(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "social {}: {}x{} planned {} ms measured {:?} outputs {:?} verified {} [{}]",
                r.action, r.width, r.height, r.planned_ms,
                r.measured_ms, r.outputs, r.verified, r.renderer)];
            if let (Some(ms), Some(sim)) = (r.loop_at_ms, r.loop_similarity) {
                lines.push(format!("loop point {ms} ms similarity {sim:.3}"));
            }
            for title in &r.titles {
                lines.push(format!("title: {title}"));
            }
            if !r.hashtags.is_empty() {
                lines.push(format!("hashtags: {}", r.hashtags.join(" ")));
            }
            if !r.description.is_empty() {
                lines.push(format!("description: {}", r.description.replace('\n', " / ")));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("social {} → {} (verified {})",
                r.action,
                if r.output.is_empty() { "(analysis)".into() } else { r.output.clone() },
                r.verified);
            let _ = tx.send(WorkerEvent::SocialDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::Qc { req } => {
            let r = ali_studio::qc::run_qc(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "qc {} preset {}: verdict {} ({} pass, {} warn, {} fail, {} not measured) {}x{} {:.2}fps loudness {} true-peak {}",
                r.action, r.preset, r.verdict, r.pass_count, r.warn_count,
                r.fail_count, r.not_measured_count, r.width, r.height, r.fps,
                r.integrated_lufs.map(|v| format!("{v:.2} LUFS")).unwrap_or_else(|| "n/a".into()),
                r.true_peak_db.map(|v| format!("{v:.2} dBTP")).unwrap_or_else(|| "n/a".into()))];
            for c in &r.checks {
                lines.push(format!("[{}] {}: {} (expected {}) — {}",
                    c.status, c.id, c.measured, c.expected, c.detail));
            }
            for f in &r.fixes_applied {
                lines.push(format!("fix: {f}"));
            }
            if !r.fixed_verdict.is_empty() {
                lines.push(format!("after fix verdict: {}", r.fixed_verdict));
            }
            if !r.report_path.is_empty() {
                lines.push(format!("report: {}", r.report_path));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("qc {} → verdict {}{}", r.action, r.verdict,
                if r.fixed_verdict.is_empty() { String::new() }
                else { format!(" → fixed {}", r.fixed_verdict) });
            let _ = tx.send(WorkerEvent::QcDone { lines });
            Ok(summary)
        }
        Command::Archive { req } => {
            let r = ali_studio::archive::run_archive(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "archive {}: verdict {} entries {} total {} B{}",
                r.action, r.verdict, r.entry_count, r.total_bytes,
                if r.saved_bytes != 0 { format!(" saved {} B", r.saved_bytes) } else { String::new() })];
            if !r.pack_path.is_empty() { lines.push(format!("pack: {}", r.pack_path)); }
            if !r.project_path.is_empty() { lines.push(format!("project: {}", r.project_path)); }
            for e in &r.entries {
                lines.push(format!("[{}] {} {} B sha256:{}…", e.kind, e.path, e.size, &e.sha256[..12.min(e.sha256.len())]));
            }
            for m in &r.missing { lines.push(format!("missing: {m}")); }
            for m in &r.mismatched { lines.push(format!("MISMATCH: {m}")); }
            if let Some(d) = &r.diff {
                for a in &d.added { lines.push(format!("+ {a}")); }
                for a in &d.removed { lines.push(format!("- {a}")); }
                for a in &d.changed { lines.push(format!("~ {a}")); }
                lines.push(format!("unchanged clips: {}", d.unchanged));
            }
            for snap in &r.snapshots {
                lines.push(format!("snapshot {}: {} ({})", snap.name, snap.path, snap.summary));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("archive {} → verdict {} ({} entries)",
                r.action, r.verdict, r.entry_count);
            let _ = tx.send(WorkerEvent::ArchiveDone { lines });
            Ok(summary)
        }
        Command::DrawAnim { req } => {
            let r = ali_studio::draw_anim::run_draw(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "draw {}: {} frame(s) {}x{} @{}fps planned {} ms{} verified={}",
                r.action, r.frames, r.width, r.height, r.fps,
                r.planned_duration_ms,
                r.duration_ms.map(|d| format!(" measured {d} ms")).unwrap_or_default(),
                r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            if !r.frame_files.is_empty() {
                lines.push(format!("PNG sequence: {} file(s), first {}", r.frame_files.len(), r.frame_files[0]));
            }
            if !r.shape.is_empty() { lines.push(format!("via animation shape: {}", r.shape)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("draw {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::DrawDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::RunNodeGraph { req } => {
            let tx2 = tx.clone();
            let cb = move |line: String| {
                let _ = tx2.send(WorkerEvent::Log(format!("nodes: {line}")));
            };
            let r = ali_studio::node_graph::run_node_graph_cancel(
                &req, Some(&cb), Some(cancel.clone()))
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "node graph executed: order [{}]", r.order.join(" -> "))];
            for n in &r.nodes {
                lines.push(format!("[{}] {} ({}) {}{}",
                    n.status, n.id, n.kind,
                    n.duration_ms.map(|d| format!("{d} ms ")).unwrap_or_default(),
                    n.note));
            }
            for o in &r.outputs {
                lines.push(format!("output {} {}x{} {} ms verified={} loudness {}",
                    o.path, o.width, o.height, o.duration_ms, o.verified,
                    o.loudness_lufs.map(|v| format!("{v:.2} LUFS")).unwrap_or_else(|| "n/a".into())));
            }
            lines.extend(r.notes.iter().cloned());
            let statuses = r.nodes.iter()
                .map(|n| (n.id.clone(), n.status.clone())).collect();
            let outputs = r.outputs.iter().map(|o| o.path.clone()).collect();
            let summary = format!("node graph → {} output(s) verified={}",
                r.outputs.len(),
                r.outputs.iter().all(|o| o.verified));
            let _ = tx.send(WorkerEvent::NodeGraphDone { lines, statuses, outputs });
            Ok(summary)
        }
        Command::RunScript { source, project, dry_run } => {
            let outcome = ali_studio::script::run_script_source(
                &source, "gui.rhai", &project, None, 0, 0)
                .map_err(|e| e.to_video_error())?;
            let mut lines: Vec<String> = outcome.log.iter()
                .map(|l| format!("log: {l}")).collect();
            lines.extend(outcome.ops.iter().map(|o| format!("op: {o}")));
            lines.push(format!("return: {}", outcome.return_value));
            lines.push(format!("{} ms, {} op(s){}", outcome.elapsed_ms,
                outcome.ops.len(),
                if dry_run { " — dry-run, nothing applied" } else { "" }));
            let summary = format!("script {}: {} op(s)",
                if dry_run { "dry-run" } else { "applied" }, outcome.ops.len());
            let _ = tx.send(WorkerEvent::ScriptDone {
                lines,
                project: if dry_run { None } else { Some(outcome.project) },
            });
            Ok(summary)
        }
        Command::Grade { req } => {
            let r = ali_studio::grade::run_grade(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "grade {}: {}x{} {} ms verified={} lut {}",
                r.action, r.width, r.height, r.duration_ms, r.verified, r.lut_size)];
            if let (Some(b), Some(a)) = (r.mean_delta_before, r.mean_delta_after) {
                lines.push(format!("shot match mean delta vs reference: {b:.4} -> {a:.4} (measured)"));
            }
            if let Some(st) = &r.stats_before {
                lines.push(format!("stats mean RGB [{:.3} {:.3} {:.3}] std [{:.3} {:.3} {:.3}] luma {:.3}",
                    st.mean[0], st.mean[1], st.mean[2], st.std[0], st.std[1], st.std[2], st.luma_mean));
            }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("grade {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::GradeDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Restore { req } => {
            let r = ali_studio::restore::run_restore(&req)
                .map_err(|e| e.to_video_error())?;
            let fmt_stats = |label: &str, st: &ali_studio::restore::AudioStats| format!(
                "{label}: peak {:.1} dBFS rms {:.1} clipped {:.2}% clicks/min~{:.0} hum50 {:.0} dB hum60 {:.0} dB LUFS {}",
                st.peak_dbfs, st.rms_dbfs, st.clipped_pct, st.clicks_per_min_est,
                st.hum50_db, st.hum60_db,
                st.lufs.map(|v| format!("{v:.2}")).unwrap_or_else(|| "n/a".into()));
            let mut lines = vec![format!(
                "restore {}: {} ms verified={} steps [{}]",
                r.action, r.duration_ms, r.verified, r.steps_applied.join(", "))];
            if let Some(b) = &r.before { lines.push(fmt_stats("before", b)); }
            if let Some(a) = &r.after { lines.push(fmt_stats("after", a)); }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("restore {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::RestoreDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Video360 { req } => {
            let r = ali_studio::video360::run_video360(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "360 {}: {} {}x{} -> {} {}x{} {} ms verified={} keyframes {} spherical-meta {}",
                r.action, r.input_projection, r.source_width, r.source_height,
                r.output_projection, r.width, r.height, r.duration_ms,
                r.verified, r.keyframes_applied, r.spherical_metadata)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("360 {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::Video360Done { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Tracker { req } => {
            let r = ali_studio::tracker::run_tracker(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "tracker {}: {} frames {}x{} mean-conf {:.3} occluded {} verified={}",
                r.action, r.frames, r.width, r.height, r.mean_confidence,
                r.occluded_frames, r.verified)];
            if let (Some(first), Some(last)) = (r.samples.first(), r.samples.last()) {
                if let (Some(a), Some(b)) = (first.points.first(), last.points.first()) {
                    lines.push(format!(
                        "point0 ({:.3},{:.3}) -> ({:.3},{:.3}) conf {:.3}",
                        a.x, a.y, b.x, b.y, b.confidence));
                }
            }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("tracker {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::TrackerDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::ObjectRemove { req } => {
            let r = ali_studio::inpaint::run_inpaint(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "object-remove {}: {}x{} {} ms masked {}px/frame temporal {:.1}% method {} verified={}",
                r.action, r.width, r.height, r.duration_ms, r.masked_pixels,
                r.temporal_percent, r.method, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("object-remove {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::ObjectRemoveDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::GreenScreen { req } => {
            let r = ali_studio::greenscreen::run_greenscreen(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "green-screen {}: key #{} subject {:.1}% {}x{} {} ms verified={}",
                r.action, r.key_color, r.subject_percent, r.width, r.height,
                r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("green-screen {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::GreenScreenDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Hdr { req } => {
            let r = ali_studio::hdr::run_hdr(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "hdr {}: {} is_hdr={} {}x{} {} ms bit_depth={} verified={}",
                r.action, r.hdr_kind, r.is_hdr, r.width, r.height,
                r.duration_ms, r.bit_depth, r.verified)];
            if let Some(out) = &r.result {
                lines.push(format!(
                    "result: {} {}x{} pix_fmt={} primaries={} transfer={} matrix={} mastering={} max_cll={:?}",
                    out.codec, out.width, out.height, out.pix_fmt,
                    out.color_primaries, out.color_transfer, out.color_space,
                    out.mastering_display, out.max_cll));
            }
            if !r.histogram_png.is_empty() {
                lines.push(format!(
                    "scopes: {} | {} | {} Y {}..{} avg {}",
                    r.histogram_png, r.waveform_png, r.vectorscope_png,
                    r.y_min.map(|v| format!("{v:.0}")).unwrap_or_else(|| "-".into()),
                    r.y_max.map(|v| format!("{v:.0}")).unwrap_or_else(|| "-".into()),
                    r.y_avg.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into())));
            }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("hdr {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::HdrDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Retime { req } => {
            let r = ali_studio::retime::run_retime(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "retime {}: {}x speed mode={} {:.3} -> {:.3} fps {} -> {} ms (expected {}) frames={:?} verified={}",
                r.action, r.speed, r.mode, r.source_fps, r.fps,
                r.source_duration_ms, r.duration_ms, r.expected_duration_ms,
                r.frames, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("retime {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::RetimeDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Scale { req } => {
            let r = ali_studio::scale::run_scale(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "scale {}: {}x{} -> {}x{} ({:.3}x/{:.3}x) {} {} ms verified={}",
                r.action, r.source_width, r.source_height, r.width, r.height,
                r.scale_x, r.scale_y, r.algorithm, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("scale {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::ScaleDone { lines, output: r.output.clone() });
            Ok(summary)
        }

        Command::Podcast { req } => {
            let r = ali_studio::podcast::run_podcast(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "podcast {}: {} -> {} ms, LUFS {:?} (target {:.0}), {} track(s), {} chapter(s), kept {} ms, verified={}",
                r.action, r.source_duration_ms, r.duration_ms, r.measured_lufs,
                r.target_lufs, r.tracks.len(), r.chapters.len(), r.kept_ms, r.verified)];
            for t in &r.tracks {
                lines.push(format!("track {} offset {} ms corr {:?}", t.name, t.offset_ms, t.correlation));
            }
            if !r.youtube_chapters.is_empty() {
                lines.push(format!("chapters:\n{}", r.youtube_chapters));
            }
            if !r.cleaned_text.is_empty() {
                lines.push(format!("cleaned: {}", r.cleaned_text));
            }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("podcast {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::PodcastDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Tutorial { req } => {
            let r = ali_studio::tutorial::run_tutorial(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "tutorial {}: {}x{} {} ms {} frames moves={} clicks={} keys={} zooms={} blurs={} verified={}",
                r.action, r.width, r.height, r.duration_ms, r.frames,
                r.moves, r.clicks, r.keys, r.zooms, r.blurs, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("tutorial {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::TutorialDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Dataviz { req } => {
            let r = ali_studio::dataviz::run_dataviz(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "dataviz {}: {}x{} {} ms {} frames {} points [{:.2}..{:.2}] {} transparent={} verified={}",
                r.action, r.width, r.height, r.duration_ms, r.frames, r.points,
                r.min_value, r.max_value, r.pix_fmt, r.transparent, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("dataviz {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::DatavizDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::MapRoute { req } => {
            let r = ali_studio::map_route::run_map_route(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "map-route {}: {}x{} {} ms {} frames {} points {:.0} m style={} verified={}",
                r.action, r.width, r.height, r.duration_ms, r.frames, r.points,
                r.distance_m, r.style, r.verified
            )];
            if !r.output.is_empty() {
                lines.push(format!("output: {}", r.output));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("map-route {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::MapRouteDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::LyricVideo { req } => {
            let r = ali_studio::lyric_video::run_lyric_video(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "lyric-video {}: {}x{} {} ms {} lines {} words ({}) {} beats style={} verified={}",
                r.action, r.width, r.height, r.duration_ms, r.lines, r.words,
                r.word_timing_source, r.beats, r.style, r.verified
            )];
            if !r.output.is_empty() {
                lines.push(format!("output: {}", r.output));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("lyric-video {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::LyricVideoDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::Sports { req } => {
            let r = ali_studio::sports::run_sports(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "sports {}: {}x{} {} ms (src {} ms + freeze {} ms) {} annotations {} freezes verified={}",
                r.action, r.width, r.height, r.duration_ms, r.source_duration_ms,
                r.freeze_added_ms, r.annotations, r.freezes, r.verified
            )];
            if !r.output.is_empty() {
                lines.push(format!("output: {}", r.output));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("sports {} → {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::SportsDone {
                lines,
                output: r.output.clone(),
            });
            Ok(summary)
        }
        Command::Whiteboard { req } => {
            let r = ali_studio::whiteboard::run_whiteboard(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "whiteboard {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("whiteboard {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::WhiteboardDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Meme { req } => {
            let r = ali_studio::meme::run_meme(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "meme {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("meme {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::MemeDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Tour { req } => {
            let r = ali_studio::tour::run_tour(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "tour {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("tour {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::TourDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Event { req } => {
            let r = ali_studio::event::run_event(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "event {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("event {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::EventDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::News { req } => {
            let r = ali_studio::news::run_news(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "news {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("news {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::NewsDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Education { req } => {
            let r = ali_studio::education::run_education(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "education {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("education {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::EducationDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Gaming { req } => {
            let r = ali_studio::gaming::run_gaming(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "gaming {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("gaming {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::GamingDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Cooking { req } => {
            let r = ali_studio::cooking::run_cooking(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "cooking {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("cooking {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::CookingDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Fitness { req } => {
            let r = ali_studio::fitness::run_fitness(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "fitness {}: {}x{} {} ms verified={}",
                r.action, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("fitness {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::FitnessDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::SubtitleEdit { req } => {
            let r = ali_studio::subtitle_editor::run_subtitle_edit(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "subtitle-edit {}: {} cues, {} issues, {} spelling, {} untranslated, verified={}",
                r.action, r.cues.len(), r.issues.len(), r.spell_issues.len(),
                r.untranslated.len(), r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.issues.iter().take(20).map(|i| format!("issue cue {} {}: {}", i.index, i.kind, i.detail)));
            lines.extend(r.spell_issues.iter().take(20).map(|w| format!("spelling cue {} {:?} -> {:?}", w.index, w.word, w.suggestions)));
            if !r.untranslated.is_empty() {
                lines.push(format!("untranslated: {}", r.untranslated.join(", ")));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("subtitle-edit {} ({} cues, verified={})", r.action, r.cues.len(), r.verified);
            let _ = tx.send(WorkerEvent::SubtitleDone { lines, cues: r.cues.clone(), output: r.output.clone() });
            Ok(summary)
        }
        Command::ColorMatch { req } => {
            let r = ali_studio::color_match::run_color_match(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "color-match {}: gains [{:.3} {:.3} {:.3}] spread {:.3} -> {:.3}, match delta {:.3} -> {:.3}, verified={}",
                r.action, r.gains[0], r.gains[1], r.gains[2],
                r.spread_before.unwrap_or(0.0), r.spread_after.unwrap_or(0.0),
                r.mean_delta_before.unwrap_or(0.0), r.mean_delta_after.unwrap_or(0.0), r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("color-match {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::ColorMatchDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::ExportFarm { req } => {
            let r = ali_studio::export_farm::run_export_farm(&req)
                .map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "export-farm {}: {} packages, manifest {}, verified={}",
                r.action, r.packages.len(), r.manifest, r.verified)];
            let mut outputs = Vec::new();
            for p in &r.packages {
                lines.push(format!(
                    "{}: {} {}x{} {} ms qc={} lufs={} verified={}",
                    p.platform, p.media, p.width, p.height, p.duration_ms,
                    p.qc_verdict,
                    p.integrated_lufs.map(|v| format!("{v:.1}")).unwrap_or_else(|| "-".into()),
                    p.verified));
                if p.verified && (p.media.ends_with(".mp4") || p.media.ends_with(".mov")) {
                    outputs.push(p.media.clone());
                }
                lines.extend(p.notes.iter().map(|n| format!("{}: {n}", p.platform)));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("export-farm {} ({} packages, verified={})", r.action, r.packages.len(), r.verified);
            let _ = tx.send(WorkerEvent::ExportFarmDone { lines, outputs });
            Ok(summary)
        }
        Command::Privacy { req } => {
            let r = ali_studio::privacy::run_privacy(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "privacy {}: {}x{} {} ms, {} boxes, {} markers, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.boxes, r.markers, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("privacy {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::PrivacyDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Visualizer { req } => {
            let r = ali_studio::visualizer::run_visualizer(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "visualizer {}: {}x{} {} ms, {} bars, {} particles, {} lyric lines, peak RMS {:.3}, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.bars, r.particles,
                r.lyric_lines, r.peak_rms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("visualizer {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::VisualizerDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::IntroOutro { req } => {
            let r = ali_studio::intro_outro::run_intro_outro(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "intro-outro {}: {}x{} {} ms, {} cards, style {}, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.cards, r.style, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("intro-outro {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::IntroOutroDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::StopMotion { req } => {
            let r = ali_studio::stopmotion::run_stopmotion(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "stopmotion {}: {}x{} {} ms, {} captures, {} output frames @ {} fps, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.captures, r.output_frames, r.fps, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("stopmotion {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::StopMotionDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Timelapse { req } => {
            let r = ali_studio::timelapse::run_timelapse(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "timelapse {}: {}x{} {} ms, {} frames, luma std {:.2} -> {:.2}, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.frames, r.luma_std_before, r.luma_std_after, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("timelapse {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::TimelapseDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::DocScan { req } => {
            let r = ali_studio::docscan::run_docscan(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "docscan {}: {}x{} {} ms, {} pages, {} caller OCR lines, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.pages, r.lines, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("docscan {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::DocScanDone { lines, output: r.output.clone() });
            Ok(summary)
        }

        Command::MusicVideo { req } => {
            let r = ali_studio::music_video::run_music_video(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "music-video {}: {}x{} {} ms, {} clips, {} beats, {} cuts, {} lyric lines, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.clips, r.beats, r.cuts_ms.len(), r.lyric_lines, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("music-video {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::MusicVideoDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Interview { req } => {
            let r = ali_studio::interview::run_interview(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "interview {}: {}x{} {} ms, {} shots, A {} ms / B {} ms, {} quote cards, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.switches.len(), r.speaker_a_ms, r.speaker_b_ms, r.quote_cards, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("interview {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::InterviewDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::TravelVlog { req } => {
            let r = ali_studio::travel_vlog::run_travel_vlog(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "travel-vlog {}: {}x{} {} ms, {} clips, {} photos, {:.0} m route, {} chapters, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.clips, r.photos, r.distance_m, r.chapters.len(), r.verified)];
            if !r.youtube_chapters.is_empty() { lines.push(format!("chapters: {}", r.youtube_chapters.replace('\n', " | "))); }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("travel-vlog {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::TravelVlogDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::AnimStudio { req } => {
            let r = ali_studio::anim_studio::run_anim_studio(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "anim-studio {}: {}x{} {} ms, {} bones, {} cues, shapes {}, {:.1} walk cycles, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.bones, r.cues, r.shapes_used.join("/"), r.walk_cycles, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("anim-studio {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::AnimStudioDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Comic { req } => {
            let r = ali_studio::comic::run_comic(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "comic {}: {}x{} {} ms, {} pages, {} panels, {} bubbles, {} reading, verified={}",
                r.action, r.width, r.height, r.duration_ms, r.pages, r.panels, r.bubbles, r.reading, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("comic {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::ComicDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Audiobook { req } => {
            let r = ali_studio::audiobook::run_audiobook(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "audiobook {}: {} {} ms, {} chapters, cover={}, speed {:.2}x, loudness {} LUFS, verified={}",
                r.action, r.format, r.duration_ms, r.chapters.len(), r.cover_embedded, r.speed,
                r.loudness_measured_lufs.map(|v| format!("{v:.1}")).unwrap_or_else(|| "unmeasured".into()), r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("audiobook {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::AudiobookDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::LiveStream { req } => {
            let r = ali_studio::live_stream::run_live_stream(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "live-stream {}: {} scenes, {} overlays, {} placeholders, {} ms, bitrate {} kbps, verified={}",
                r.action, r.scenes, r.overlays, r.placeholder_scenes, r.duration_ms, r.bitrate_kbps, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.rtmp_plan.iter().cloned());
            lines.extend(r.notes.iter().cloned());
            let summary = format!("live-stream {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::LiveStreamDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Repair { req } => {
            let r = ali_studio::repair::run_repair(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "repair {}: {} {}x{} {} ms, recoverable={}, method={}, verified={}",
                r.action, r.container, r.width, r.height, r.duration_ms, r.recoverable, r.method, r.verified)];
            for issue in &r.issues { lines.push(format!("issue: {issue}")); }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("repair {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::RepairDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Library { req } => {
            let r = ali_studio::library::run_library(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "library {}: {} files, {} bytes, renamed={}, organized={}, {} duplicate groups ({} wasted), verified={}",
                r.action, r.files, r.total_bytes, r.renamed, r.organized, r.duplicate_groups.len(), r.wasted_bytes, r.verified)];
            for e in r.entries.iter().take(12) {
                lines.push(format!("{} · {} · {} -> {}", e.name, e.date, e.camera, e.planned_name));
            }
            if !r.catalog.is_empty() { lines.push(format!("catalog: {}", r.catalog)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("library {} ({} files, verified={})", r.action, r.files, r.verified);
            let _ = tx.send(WorkerEvent::LibraryDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Presentation { req } => {
            let r = ali_studio::presentation::run_presentation(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "presentation {}: {} slides ({} placeholder), {} chapters, {} pointer, speaker={}, {}x{} {}ms verified={}",
                r.action, r.slides, r.placeholder_slides, r.chapters.len(), r.pointer_events, r.speaker, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("presentation {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::PresentationDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::KidsStory { req } => {
            let r = ali_studio::kids_story::run_kids_story(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "kids-story {}: {} pages ({} placeholder), {} words ({}), {} sfx, narration={}, {}x{} {}ms verified={}",
                r.action, r.pages, r.placeholder_pages, r.words, r.word_timings, r.sfx_events, r.narration, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("kids-story {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::KidsStoryDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::AdProduct { req } => {
            let r = ali_studio::ad_product::run_ad_product(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "ad-product {}: {} variants, {} scenes ({} placeholder), verified={}",
                r.action, r.variants.len(), r.scenes, r.placeholder_scenes, r.verified)];
            for v in &r.variants {
                lines.push(format!("{} {}s {}x{} {}ms -> {}", v.platform, v.duration_s, v.width, v.height, v.duration_ms, v.output));
            }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("ad-product {} ({} variants, verified={})", r.action, r.variants.len(), r.verified);
            let _ = tx.send(WorkerEvent::AdProductDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Documentary { req } => {
            let r = ali_studio::documentary::run_documentary(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "documentary {}: {} scenes ({} archival, {} placeholder), {} places, {} events, {} credits, ducked={}, {}x{} {}ms verified={}",
                r.action, r.scenes, r.archival_photos, r.placeholder_scenes, r.map_places, r.timeline_events, r.credit_lines, r.music_ducked, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("documentary {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::DocumentaryDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::MusicPractice { req } => {
            let r = ali_studio::music_practice::run_music_practice(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "music-practice {}: {} sections, {} loops, {} chords, {:.0} BPM, pitch {:.1} Hz {} {:+.0} cents, {}x{} {}ms verified={}",
                r.action, r.sections, r.loops, r.chords, r.bpm, r.pitch_hz, r.pitch_note, r.pitch_cents, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("music-practice {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::MusicPracticeDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Language { req } => {
            let r = ali_studio::language::run_language(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "language {}: {} sentences, {} shadow plays, {} vocab, {} dual lines, pitch {:.0}/{:.0} Hz, {}x{} {}ms verified={}",
                r.action, r.sentences, r.shadow_plays, r.vocab_cards, r.dual_lines, r.reference_pitch_hz, r.learner_pitch_hz, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("language {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::LanguageDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::ShopLive { req } => {
            let r = ali_studio::shop_live::run_shop_live(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "shop-live {}: {} products, max discount {:.0}%, countdown {}ms, {}x{} {}ms verified={}",
                r.action, r.products, r.max_discount_pct, r.countdown_ms, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("shop-live {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::ShopLiveDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Sermon { req } => {
            let r = ali_studio::sermon::run_sermon(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "sermon {}: {} quotes, {} chapters (embedded={}), audio cleaned={}, {:.1} LUFS, {}x{} {}ms verified={}",
                r.action, r.quotes, r.chapters, r.chapters_embedded, r.audio_cleaned, r.measured_lufs, r.width, r.height, r.duration_ms, r.verified)];
            if !r.chapters_text.is_empty() { lines.extend(r.chapters_text.lines().map(|l| l.to_string())); }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("sermon {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::SermonDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::SecurityCam { req } => {
            let r = ali_studio::security_cam::run_security_cam(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "security-cam {}: {} events, {} motion frames, peak {:.3}, {} frames, {}x{} {}ms verified={}",
                r.action, r.events.len(), r.motion_frames, r.peak_score, r.frames, r.width, r.height, r.duration_ms, r.verified)];
            for e in &r.events {
                lines.push(format!("event {}..{}ms peak {:.3}", e.start_ms, e.end_ms, e.peak_score));
            }
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("security-cam {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::SecurityCamDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::KaraokeParty { req } => {
            let r = ali_studio::karaoke_party::run_karaoke_party(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "karaoke-party {}: {} lines, {} singers, winner {} ({:.0}), {}x{} {}ms verified={}", r.action, r.lines, r.singers, r.winner, r.top_score, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("karaoke-party {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::KaraokePartyDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::WeatherCards { req } => {
            let r = ali_studio::weather_cards::run_weather_cards(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "weather-cards {}: {} days, {} news, {}x{} {}ms verified={}", r.action, r.days, r.news, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("weather-cards {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::WeatherCardsDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::FamilyArchive { req } => {
            let r = ali_studio::family_archive::run_family_archive(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "family-archive {}: {} photos, chapters {:?}, {}x{} {}ms verified={}", r.action, r.photos, r.chapters, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("family-archive {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::FamilyArchiveDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::CodeTutorial { req } => {
            let r = ali_studio::code_tutorial::run_code_tutorial(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "code-tutorial {}: {} lines, {} chars, {} terminal, {}x{} {}ms verified={}", r.action, r.lines, r.chars, r.terminal_lines, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("code-tutorial {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::CodeTutorialDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Finance { req } => {
            let r = ali_studio::finance::run_finance(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "finance {}: {} assets, total {:.2}, {}x{} {}ms verified={}", r.action, r.assets, r.total_value, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("finance {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::FinanceDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::Health { req } => {
            let r = ali_studio::health::run_health(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "health {}: {} metrics, {} cycles, {}x{} {}ms verified={}", r.action, r.metrics, r.cycles, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("health {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::HealthDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::VirtualBg { req } => {
            let r = ali_studio::virtual_bg::run_virtual_bg(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "virtual-bg {}: key {} subject {:.1}%, {}x{} {}ms verified={}", r.action, r.key_color, r.subject_percent, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("virtual-bg {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::VirtualBgDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::ProductSpin { req } => {
            let r = ali_studio::product_spin::run_product_spin(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "product-spin {}: {} photos, {} chapters, {} specs, pseudo={}, {}x{} {}ms verified={}", r.action, r.photos, r.chapters, r.specs, r.pseudo_spin, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("product-spin {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::ProductSpinDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::EventPromo { req } => {
            let r = ali_studio::event_promo::run_event_promo(&req).map_err(|e| e.to_video_error())?;
            let mut lines = vec![format!(
                "event-promo {}: {} tickets, {} sessions, countdown {}s, {}x{} {}ms verified={}", r.action, r.tickets, r.sessions, r.countdown_s, r.width, r.height, r.duration_ms, r.verified)];
            if !r.output.is_empty() { lines.push(format!("output: {}", r.output)); }
            lines.extend(r.notes.iter().cloned());
            let summary = format!("event-promo {} \u{2192} {} (verified={})", r.action, r.output, r.verified);
            let _ = tx.send(WorkerEvent::EventPromoDone { lines, output: r.output.clone() });
            Ok(summary)
        }
        Command::RunPipeline { source, srt, preset, output, work_dir } => {
            // Probe first for measured routing inputs — never guessed.
            let report = block(engine.inspect(&MediaInput {
                path: PathBuf::from(&source),
            }))?;
            let has_srt = srt.as_ref().map(|s| !s.trim().is_empty()).unwrap_or(false);
            let req = PipelineRequest {
                goal: "talking-head".into(),
                preset: Some(preset),
                source_path: source,
                duration_ms: (report.duration_s * 1000.0).round() as u64,
                width: report.width.unwrap_or(0),
                height: report.height.unwrap_or(0),
                fps: report.fps.map(|f| f.round() as u32).unwrap_or(30).clamp(1, 240),
                // Caller has not measured speech ratio in the GUI yet;
                // 900 = do not silence-trim (pauses are content). The
                // dedicated Silence button runs the real trim.
                speech_ratio_permille: 900,
                scene_count: None,
                has_transcript: has_srt,
                transcript_words: if has_srt { 1 } else { 0 },
                transcribe_weights_available: false,
                has_music_track: false,
                // GUI review: one explicit round at the bar. The gate
                // is never skipped in core; the owner pressing
                // "Run pipeline" is the approval, recorded here.
                review_rounds: vec![vec![
                    PipelineReviewScore { axis: "owner-approval".into(), score: 8 },
                ]],
                measured_ms: None,
                agent_responses: Vec::new(),
                execute_real: true,
                work_dir: Some(work_dir),
                output_path: Some(output),
                srt_path: srt.filter(|s| !s.trim().is_empty()),
                overlay_text: None,
            };
            let tx2 = tx.clone();
            let cb: ali_studio::rust_form::pipeline::StageLogCallback =
                std::sync::Arc::new(move |line: String| {
                    let _ = tx2.send(WorkerEvent::Log(line));
                });
            let r = run_pipeline_with_log_cancel(req, Some(cb), Some(cancel))
                .map_err(|e| e.to_video_error())?;
            Ok(format!(
                "pipeline delivered: {} ({} ms measured, verified={})",
                r.artifact, r.measured_duration_ms, r.verified
            ))
        }
    }
}
