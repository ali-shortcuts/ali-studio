//! Seed skills for the capabilities that already exist in the
//! other sections, plus the default registry assembly.
//!
//! Engine-driven seeds are descriptors with an adapter slot. With
//! no adapter bound they are descriptor-only and refuse clearly;
//! the coordinator binds real dispatch closures (media ->
//! `unified_media::dispatch_media_tool`, gateway chat, news,
//! scanner, Telegram, orchestration, website) and they become
//! executable without any change here. They are never counted as
//! tested by this crate: the owning section proves its own tools.
//!
//! Wave 12: 29 seeds whose work is a pure function were converted
//! to native skills in `depth.rs` (`CONVERTED_TO_NATIVE`) and are
//! filtered out of the engine seed list below; they keep their ids
//! and `args` -> `result` shape. Wave 13 converts 24 more in
//! `depth13.rs`, wave 14 converts 31 more in `depth14.rs`, and
//! wave 15 converts 45 more in `depth15.rs`
//! (`CONVERTED_TO_NATIVE_WAVE15`): content-generator planning,
//! effects math/authoring, and Telegram/orchestration operations
//! over supplied records. Wave 16 converts 40 more in
//! `depth16.rs` (`CONVERTED_TO_NATIVE_WAVE16`): core-engine
//! planning/analysis, editing selection, editor-interop document
//! authoring, animation timing/tween/sprite math. Wave 17
//! converts 15 more in `depth17.rs`
//! (`CONVERTED_TO_NATIVE_WAVE17`) as summarized compatible
//! equivalents: editor/animation document authoring and
//! planning cores. Wave 18 converts the last 18 in
//! `depth18.rs` (`CONVERTED_TO_NATIVE_WAVE18`): speech/render/
//! gateway/website/news/scanner/telegram/core native cores over
//! supplied data with explicit not-performed flags for the live
//! engine step. No descriptor-only seed remains; the engine
//! seed list below is kept so future seeds follow the same
//! honest adapter pattern.
//!
//! The 179 media names and families mirror the real catalogue
//! (`ali_studio::mcp::TOOL_NAMES` categorized by
//! `crates/media/src/catalog.rs`) as read on 2026-12-22. If the
//! catalogue grows, regenerate this table from those two sources;
//! the coordinator can also enrich descriptions from
//! `media_tools_catalogue()` at wiring time.

use crate::behavior::behavior_skills;
use crate::depth::{wave12_skills, CONVERTED_TO_NATIVE};
use crate::depth13::{wave13_skills, CONVERTED_TO_NATIVE_WAVE13};
use crate::depth14::{wave14_skills, CONVERTED_TO_NATIVE_WAVE14};
use crate::depth15::{wave15_skills, CONVERTED_TO_NATIVE_WAVE15};
use crate::depth16::{wave16_skills, CONVERTED_TO_NATIVE_WAVE16};
use crate::depth17::{wave17_skills, CONVERTED_TO_NATIVE_WAVE17};
use crate::depth18::{wave18_skills, CONVERTED_TO_NATIVE_WAVE18};
use crate::variants13::variant_skills_wave13;
use crate::variants14::variant_skills_wave14;
use crate::variants15::variant_skills_wave15;

/// True when a seed id was converted to native in waves 12-18.
fn is_converted(id: &str) -> bool {
    CONVERTED_TO_NATIVE.contains(&id)
        || CONVERTED_TO_NATIVE_WAVE13.contains(&id)
        || CONVERTED_TO_NATIVE_WAVE14.contains(&id)
        || CONVERTED_TO_NATIVE_WAVE15.contains(&id)
        || CONVERTED_TO_NATIVE_WAVE16.contains(&id)
        || CONVERTED_TO_NATIVE_WAVE17.contains(&id)
        || CONVERTED_TO_NATIVE_WAVE18.contains(&id)
}
use crate::native::native_skills;
use crate::variants::variant_skills;
use crate::variants_depth::variant_skills_wave12;
use crate::{
    EngineAdapter, EngineSkill, ExecutionKind, Port, PortType, Registry, Skill,
    SkillDescriptor, SKILLS_VERSION,
};
use std::sync::Arc;

/// Adapter slots the coordinator fills with real section dispatch.
#[derive(Default)]
pub struct Adapters {
    pub media: Option<Arc<dyn EngineAdapter>>,
    pub gateway: Option<Arc<dyn EngineAdapter>>,
    pub website: Option<Arc<dyn EngineAdapter>>,
    pub news: Option<Arc<dyn EngineAdapter>>,
    pub scanner: Option<Arc<dyn EngineAdapter>>,
    pub telegram: Option<Arc<dyn EngineAdapter>>,
    pub orchestration: Option<Arc<dyn EngineAdapter>>,
    pub core: Option<Arc<dyn EngineAdapter>>,
}

fn engine_descriptor(
    id: &str,
    name: &str,
    category: &str,
    description: String,
    engine: &str,
    tags: &[&str],
) -> SkillDescriptor {
    SkillDescriptor {
        id: id.into(),
        name: name.into(),
        category: category.into(),
        description,
        inputs: vec![Port::req(
            "args",
            PortType::Json,
            "Arguments object for the section tool, exactly as in an MCP tools/call",
        )],
        outputs: vec![Port::req("result", PortType::Json, "Section tool result")],
        tags: tags.iter().map(|t| t.to_string()).collect(),
        version: SKILLS_VERSION.into(),
        execution: ExecutionKind::EngineDriven { engine: engine.into() },
        tested: false,
        variant_family: None,
        example_input: None,
    }
}

/// Ali Studio media tools: (bare tool name, catalogue family).
/// The six names unified-media implements natively in Rust over
/// the system ffmpeg (caption, loudness, scene-detect,
/// silence-trim, ingest, subtitle-pipeline) are labelled with the
/// `unified-media` engine; the rest route to the in-process
/// Ali Studio core. Both are engine-driven from this crate's point
/// of view: the code lives in the media section, not here.
pub const MEDIA_TOOLS: &[(&str, &str)] = &[
    ("probe", "core-engine"),
    ("cut", "core-engine"),
    ("concat", "core-engine"),
    ("caption", "speech-captions"),
    ("overlay", "core-engine"),
    ("loudness", "core-engine"),
    ("export", "core-engine"),
    ("scene-detect", "core-engine"),
    ("silence-trim", "core-engine"),
    ("verify", "core-engine"),
    ("shorts", "content-generator"),
    ("transcript-edit", "editing-pipeline"),
    ("talking-head", "editing-pipeline"),
    ("take-one", "editing-pipeline"),
    ("herk-edit", "editing-pipeline"),
    ("motion-skills", "animation-motion"),
    ("promo-film", "content-generator"),
    ("resolve-adapter", "editor-interop"),
    ("uncut-edit", "editing-pipeline"),
    ("declarative-edit", "editing-pipeline"),
    ("motion-plan", "animation-motion"),
    ("yap-studio", "editing-pipeline"),
    ("transcribe-cpp", "speech-captions"),
    ("vawe-render", "animation-motion"),
    ("frame-motion", "animation-motion"),
    ("remotion-render", "animation-motion"),
    ("thumbnail", "content-generator"),
    ("explainer-canvas", "animation-motion"),
    ("vedit-edit", "editing-pipeline"),
    ("ripclips", "editing-pipeline"),
    ("explainroo", "editing-pipeline"),
    ("makemyclip", "editing-pipeline"),
    ("rank-clips", "editing-pipeline"),
    ("html-anim", "animation-motion"),
    ("transcribe-fast", "speech-captions"),
    ("montage", "content-generator"),
    ("openmotion", "animation-motion"),
    ("chatcut", "editing-pipeline"),
    ("motlab", "animation-motion"),
    ("hypit-clone", "editing-pipeline"),
    ("baocut", "editing-pipeline"),
    ("kinetograph", "animation-motion"),
    ("storyline", "editing-pipeline"),
    ("pireel", "editing-pipeline"),
    ("gsap-timeline", "animation-motion"),
    ("opentake", "editor-interop"),
    ("lossless-cut", "core-engine"),
    ("oxframe", "editing-pipeline"),
    ("concat-project", "core-engine"),
    ("picasso-suite", "editing-pipeline"),
    ("autosubs", "speech-captions"),
    ("lottie-author", "animation-motion"),
    ("stickman", "animation-motion"),
    ("musetalk", "speech-captions"),
    ("eyes-index", "speech-captions"),
    ("whisperx", "speech-captions"),
    ("hyperframes", "animation-motion"),
    ("shotcut", "editor-interop"),
    ("kdenlive", "editor-interop"),
    ("olive", "editor-interop"),
    ("natron", "editor-interop"),
    ("blender-vse", "editor-interop"),
    ("obs", "editor-interop"),
    ("openshot", "editor-interop"),
    ("flowblade", "editor-interop"),
    ("pitivi", "editor-interop"),
    ("motion", "animation-motion"),
    ("lottie-render", "animation-motion"),
    ("threejs", "animation-motion"),
    ("manim", "animation-motion"),
    ("animejs", "animation-motion"),
    ("rive", "animation-motion"),
    ("kokoro-tts", "speech-captions"),
    ("diffusion-editor", "effects-color-audio"),
    ("opencut", "editor-interop"),
    ("render", "core-engine"),
    ("export-otio", "core-engine"),
    ("vsdc", "editor-interop"),
    ("davinci-resolve", "editor-interop"),
    ("avid", "editor-interop"),
    ("grease-pencil", "animation-motion"),
    ("krita-animation", "animation-motion"),
    ("opentoonz", "animation-motion"),
    ("synfig", "animation-motion"),
    ("pencil2d", "animation-motion"),
    ("tupitube", "animation-motion"),
    ("wick", "animation-motion"),
    ("enve", "animation-motion"),
    ("glaxnimate", "animation-motion"),
    ("tahoma2d", "animation-motion"),
    ("aseprite", "animation-motion"),
    ("piskel", "animation-motion"),
    ("libresprite", "animation-motion"),
    ("pipeline", "core-engine"),
    ("decorate", "effects-color-audio"),
    ("batch", "core-engine"),
    ("media", "media-management"),
    ("color-audio", "effects-color-audio"),
    ("templates", "media-management"),
    ("presets", "media-management"),
    ("encoders", "media-management"),
    ("settings", "media-management"),
    ("plugins", "media-management"),
    ("review", "media-management"),
    ("cache", "media-management"),
    ("interchange", "editor-interop"),
    ("capture", "media-management"),
    ("smart-local", "media-management"),
    ("vector-motion", "animation-motion"),
    ("scene-3d", "animation-motion"),
    ("vfx", "effects-color-audio"),
    ("audio-synth", "effects-color-audio"),
    ("photo", "effects-color-audio"),
    ("social", "media-management"),
    ("qc", "media-management"),
    ("archive", "media-management"),
    ("draw-anim", "animation-motion"),
    ("node-graph", "effects-color-audio"),
    ("script", "effects-color-audio"),
    ("grade", "effects-color-audio"),
    ("restore", "effects-color-audio"),
    ("video360", "effects-color-audio"),
    ("tracker", "effects-color-audio"),
    ("object-remove", "effects-color-audio"),
    ("green-screen", "effects-color-audio"),
    ("hdr", "effects-color-audio"),
    ("retime", "effects-color-audio"),
    ("scale", "effects-color-audio"),
    ("podcast", "content-generator"),
    ("tutorial", "content-generator"),
    ("dataviz", "animation-motion"),
    ("map-route", "animation-motion"),
    ("lyric-video", "content-generator"),
    ("sports", "content-generator"),
    ("whiteboard", "animation-motion"),
    ("meme", "content-generator"),
    ("tour", "content-generator"),
    ("event", "content-generator"),
    ("news", "content-generator"),
    ("education", "content-generator"),
    ("gaming", "content-generator"),
    ("cooking", "content-generator"),
    ("fitness", "content-generator"),
    ("subtitle-edit", "speech-captions"),
    ("color-match", "effects-color-audio"),
    ("export-farm", "core-engine"),
    ("privacy", "media-management"),
    ("visualizer", "effects-color-audio"),
    ("intro-outro", "content-generator"),
    ("stopmotion", "animation-motion"),
    ("timelapse", "content-generator"),
    ("docscan", "media-management"),
    ("music-video", "content-generator"),
    ("interview", "content-generator"),
    ("travel-vlog", "content-generator"),
    ("anim-studio", "animation-motion"),
    ("comic", "animation-motion"),
    ("audiobook", "content-generator"),
    ("live-stream", "content-generator"),
    ("repair", "effects-color-audio"),
    ("library", "media-management"),
    ("presentation", "content-generator"),
    ("kids-story", "content-generator"),
    ("ad-product", "content-generator"),
    ("documentary", "content-generator"),
    ("music-practice", "content-generator"),
    ("language", "content-generator"),
    ("shop-live", "content-generator"),
    ("sermon", "content-generator"),
    ("security-cam", "content-generator"),
    ("karaoke-party", "content-generator"),
    ("weather-cards", "animation-motion"),
    ("family-archive", "media-management"),
    ("code-tutorial", "content-generator"),
    ("finance", "content-generator"),
    ("health", "content-generator"),
    ("virtual-bg", "effects-color-audio"),
    ("product-spin", "content-generator"),
    ("event-promo", "content-generator")
];

const UNIFIED_MEDIA_NATIVE: &[&str] = &[
    "caption", "loudness", "scene-detect", "silence-trim",
];

fn media_skills(adapter: &Option<Arc<dyn EngineAdapter>>) -> Vec<Arc<dyn Skill>> {
    // Two further real unified-media dispatch names that are not in
    // the 179-name Ali Studio catalogue: `ingest` (yt-dlp
    // orchestration) and `subtitle-pipeline` (cue reflow / dubbing).
    let mut out: Vec<Arc<dyn Skill>> = ["ingest", "subtitle-pipeline"]
        .iter()
        .filter(|name| !is_converted(&format!("media.{name}")))
        .map(|name| {
            let descriptor = engine_descriptor(
                &format!("media.{name}"),
                &format!("Media tool {name}"),
                "media/media-management",
                format!(
                    "unified-media native tool '{name}', routed in-process through \
                     unified-media dispatch when the media adapter is bound; \
                     descriptor-only until then."
                ),
                "unified-media",
                &["media", "unified-media", name],
            );
            Arc::new(EngineSkill::new(descriptor, name, adapter.clone())) as Arc<dyn Skill>
        })
        .collect();
    out.extend(MEDIA_TOOLS
        .iter()
        .filter(|(name, _)| !is_converted(&format!("media.{name}")))
        .map(|(name, family)| {
            let engine = if UNIFIED_MEDIA_NATIVE.contains(name) {
                "unified-media"
            } else {
                "ali-studio"
            };
            let descriptor = engine_descriptor(
                &format!("media.{name}"),
                &format!("Media tool {name}"),
                &format!("media/{family}"),
                format!(
                    "Ali Studio media tool '{name}' ({family}), routed in-process through \
                     unified-media dispatch when the media adapter is bound; \
                     descriptor-only until then."
                ),
                engine,
                &["media", "ali-studio", family, name],
            );
            Arc::new(EngineSkill::new(descriptor, name, adapter.clone())) as Arc<dyn Skill>
        }));
    out
}

struct Seed {
    id: &'static str,
    name: &'static str,
    category: &'static str,
    description: &'static str,
    tool: &'static str,
    tags: &'static [&'static str],
}

fn seed_skills(
    seeds: &[Seed],
    engine: &str,
    adapter: &Option<Arc<dyn EngineAdapter>>,
) -> Vec<Arc<dyn Skill>> {
    seeds
        .iter()
        .filter(|s| !is_converted(s.id))
        .map(|s| {
            let descriptor = engine_descriptor(
                s.id,
                s.name,
                s.category,
                s.description.to_string(),
                engine,
                s.tags,
            );
            Arc::new(EngineSkill::new(descriptor, s.tool, adapter.clone())) as Arc<dyn Skill>
        })
        .collect()
}

/// Every engine-driven seed skill, bound to whatever adapters the
/// coordinator supplied (none by default: descriptor-only).
pub fn engine_skills(adapters: &Adapters) -> Vec<Arc<dyn Skill>> {
    let mut out = media_skills(&adapters.media);
    out.extend(seed_skills(
        &[
            Seed { id: "gateway.chat", name: "Gateway chat", category: "gateway",
                   description: "Chat through the unified gateway (provider routing, failover, monitor). Engine-driven; bind the gateway adapter to run.",
                   tool: "gateway_chat", tags: &["gateway", "chat", "model"] },
            Seed { id: "gateway.models", name: "Gateway models", category: "gateway",
                   description: "List models reachable through the unified gateway.",
                   tool: "gateway_models", tags: &["gateway", "models"] },
        ],
        "gateway",
        &adapters.gateway,
    ));
    out.extend(seed_skills(
        &[
            Seed { id: "website.chat", name: "Website model chat", category: "website",
                   description: "Chat with a website model in the one persistent browser (fail-closed on unmapped or login-gated sites).",
                   tool: "website_chat", tags: &["website", "chat", "model"] },
            Seed { id: "website.sites", name: "Website sites", category: "website",
                   description: "List website-model sites and their mapping state.",
                   tool: "website_sites", tags: &["website", "sites"] },
            Seed { id: "website.snapshot", name: "Website snapshot", category: "website",
                   description: "Read-only accessibility snapshot of a website-model tab for mapping review.",
                   tool: "website_snapshot", tags: &["website", "snapshot", "mapping"] },
        ],
        "website",
        &adapters.website,
    ));
    out.extend(seed_skills(
        &[
            Seed { id: "news.parse", name: "Parse news feed", category: "news",
                   description: "Parse and classify an RSS/Atom feed document into news items.",
                   tool: "news_parse", tags: &["news", "feed", "parse"] },
            Seed { id: "news.fetch", name: "Fetch news feed", category: "news",
                   description: "Fetch a news feed over the network and classify its items.",
                   tool: "news_fetch", tags: &["news", "feed", "fetch"] },
        ],
        "news",
        &adapters.news,
    ));
    out.extend(seed_skills(
        &[Seed { id: "scanner.scan", name: "Port scan", category: "scanner",
                 description: "Resolve a host and probe ports, with confidence scoring.",
                 tool: "scanner_scan", tags: &["scanner", "ports", "network"] }],
        "scanner",
        &adapters.scanner,
    ));
    out.extend(seed_skills(
        &[
            Seed { id: "telegram.status", name: "Telegram status", category: "telegram",
                   description: "Telegram section status (Bot API, own chats only).",
                   tool: "telegram_status", tags: &["telegram", "status"] },
            Seed { id: "telegram.chats", name: "Telegram chats", category: "telegram",
                   description: "List registered Telegram chats the bot manages.",
                   tool: "telegram_chats", tags: &["telegram", "chats"] },
            Seed { id: "telegram.analytics", name: "Telegram analytics", category: "telegram",
                   description: "Analytics over registered Telegram chats.",
                   tool: "telegram_analytics", tags: &["telegram", "analytics"] },
            Seed { id: "telegram.automation-dry-run", name: "Telegram automation dry run", category: "telegram",
                   description: "Dry-run Telegram automation rules against sample text; sends nothing.",
                   tool: "telegram_automation_dry_run", tags: &["telegram", "automation", "dry-run"] },
            Seed { id: "telegram.scam-review-list", name: "Telegram scam review list", category: "telegram",
                   description: "List flagged scam candidates awaiting human review in own chats.",
                   tool: "telegram_scam_review_list", tags: &["telegram", "scam", "review"] },
            Seed { id: "telegram.reporting-list", name: "Telegram reporting list", category: "telegram",
                   description: "List evidence-based scammer reports and their status.",
                   tool: "telegram_reporting_list", tags: &["telegram", "reporting"] },
            Seed { id: "telegram.reporting-create", name: "Telegram reporting create", category: "telegram",
                   description: "Create an evidence bundle for reporting a scammer through official Telegram routes.",
                   tool: "telegram_reporting_create", tags: &["telegram", "reporting"] },
            Seed { id: "telegram.reporting-set-status", name: "Telegram reporting set status", category: "telegram",
                   description: "Update the tracked status of a scammer report.",
                   tool: "telegram_reporting_set_status", tags: &["telegram", "reporting"] },
            Seed { id: "telegram.reporting-export", name: "Telegram reporting export", category: "telegram",
                   description: "Export a scammer-report evidence bundle for official submission.",
                   tool: "telegram_reporting_export", tags: &["telegram", "reporting", "export"] },
        ],
        "telegram",
        &adapters.telegram,
    ));
    out.extend(seed_skills(
        &[
            Seed { id: "orchestration.verify", name: "Orchestration verify", category: "orchestration",
                   description: "Verify a result against criteria through the orchestration section (monitored).",
                   tool: "orchestration_verify", tags: &["orchestration", "verify"] },
            Seed { id: "orchestration.memory-remember", name: "Memory remember", category: "orchestration",
                   description: "Store a fact in orchestration memory.",
                   tool: "memory_remember", tags: &["orchestration", "memory"] },
            Seed { id: "orchestration.memory-recall", name: "Memory recall", category: "orchestration",
                   description: "Recall facts from orchestration memory by keyword.",
                   tool: "memory_recall", tags: &["orchestration", "memory"] },
        ],
        "orchestration",
        &adapters.orchestration,
    ));
    out.extend(seed_skills(
        &[Seed { id: "core.status", name: "Unified status", category: "core",
                 description: "Unified tool status: sections, config and monitor summary.",
                 tool: "unified_status", tags: &["core", "status"] }],
        "core",
        &adapters.core,
    ));
    out
}

/// The full registry with no adapters bound: every native skill
/// executable, every engine-driven seed descriptor-only.
pub fn default_registry() -> Registry {
    registry_with_adapters(&Adapters::default())
}

/// The full registry with coordinator-bound section adapters.
pub fn registry_with_adapters(adapters: &Adapters) -> Registry {
    let mut registry = Registry::new();
    registry
        .register_all(native_skills())
        .expect("native skill ids are unique");
    registry
        .register_all(variant_skills())
        .expect("variant skill ids are unique");
    registry
        .register_all(wave12_skills())
        .expect("wave-12 native skill ids are unique");
    registry
        .register_all(variant_skills_wave12())
        .expect("wave-12 variant skill ids are unique");
    registry
        .register_all(wave13_skills())
        .expect("wave-13 native skill ids are unique");
    registry
        .register_all(variant_skills_wave13())
        .expect("wave-13 variant skill ids are unique");
    registry
        .register_all(wave14_skills())
        .expect("wave-14 native skill ids are unique");
    registry
        .register_all(variant_skills_wave14())
        .expect("wave-14 variant skill ids are unique");
    registry
        .register_all(wave15_skills())
        .expect("wave-15 native skill ids are unique");
    registry
        .register_all(variant_skills_wave15())
        .expect("wave-15 variant skill ids are unique");
    registry
        .register_all(wave16_skills())
        .expect("wave-16 native skill ids are unique");
    registry
        .register_all(wave17_skills())
        .expect("wave-17 native skill ids are unique");
    registry
        .register_all(wave18_skills())
        .expect("wave-18 native skill ids are unique");
    registry
        .register_all(behavior_skills())
        .expect("wave-19 behavior skill ids are unique");
    registry
        .register_all(engine_skills(adapters))
        .expect("engine seed ids are unique");
    registry
}

/// The "go make a video" pipeline: script -> scenes -> assets +
/// voice + captions -> render manifest -> QC + publish metadata.
/// All native stages; the manifest hands off to the media engine
/// for actual rendering. `topic`/`points` arrive as runtime input
/// for the `script` node (or static input set by the caller).
pub fn make_video_pipeline() -> crate::Pipeline {
    use crate::{Pipeline, PipelineEdge, PipelineNode};
    Pipeline::new("make-video")
        .node(PipelineNode::new("script", "pipeline.script-outline"))
        .node(PipelineNode::new("scenes", "pipeline.scene-breakdown"))
        .node(PipelineNode::new("assets", "pipeline.asset-plan"))
        .node(PipelineNode::new("voice", "pipeline.voice-plan"))
        .node(PipelineNode::new("captions", "pipeline.caption-track"))
        .node(PipelineNode::new("storyboard", "pipeline.storyboard-svg"))
        .node(PipelineNode::new("manifest", "pipeline.render-manifest"))
        .node(PipelineNode::new("qc", "pipeline.qc-checklist"))
        .node(PipelineNode::new("publish", "pipeline.publish-metadata"))
        .edge(PipelineEdge::new("script", "script", "scenes", "script"))
        .edge(PipelineEdge::new("scenes", "scenes", "assets", "scenes"))
        .edge(PipelineEdge::new("scenes", "scenes", "voice", "scenes"))
        .edge(PipelineEdge::new("scenes", "scenes", "captions", "scenes"))
        .edge(PipelineEdge::new("scenes", "scenes", "storyboard", "scenes"))
        .edge(PipelineEdge::new("scenes", "scenes", "manifest", "scenes"))
        .edge(PipelineEdge::new("assets", "asset_manifest", "manifest", "asset_manifest"))
        .edge(PipelineEdge::new("captions", "caption_track", "manifest", "caption_track"))
        .edge(PipelineEdge::new("manifest", "render_manifest", "qc", "render_manifest"))
}
