//! Shape catalog + JSON dispatch (round 4, 2026-12-14).
//!
//! One authoritative list of the 82 Rust-form shapes for the GUI
//! shape browser (and any other caller): CLI/MCP name, module,
//! whether `execute_real` can honestly render caller media, and
//! the named blocker when it cannot. `run_shape` deserialises a
//! spec JSON into the shape's request, runs it, and serialises
//! the result — the same request JSON the CLI/MCP accept.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// One catalog entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ShapeInfo {
    /// CLI / MCP tool name (without the `ali-studio/` prefix).
    pub name: &'static str,
    /// `rust_form` module name.
    pub module: &'static str,
    /// True when opt-in `execute_real` renders caller media for
    /// real (or the shape inherently renders). False = plan-only.
    pub real_capable: bool,
    /// Named blocker for plan-only shapes; `None` when real.
    pub blocker: Option<&'static str>,
}

/// All 82 shapes, in MCP tool order (openvideogen last: CLI-only).
pub const SHAPE_CATALOG: &[ShapeInfo] = &[
    ShapeInfo { name: "shorts", module: "shorts", real_capable: true, blocker: None },
    ShapeInfo { name: "transcript-edit", module: "transcript_edit", real_capable: true, blocker: None },
    ShapeInfo { name: "talking-head", module: "talking_head", real_capable: true, blocker: None },
    ShapeInfo { name: "take-one", module: "take_one", real_capable: true, blocker: None },
    ShapeInfo { name: "herk-edit", module: "herk_edit", real_capable: true, blocker: None },
    ShapeInfo { name: "motion-skills", module: "motion_skills", real_capable: true, blocker: None },
    ShapeInfo { name: "promo-film", module: "promo_film", real_capable: true, blocker: None },
    ShapeInfo { name: "resolve-adapter", module: "resolve_adapter", real_capable: false, blocker: Some("DaVinci Resolve is an external app, not installed and never called; adapter routes only") },
    ShapeInfo { name: "uncut-edit", module: "uncut", real_capable: true, blocker: None },
    ShapeInfo { name: "declarative-edit", module: "declarative_edit", real_capable: true, blocker: None },
    ShapeInfo { name: "motion-plan", module: "motion_design", real_capable: true, blocker: None },
    ShapeInfo { name: "yap-studio", module: "yap", real_capable: true, blocker: None },
    ShapeInfo { name: "transcribe-cpp", module: "whisper_cpp", real_capable: false, blocker: Some("transcription needs whisper.cpp binary + model weights (none downloaded; owner decision pending)") },
    ShapeInfo { name: "vawe-render", module: "vawe", real_capable: true, blocker: None },
    ShapeInfo { name: "frame-motion", module: "frame_motion", real_capable: true, blocker: None },
    ShapeInfo { name: "remotion-render", module: "remotion", real_capable: false, blocker: Some("Remotion Lane B is licence-gated (source-available); render never executed here") },
    ShapeInfo { name: "thumbnail", module: "thumbforge", real_capable: true, blocker: None },
    ShapeInfo { name: "explainer-canvas", module: "motion_canvas", real_capable: true, blocker: None },
    ShapeInfo { name: "vedit-edit", module: "vedit", real_capable: true, blocker: None },
    ShapeInfo { name: "ripclips", module: "ripclips", real_capable: true, blocker: None },
    ShapeInfo { name: "explainroo", module: "explainroo", real_capable: true, blocker: None },
    ShapeInfo { name: "makemyclip", module: "makemyclip", real_capable: true, blocker: None },
    ShapeInfo { name: "rank-clips", module: "autoclip", real_capable: true, blocker: None },
    ShapeInfo { name: "html-anim", module: "html_animation", real_capable: true, blocker: None },
    ShapeInfo { name: "transcribe-fast", module: "faster_whisper", real_capable: false, blocker: Some("transcription needs faster-whisper model weights (none downloaded; owner decision pending)") },
    ShapeInfo { name: "montage", module: "openmontage", real_capable: true, blocker: None },
    ShapeInfo { name: "openmotion", module: "openmotion", real_capable: true, blocker: None },
    ShapeInfo { name: "chatcut", module: "openchatcut", real_capable: true, blocker: None },
    ShapeInfo { name: "motlab", module: "motlab", real_capable: true, blocker: None },
    ShapeInfo { name: "hypit-clone", module: "hypit", real_capable: true, blocker: None },
    ShapeInfo { name: "baocut", module: "baocut", real_capable: true, blocker: None },
    ShapeInfo { name: "kinetograph", module: "kinetograph", real_capable: true, blocker: None },
    ShapeInfo { name: "storyline", module: "firered", real_capable: true, blocker: None },
    ShapeInfo { name: "pireel", module: "pireel", real_capable: true, blocker: None },
    ShapeInfo { name: "gsap-timeline", module: "gsap", real_capable: true, blocker: None },
    ShapeInfo { name: "opentake", module: "opentake", real_capable: true, blocker: None },
    ShapeInfo { name: "lossless-cut", module: "lossless_cut", real_capable: true, blocker: None },
    ShapeInfo { name: "oxframe", module: "oxframe", real_capable: true, blocker: None },
    ShapeInfo { name: "concat-project", module: "concat", real_capable: true, blocker: None },
    ShapeInfo { name: "picasso-suite", module: "picasso", real_capable: true, blocker: None },
    ShapeInfo { name: "autosubs", module: "autosubs", real_capable: true, blocker: None },
    ShapeInfo { name: "lottie-author", module: "lottie_author", real_capable: true, blocker: None },
    ShapeInfo { name: "stickman", module: "stickman", real_capable: true, blocker: None },
    ShapeInfo { name: "musetalk", module: "musetalk", real_capable: false, blocker: Some("lip-sync inference needs model weights + consent gate; inference refused") },
    ShapeInfo { name: "eyes-index", module: "eyes", real_capable: false, blocker: Some("analysis/index output only; transcribe/OCR need weights (none downloaded)") },
    ShapeInfo { name: "whisperx", module: "whisperx", real_capable: false, blocker: Some("transcription/alignment needs WhisperX weights (none downloaded; fa word timing unproven)") },
    ShapeInfo { name: "hyperframes", module: "hyperframes", real_capable: true, blocker: None },
    ShapeInfo { name: "shotcut", module: "shotcut", real_capable: true, blocker: None },
    ShapeInfo { name: "kdenlive", module: "kdenlive", real_capable: true, blocker: None },
    ShapeInfo { name: "olive", module: "olive", real_capable: true, blocker: None },
    ShapeInfo { name: "natron", module: "natron", real_capable: true, blocker: None },
    ShapeInfo { name: "blender-vse", module: "blender_vse", real_capable: true, blocker: None },
    ShapeInfo { name: "obs", module: "obs", real_capable: true, blocker: None },
    ShapeInfo { name: "openshot", module: "openshot", real_capable: true, blocker: None },
    ShapeInfo { name: "flowblade", module: "flowblade", real_capable: true, blocker: None },
    ShapeInfo { name: "pitivi", module: "pitivi", real_capable: true, blocker: None },
    ShapeInfo { name: "motion", module: "motion", real_capable: true, blocker: None },
    ShapeInfo { name: "lottie-render", module: "lottie_player", real_capable: true, blocker: None },
    ShapeInfo { name: "threejs", module: "threejs", real_capable: true, blocker: None },
    ShapeInfo { name: "manim", module: "manim", real_capable: true, blocker: None },
    ShapeInfo { name: "animejs", module: "animejs", real_capable: true, blocker: None },
    ShapeInfo { name: "rive", module: "rive", real_capable: true, blocker: None },
    ShapeInfo { name: "kokoro-tts", module: "kokoro", real_capable: false, blocker: Some("TTS synthesis needs Kokoro weights (none downloaded; owner decision pending)") },
    ShapeInfo { name: "diffusion-editor", module: "diffusion_editor", real_capable: true, blocker: None },
    ShapeInfo { name: "opencut", module: "opencut", real_capable: true, blocker: None },
    ShapeInfo { name: "vsdc", module: "vsdc", real_capable: true, blocker: None },
    ShapeInfo { name: "davinci-resolve", module: "davinci_resolve", real_capable: true, blocker: None },
    ShapeInfo { name: "avid", module: "avid", real_capable: true, blocker: None },
    ShapeInfo { name: "grease-pencil", module: "grease_pencil", real_capable: true, blocker: None },
    ShapeInfo { name: "krita-animation", module: "krita_animation", real_capable: true, blocker: None },
    ShapeInfo { name: "opentoonz", module: "opentoonz", real_capable: true, blocker: None },
    ShapeInfo { name: "synfig", module: "synfig", real_capable: true, blocker: None },
    ShapeInfo { name: "pencil2d", module: "pencil2d", real_capable: true, blocker: None },
    ShapeInfo { name: "tupitube", module: "tupitube", real_capable: true, blocker: None },
    ShapeInfo { name: "wick", module: "wick", real_capable: true, blocker: None },
    ShapeInfo { name: "enve", module: "enve", real_capable: true, blocker: None },
    ShapeInfo { name: "glaxnimate", module: "glaxnimate", real_capable: true, blocker: None },
    ShapeInfo { name: "tahoma2d", module: "tahoma2d", real_capable: true, blocker: None },
    ShapeInfo { name: "aseprite", module: "aseprite", real_capable: true, blocker: None },
    ShapeInfo { name: "piskel", module: "piskel", real_capable: true, blocker: None },
    ShapeInfo { name: "libresprite", module: "libresprite", real_capable: true, blocker: None },
    ShapeInfo { name: "openvideogen", module: "openvideogen", real_capable: false, blocker: Some("video generation out of scope; generation weights not downloaded") },
];

/// Look up one shape by CLI/MCP name.
pub fn shape_info(name: &str) -> Option<&'static ShapeInfo> {
    SHAPE_CATALOG.iter().find(|s| s.name == name)
}

fn spec<T: serde::de::DeserializeOwned>(name: &str, value: serde_json::Value) -> Result<T> {
    serde_json::from_value(value)
        .map_err(|e| DriverError::Input(format!("{name}: bad spec JSON: {e}")))
}

fn done<T: serde::Serialize>(name: &str, value: T) -> Result<serde_json::Value> {
    serde_json::to_value(value)
        .map_err(|e| DriverError::Input(format!("{name}: cannot serialise result: {e}")))
}

/// Run one shape from its spec JSON (the CLI/MCP request shape).
/// Unknown names refuse `unsupported`; bad specs refuse `input`;
/// shape refusals keep their own kind. Nothing is faked.
pub fn run_shape(name: &str, spec_json: serde_json::Value) -> Result<serde_json::Value> {
    match name {
        "shorts" => done(name, super::shorts::run_shorts(spec::<super::shorts::ShortsRequest>(name, spec_json)?)?),
        "transcript-edit" => done(name, super::transcript_edit::run_transcript_edit(spec::<super::transcript_edit::TranscriptEditRequest>(name, spec_json)?)?),
        "talking-head" => done(name, super::talking_head::run_talking_head(spec::<super::talking_head::TalkingHeadRequest>(name, spec_json)?)?),
        "take-one" => done(name, super::take_one::run_take_one(spec::<super::take_one::TakeOneRequest>(name, spec_json)?)?),
        "herk-edit" => done(name, super::herk_edit::run_herk_edit(spec::<super::herk_edit::HerkEditRequest>(name, spec_json)?)?),
        "motion-skills" => done(name, super::motion_skills::run_motion_skills(spec::<super::motion_skills::MotionSkillsRequest>(name, spec_json)?)?),
        "promo-film" => done(name, super::promo_film::run_promo_film(spec::<super::promo_film::PromoFilmRequest>(name, spec_json)?)?),
        "resolve-adapter" => done(name, super::resolve_adapter::dispatch(&spec::<super::resolve_adapter::ResolveCall>(name, spec_json)?)?),
        "uncut-edit" => done(name, super::uncut::run_uncut_edit(spec::<super::uncut::UncutRequest>(name, spec_json)?)?),
        "declarative-edit" => {
            // Not a Deserialize request: spec is JSON5 text/file.
            let get = |k: &str| {
                spec_json
                    .get(k)
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
            };
            let spec_text = match (get("spec_text"), get("spec_file")) {
                (Some(t), _) => t,
                (None, Some(f)) => crate::driver_common::read_text_capped(
                    std::path::Path::new(&f),
                    crate::driver_common::CAP_SPEC_JSON,
                    "spec_file",
                )?,
                (None, None) => {
                    return Err(DriverError::Input(
                        "declarative-edit needs \"spec_text\" (inline JSON5) or \"spec_file\"".into(),
                    ))
                }
            };
            done(
                name,
                super::declarative_edit::run_declarative_edit(
                    super::declarative_edit::DeclarativeEditRequest {
                        spec_text,
                        workdir: get("workdir")
                            .map(std::path::PathBuf::from)
                            .unwrap_or_else(|| std::path::PathBuf::from("declarative-work")),
                        timeout_secs: spec_json
                            .get("timeout_secs")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(300),
                    },
                )?,
            )
        }
        "motion-plan" => done(name, super::motion_design::run_motion_plan(spec::<super::motion_design::MotionPlanRequest>(name, spec_json)?)?),
        "yap-studio" => done(name, super::yap::run_yap(spec::<super::yap::YapRequest>(name, spec_json)?)?),
        "transcribe-cpp" => done(name, super::whisper_cpp::run_transcribe_cpp(spec::<super::whisper_cpp::TranscribeCppRequest>(name, spec_json)?)?),
        "vawe-render" => done(name, super::vawe::run_vawe_render(spec::<super::vawe::VaweRequest>(name, spec_json)?)?),
        "frame-motion" => done(name, super::frame_motion::run_frame_motion(spec::<super::frame_motion::FrameMotionRequest>(name, spec_json)?)?),
        "remotion-render" => done(name, super::remotion::run_remotion_render(spec::<super::remotion::RemotionRequest>(name, spec_json)?)?),
        "thumbnail" => done(name, super::thumbforge::run_thumbnail(spec::<super::thumbforge::ThumbnailRequest>(name, spec_json)?)?),
        "explainer-canvas" => done(name, super::motion_canvas::run_explainer_canvas(spec::<super::motion_canvas::ExplainerCanvasRequest>(name, spec_json)?)?),
        "vedit-edit" => done(name, super::vedit::run_vedit_edit(spec::<super::vedit::VeditRequest>(name, spec_json)?)?),
        "ripclips" => done(name, super::ripclips::run_ripclips(spec::<super::ripclips::RipClipsRequest>(name, spec_json)?)?),
        "explainroo" => done(name, super::explainroo::run_explainroo(spec::<super::explainroo::ExplainrooRequest>(name, spec_json)?)?),
        "makemyclip" => done(name, super::makemyclip::run_makemyclip(spec::<super::makemyclip::MakeMyClipRequest>(name, spec_json)?)?),
        "rank-clips" => done(name, super::autoclip::run_rank_clips(spec::<super::autoclip::RankClipsRequest>(name, spec_json)?)?),
        "html-anim" => done(name, super::html_animation::run_html_anim(spec::<super::html_animation::HtmlAnimRequest>(name, spec_json)?)?),
        "transcribe-fast" => done(name, super::faster_whisper::run_transcribe_fast(spec::<super::faster_whisper::TranscribeFastRequest>(name, spec_json)?)?),
        "montage" => done(name, super::openmontage::run_montage(spec::<super::openmontage::MontageRequest>(name, spec_json)?)?),
        "openmotion" => done(name, super::openmotion::run_openmotion(spec::<super::openmotion::OpenMotionRequest>(name, spec_json)?)?),
        "chatcut" => done(name, super::openchatcut::run_openchatcut(spec::<super::openchatcut::OpenChatCutRequest>(name, spec_json)?)?),
        "motlab" => done(name, super::motlab::run_motlab(spec::<super::motlab::MotlabRequest>(name, spec_json)?)?),
        "hypit-clone" => done(name, super::hypit::run_hypit_clone(spec::<super::hypit::HypitRequest>(name, spec_json)?)?),
        "baocut" => done(name, super::baocut::run_baocut(spec::<super::baocut::BaoCutRequest>(name, spec_json)?)?),
        "kinetograph" => done(name, super::kinetograph::run_kinetograph(spec::<super::kinetograph::KinetographRequest>(name, spec_json)?)?),
        "storyline" => done(name, super::firered::run_storyline(spec::<super::firered::StorylineRequest>(name, spec_json)?)?),
        "pireel" => done(name, super::pireel::run_pireel(spec::<super::pireel::PireelRequest>(name, spec_json)?)?),
        "gsap-timeline" => done(name, super::gsap::run_gsap_timeline(spec::<super::gsap::GsapTimelineRequest>(name, spec_json)?)?),
        "opentake" => done(name, super::opentake::run_opentake(spec::<super::opentake::OpenTakeRequest>(name, spec_json)?)?),
        "lossless-cut" => done(name, super::lossless_cut::run_lossless_cut(spec::<super::lossless_cut::LosslessCutRequest>(name, spec_json)?)?),
        "oxframe" => done(name, super::oxframe::run_oxframe(spec::<super::oxframe::OxframeRequest>(name, spec_json)?)?),
        "concat-project" => done(name, super::concat::run_concat_project(spec::<super::concat::ConcatProjectRequest>(name, spec_json)?)?),
        "picasso-suite" => done(name, super::picasso::run_picasso_suite(spec::<super::picasso::PicassoSuiteRequest>(name, spec_json)?)?),
        "autosubs" => done(name, super::autosubs::run_autosubs(spec::<super::autosubs::AutoSubsRequest>(name, spec_json)?)?),
        "lottie-author" => done(name, super::lottie_author::run_lottie_author(spec::<super::lottie_author::LottieAuthorRequest>(name, spec_json)?)?),
        "stickman" => done(name, super::stickman::run_stickman(spec::<super::stickman::StickmanRequest>(name, spec_json)?)?),
        "musetalk" => done(name, super::musetalk::run_musetalk(spec::<super::musetalk::MuseTalkRequest>(name, spec_json)?)?),
        "eyes-index" => done(name, super::eyes::run_eyes_index(spec::<super::eyes::EyesIndexRequest>(name, spec_json)?)?),
        "whisperx" => done(name, super::whisperx::run_whisperx(spec::<super::whisperx::WhisperXRequest>(name, spec_json)?)?),
        "hyperframes" => done(name, super::hyperframes::run_hyperframes(spec::<super::hyperframes::HyperframesRequest>(name, spec_json)?)?),
        "shotcut" => done(name, super::shotcut::run_shotcut(spec::<super::shotcut::ShotcutRequest>(name, spec_json)?)?),
        "kdenlive" => done(name, super::kdenlive::run_kdenlive(spec::<super::kdenlive::KdenliveRequest>(name, spec_json)?)?),
        "olive" => done(name, super::olive::run_olive(spec::<super::olive::OliveRequest>(name, spec_json)?)?),
        "natron" => done(name, super::natron::run_natron(spec::<super::natron::NatronRequest>(name, spec_json)?)?),
        "blender-vse" => done(name, super::blender_vse::run_blender_vse(spec::<super::blender_vse::BlenderVseRequest>(name, spec_json)?)?),
        "obs" => done(name, super::obs::run_obs(spec::<super::obs::ObsRequest>(name, spec_json)?)?),
        "openshot" => done(name, super::openshot::run_openshot(spec::<super::openshot::OpenShotRequest>(name, spec_json)?)?),
        "flowblade" => done(name, super::flowblade::run_flowblade(spec::<super::flowblade::FlowbladeRequest>(name, spec_json)?)?),
        "pitivi" => done(name, super::pitivi::run_pitivi(spec::<super::pitivi::PitiviRequest>(name, spec_json)?)?),
        "motion" => done(name, super::motion::run_motion(spec::<super::motion::MotionRequest>(name, spec_json)?)?),
        "lottie-render" => done(name, super::lottie_player::run_lottie_player(spec::<super::lottie_player::LottiePlayerRequest>(name, spec_json)?)?),
        "threejs" => done(name, super::threejs::run_threejs(spec::<super::threejs::ThreeJsRequest>(name, spec_json)?)?),
        "manim" => done(name, super::manim::run_manim(spec::<super::manim::ManimRequest>(name, spec_json)?)?),
        "animejs" => done(name, super::animejs::run_animejs(spec::<super::animejs::AnimejsRequest>(name, spec_json)?)?),
        "rive" => done(name, super::rive::run_rive(spec::<super::rive::RiveRequest>(name, spec_json)?)?),
        "kokoro-tts" => done(name, super::kokoro::run_kokoro(spec::<super::kokoro::KokoroRequest>(name, spec_json)?)?),
        "diffusion-editor" => done(name, super::diffusion_editor::run_diffusion_editor(spec::<super::diffusion_editor::DiffusionEditorRequest>(name, spec_json)?)?),
        "opencut" => done(name, super::opencut::run_opencut(spec::<super::opencut::OpenCutRequest>(name, spec_json)?)?),
        "vsdc" => done(name, super::vsdc::run_vsdc(spec::<super::vsdc::VsdcRequest>(name, spec_json)?)?),
        "davinci-resolve" => done(name, super::davinci_resolve::run_davinci_resolve(spec::<super::davinci_resolve::DavinciResolveRequest>(name, spec_json)?)?),
        "avid" => done(name, super::avid::run_avid(spec::<super::avid::AvidRequest>(name, spec_json)?)?),
        "grease-pencil" => done(name, super::grease_pencil::run_grease_pencil(spec::<super::grease_pencil::GreasePencilRequest>(name, spec_json)?)?),
        "krita-animation" => done(name, super::krita_animation::run_krita_animation(spec::<super::krita_animation::KritaAnimationRequest>(name, spec_json)?)?),
        "opentoonz" => done(name, super::opentoonz::run_opentoonz(spec::<super::opentoonz::OpenToonzRequest>(name, spec_json)?)?),
        "synfig" => done(name, super::synfig::run_synfig(spec::<super::synfig::SynfigRequest>(name, spec_json)?)?),
        "pencil2d" => done(name, super::pencil2d::run_pencil2d(spec::<super::pencil2d::Pencil2dRequest>(name, spec_json)?)?),
        "tupitube" => done(name, super::tupitube::run_tupitube(spec::<super::tupitube::TupiTubeRequest>(name, spec_json)?)?),
        "wick" => done(name, super::wick::run_wick(spec::<super::wick::WickRequest>(name, spec_json)?)?),
        "enve" => done(name, super::enve::run_enve(spec::<super::enve::EnveRequest>(name, spec_json)?)?),
        "glaxnimate" => done(name, super::glaxnimate::run_glaxnimate(spec::<super::glaxnimate::GlaxnimateRequest>(name, spec_json)?)?),
        "tahoma2d" => done(name, super::tahoma2d::run_tahoma2d(spec::<super::tahoma2d::Tahoma2dRequest>(name, spec_json)?)?),
        "aseprite" => done(name, super::aseprite::run_aseprite(spec::<super::aseprite::AsepriteRequest>(name, spec_json)?)?),
        "piskel" => done(name, super::piskel::run_piskel(spec::<super::piskel::PiskelRequest>(name, spec_json)?)?),
        "libresprite" => done(name, super::libresprite::run_libresprite(spec::<super::libresprite::LibreSpriteRequest>(name, spec_json)?)?),
        "openvideogen" => done(name, super::openvideogen::run_openvideogen(spec::<super::openvideogen::OpenVideoGenRequest>(name, spec_json)?)?),
        other => Err(DriverError::Unsupported(format!(
            "unknown shape {other:?} (see shape catalog)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_counts() {
        assert_eq!(SHAPE_CATALOG.len(), 82);
        let real = SHAPE_CATALOG.iter().filter(|s| s.real_capable).count();
        assert_eq!(real, 73);
        assert_eq!(SHAPE_CATALOG.len() - real, 9);
        for s in SHAPE_CATALOG {
            assert_eq!(s.real_capable, s.blocker.is_none(), "{}", s.name);
        }
        let mut names: Vec<_> = SHAPE_CATALOG.iter().map(|s| s.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 82);
    }

    #[test]
    fn run_shape_refusals() {
        let e = run_shape("nope", serde_json::json!({})).unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
        let e = run_shape("baocut", serde_json::json!({"bogus": 1})).unwrap_err();
        assert_eq!(e.mcp_kind(), "input");
        // Blocked shape: execute_real refused with named blocker.
        let e = run_shape(
            "resolve-adapter",
            serde_json::json!({"tool": "timeline", "action": "list", "execute_real": true}),
        )
        .unwrap_err();
        assert_eq!(e.mcp_kind(), "unsupported");
    }
}

