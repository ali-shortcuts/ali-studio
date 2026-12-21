//! Ali Studio — native Rust GUI (egui/eframe) on the core crate.
//! No HTML/JS. Buttons run real engine/pipeline work on a worker
//! thread (see worker.rs); refusals surface in the log with kinds.
//!
//! Headless modes (CI / this VM, no display needed):
//! - `--check`: demo project on core types + pipeline route sanity.
//! - `--run-pipeline <source> <srt|-> <output> [preset]`: the one
//!   smart pipeline with real stages, stage log on stdout, exit 0
//!   only on a verified delivery.

mod app;
mod i18n;
mod model;
mod nav;
mod persian;
mod theme;
mod worker;

use std::sync::mpsc::channel;

fn check() {
    let (project, media, stages) = model::demo_project();
    assert_eq!(project.timeline.duration_frames(), 750);
    assert_eq!(model::clip_at(&project, 200).unwrap().name, "talking-head");
    // Core pipeline routing is reachable from the UI crate.
    let plan = ali_studio::rust_form::pipeline::route(
        ali_studio::rust_form::pipeline::Goal::TalkingHead,
        None,
        ali_studio::rust_form::pipeline::MeasuredInputs {
            source_path: "talk.mp4".into(),
            duration_ms: 4000,
            width: 640,
            height: 360,
            fps: 30,
            speech_ratio_permille: 900,
            scene_count: None,
            has_transcript: true,
            transcript_words: 7,
            transcribe_weights_available: false,
            has_music_track: false,
        },
    )
    .expect("route");
    assert_eq!(plan.stages.len(), 12);
    // Round 4 shape catalog reachable from the UI crate.
    let catalog = ali_studio::rust_form::catalog::SHAPE_CATALOG;
    assert_eq!(catalog.len(), 82);
    let shapes_real = catalog.iter().filter(|s| s.real_capable).count();
    assert_eq!(shapes_real, 73);
    println!(
        "ali-studio-ui check OK: project={} tracks={} media={} stages={} pipeline_stages={} shapes={} shapes_real={} shapes_plan={} font=vazirmatn-bundled media=bin+waveform+markers+proxy+relink+recovery",
        project.name,
        project.timeline.tracks.len(),
        media.len(),
        stages.len(),
        plan.stages.len(),
        catalog.len(),
        shapes_real,
        catalog.len() - shapes_real
    );
    // Consolidation round: nav catalogue covers every tab,
    // search + favourites/recent settings helpers sane.
    assert_eq!(nav::TABS.len(), 86);
    assert_eq!(nav::tab_by_id(nav::HOME_TAB).unwrap().slug, "home");
    for cat in nav::Category::ALL {
        assert!(nav::tabs_in(cat).count() >= 1);
    }
    let mut nav_settings = ali_studio::settings::Settings::default();
    nav_settings.toggle_favourite_tab("grade").unwrap();
    nav_settings.touch_recent_tab("grade").unwrap();
    nav_settings.touch_recent_project("demo.aliproject").unwrap();
    nav_settings.validate().unwrap();
    println!(
        "ali-studio-ui nav check OK: tabs={} categories={} home={}",
        nav::TABS.len(),
        nav::Category::ALL.len(),
        nav::HOME_TAB
    );
    // i18n/theme round: string table + settings defaults sane.
    assert!(i18n::STRINGS.len() >= 190);
    assert_eq!(i18n::tr("en", "common.open"), "Open");
    let settings = ali_studio::settings::Settings::default();
    settings.validate().expect("default settings valid");
    println!(
        "ali-studio-ui i18n check OK: strings={} languages=fa,en themes=dark,light accents={} settings={}",
        i18n::STRINGS.len(),
        ali_studio::settings::ACCENTS.join(","),
        ali_studio::settings::settings_path().display()
    );
}

fn run_pipeline_cli(args: &[String]) -> i32 {
    // --run-pipeline <source> <srt|-> <output> [preset]
    let (Some(source), Some(srt), Some(output)) = (args.get(0), args.get(1), args.get(2)) else {
        eprintln!("usage: ali-studio-ui --run-pipeline <source> <srt|-> <output> [preset]");
        return 2;
    };
    let preset = args.get(3).cloned().unwrap_or_else(|| "reels".into());
    let (tx, rx) = channel();
    worker::spawn(
        worker::Command::RunPipeline {
            source: source.clone(),
            srt: if srt == "-" { None } else { Some(srt.clone()) },
            preset,
            output: output.clone(),
            work_dir: "ali-studio-pipeline-work".into(),
        },
        tx,
        ali_studio::new_cancel_flag(),
    );
    for ev in rx {
        match ev {
            worker::WorkerEvent::Log(line) => println!("{line}"),
            worker::WorkerEvent::Stage { id, running, ok, note } => {
                println!("[stage {id} running={running} ok={ok}] {note}")
            }
            worker::WorkerEvent::JobProgress { label, state, percent, .. } => {
                println!("job {state:?} {} {label}",
                    percent.map(|p| format!("{:.0}%", p * 100.0))
                        .unwrap_or_default());
            }
            worker::WorkerEvent::Frame { .. } => {}
            worker::WorkerEvent::MediaImported { .. }
            | worker::WorkerEvent::ProxyDone { .. }
            | worker::WorkerEvent::WaveformDone { .. }
            | worker::WorkerEvent::ScopesDone { .. }
            | worker::WorkerEvent::MulticamSyncDone { .. }
            | worker::WorkerEvent::BeatsDone { .. }
            | worker::WorkerEvent::CaptureDone { .. }
            | worker::WorkerEvent::CaptureDevicesDone { .. }
            | worker::WorkerEvent::SmartDone { .. }
            | worker::WorkerEvent::ThreeDDone { .. }
            | worker::WorkerEvent::VfxDone { .. }
            | worker::WorkerEvent::AudioSynthDone { .. }
            | worker::WorkerEvent::PhotoDone { .. }
            | worker::WorkerEvent::SocialDone { .. }
            | worker::WorkerEvent::QcDone { .. }
            | worker::WorkerEvent::ArchiveDone { .. }
            | worker::WorkerEvent::DrawDone { .. }
            | worker::WorkerEvent::NodeGraphDone { .. }
            | worker::WorkerEvent::ScriptDone { .. }
            | worker::WorkerEvent::GradeDone { .. }
            | worker::WorkerEvent::RestoreDone { .. }
            | worker::WorkerEvent::Video360Done { .. }
            | worker::WorkerEvent::TrackerDone { .. }
            | worker::WorkerEvent::ObjectRemoveDone { .. }
            | worker::WorkerEvent::GreenScreenDone { .. }
            | worker::WorkerEvent::HdrDone { .. }
            | worker::WorkerEvent::RetimeDone { .. }
            | worker::WorkerEvent::ScaleDone { .. }
            | worker::WorkerEvent::PodcastDone { .. }
            | worker::WorkerEvent::TutorialDone { .. }
            | worker::WorkerEvent::DatavizDone { .. }
            | worker::WorkerEvent::MapRouteDone { .. }
            | worker::WorkerEvent::LyricVideoDone { .. }
            | worker::WorkerEvent::SportsDone { .. }
            | worker::WorkerEvent::WhiteboardDone { .. }
            | worker::WorkerEvent::MemeDone { .. }
            | worker::WorkerEvent::TourDone { .. }
            | worker::WorkerEvent::EventDone { .. }
            | worker::WorkerEvent::NewsDone { .. }
            | worker::WorkerEvent::EducationDone { .. }
            | worker::WorkerEvent::GamingDone { .. }
            | worker::WorkerEvent::CookingDone { .. }
            | worker::WorkerEvent::FitnessDone { .. }
            | worker::WorkerEvent::SubtitleDone { .. }
            | worker::WorkerEvent::ColorMatchDone { .. }
            | worker::WorkerEvent::ExportFarmDone { .. }
            | worker::WorkerEvent::PrivacyDone { .. }
            | worker::WorkerEvent::VisualizerDone { .. }
            | worker::WorkerEvent::IntroOutroDone { .. }
            | worker::WorkerEvent::StopMotionDone { .. }
            | worker::WorkerEvent::TimelapseDone { .. }
            | worker::WorkerEvent::DocScanDone { .. }
            | worker::WorkerEvent::MusicVideoDone { .. }
            | worker::WorkerEvent::InterviewDone { .. }
            | worker::WorkerEvent::TravelVlogDone { .. }
            | worker::WorkerEvent::AnimStudioDone { .. }
            | worker::WorkerEvent::ComicDone { .. }
            | worker::WorkerEvent::AudiobookDone { .. }
            | worker::WorkerEvent::LiveStreamDone { .. }
            | worker::WorkerEvent::RepairDone { .. }
            | worker::WorkerEvent::LibraryDone { .. }
            | worker::WorkerEvent::PresentationDone { .. }
            | worker::WorkerEvent::KidsStoryDone { .. }
            | worker::WorkerEvent::AdProductDone { .. }
            | worker::WorkerEvent::DocumentaryDone { .. }
            | worker::WorkerEvent::MusicPracticeDone { .. }
            | worker::WorkerEvent::LanguageDone { .. } | worker::WorkerEvent::ShopLiveDone { .. } | worker::WorkerEvent::SermonDone { .. } | worker::WorkerEvent::SecurityCamDone { .. } | worker::WorkerEvent::KaraokePartyDone { .. } | worker::WorkerEvent::WeatherCardsDone { .. } | worker::WorkerEvent::FamilyArchiveDone { .. } | worker::WorkerEvent::CodeTutorialDone { .. } | worker::WorkerEvent::FinanceDone { .. } | worker::WorkerEvent::HealthDone { .. } | worker::WorkerEvent::VirtualBgDone { .. } | worker::WorkerEvent::ProductSpinDone { .. } | worker::WorkerEvent::EventPromoDone { .. } => {}
            worker::WorkerEvent::Done(note) => {
                println!("✔ {note}");
                return 0;
            }
            worker::WorkerEvent::Failed(note) => {
                eprintln!("✕ {note}");
                return 2;
            }
        }
    }
    eprintln!("✕ worker ended without a result");
    2
}

fn main() -> eframe::Result<()> {
    ali_studio::crash::install_panic_hook("ali-studio-ui");
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--check") {
        check();
        return Ok(());
    }
    if let Some(pos) = args.iter().position(|a| a == "--run-pipeline") {
        std::process::exit(run_pipeline_cli(&args[pos + 1..]));
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(format!("{} {}", ali_studio::PRODUCT_NAME, ali_studio::VERSION))
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1024.0, 640.0]),
        ..Default::default()
    };
    eframe::run_native(
        ali_studio::PRODUCT_NAME,
        options,
        Box::new(|cc| Ok(Box::new(app::AliStudioApp::new(cc)))),
    )
}
