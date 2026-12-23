//! Live proof driver for the wave-10 studio modules (English demo).
//! Renders three real MP4s through the batch queue (YouTube 16:9,
//! Shorts 9:16, square 1:1), writes SRT/ASS sidecars, an ffprobe
//! evidence file and an asset index into ../out/.
#[path = "../../../../crates/media/src/studio_project.rs"]
pub mod studio_project;
#[path = "../../../../crates/media/src/studio_subtitle.rs"]
pub mod studio_subtitle;
#[path = "../../../../crates/media/src/studio_assets.rs"]
pub mod studio_assets;
#[path = "../../../../crates/media/src/studio_render.rs"]
pub mod studio_render;

use std::path::{Path, PathBuf};
use std::process::Command;
use studio_render::*;

fn ffprobe_evidence(mp4: &Path) -> String {
    let out = Command::new("ffprobe")
        .args([
            "-v", "error",
            "-show_entries", "stream=codec_type,codec_name,width,height,r_frame_rate",
            "-show_entries", "format=duration,size",
            "-of", "default=noprint_wrappers=1",
        ])
        .arg(mp4)
        .output()
        .expect("ffprobe must be installed for the live proof");
    assert!(out.status.success(), "ffprobe failed for {}", mp4.display());
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn main() {
    let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap();
    let out_dir = base.join("out");
    std::fs::create_dir_all(&out_dir).unwrap();
    let provider = detect_tts_provider();
    println!("voiceover provider: {}", provider.label());
    println!(
        "presets: {}",
        all_presets().iter().map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ")
    );

    let mut news = apply_template(
        TemplateKind::News, "studio-demo-news", "en",
        "Welcome to the studio demo. This video was produced by the native Rust pipeline.\n\n\
         Scenes, subtitles and audio were generated automatically. The render uses ffmpeg end to end.",
    );
    let mut promo = apply_template(
        TemplateKind::Promo, "studio-demo-promo", "en",
        "One script in, a vertical video out. Templates, presets and a batch queue do the rest.",
    );
    let mut square = apply_template(
        TemplateKind::Tutorial, "studio-demo-square", "en",
        "Square format for feeds. Same script pipeline, different preset.",
    );
    for p in [&mut news, &mut promo, &mut square] {
        for s in &mut p.scenes {
            s.duration_secs = s.duration_secs.min(3.0);
        }
        p.validate().unwrap();
        // Voiceover plan and subtitle cues share the timeline exactly.
        let plan = plan_voiceover(p, &provider);
        assert_eq!(plan.segments.len(), p.scenes.len());
        let cues = studio_subtitle::cues_from_project(p);
        studio_subtitle::validate_cues(&cues).unwrap();
        assert!((cues.last().unwrap().end_secs - p.total_duration_secs()).abs() < 1e-9);
        println!(
            "project {} scenes={} planned={:.1}s cues={} vo_segments={}",
            p.name, p.scenes.len(), p.total_duration_secs(), cues.len(), plan.segments.len()
        );
    }

    let mut queue = BatchQueue::default();
    for (id, project, preset, file, priority) in [
        ("job-news", &news, "youtube-720", "studio-demo-news.mp4", 1),
        ("job-promo", &promo, "shorts-1080", "studio-demo-promo.mp4", 3),
        ("job-square", &square, "square-1080", "studio-demo-square.mp4", 2),
    ] {
        queue
            .enqueue(RenderJob {
                id: id.into(),
                project_name: project.name.clone(),
                preset_id: preset.into(),
                output_path: out_dir.join(file).to_string_lossy().into(),
                priority,
                status: JobStatus::Queued,
            })
            .unwrap();
    }

    let projects: Vec<(String, studio_project::StudioProject)> = vec![
        ("job-news".into(), news),
        ("job-promo".into(), promo),
        ("job-square".into(), square),
    ];
    let outcomes = run_batch(&mut queue, &provider, &base.join("work"), |job| {
        projects.iter().find(|(id, _)| id == &job.id).map(|(_, p)| p.clone())
    });
    let mut reports = Vec::new();
    for outcome in outcomes {
        let report = outcome.expect("every batch job must render");
        assert!(Path::new(&report.output_path).metadata().unwrap().len() > 10_000);
        println!(
            "rendered {} preset={} scenes={} planned={:.1}s vo={}",
            report.output_path, report.preset_id, report.scenes_rendered,
            report.planned_duration_secs, report.voiceover_label
        );
        reports.push(report);
    }
    assert_eq!(queue.summary(), (0, 0, 3, 0));
    std::fs::write(
        out_dir.join("render-report.json"),
        serde_json::to_string_pretty(&reports).unwrap(),
    )
    .unwrap();

    // ffprobe evidence for every rendered MP4, kept in out/.
    let mut evidence = String::new();
    for report in &reports {
        let probe = ffprobe_evidence(Path::new(&report.output_path));
        for needle in ["codec_name=h264", "codec_name=aac", "codec_name=mov_text", "duration="] {
            assert!(probe.contains(needle), "{} missing {needle}:\n{probe}", report.output_path);
        }
        evidence.push_str(&format!("=== {} (preset {}) ===\n{probe}\n", report.output_path, report.preset_id));
    }
    std::fs::write(out_dir.join("ffprobe.txt"), &evidence).unwrap();
    print!("{evidence}");

    let lib = studio_assets::AssetLibrary::scan(&out_dir, false).unwrap();
    std::fs::write(out_dir.join("asset-index.json"), lib.to_json()).unwrap();
    println!(
        "asset index: {} files, {} bytes, kinds={:?}",
        lib.assets.len(), lib.total_bytes(), lib.counts_by_kind()
    );
    assert_eq!(lib.search("studio-demo", Some(studio_assets::AssetKind::Video)).len(), 3);
    println!("LIVE PROOF OK");
}
