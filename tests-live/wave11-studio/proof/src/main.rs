//! Live proof driver for wave 11 lane 2 (video studio depth).
//!
//! End to end: script -> template scenes -> real local TTS voice
//! (ffmpeg flite on this machine, honestly labelled) -> burned-in
//! captions + soft track -> MP4, plus a no-burn twin rendered through
//! the same batch queue so caption burn-in can be verified by native
//! pixel analysis of extracted frames. Also proves: templates gallery
//! previews, asset ingest/tag/search/dedup, and pollable queue
//! progress sampled from another thread while rendering.
//!
//! Evidence lands in ../../../evidence/wave11-studio/.

#[path = "../../../../crates/media/src/studio_project.rs"]
pub mod studio_project;
#[path = "../../../../crates/media/src/studio_subtitle.rs"]
pub mod studio_subtitle;
#[path = "../../../../crates/media/src/studio_native.rs"]
pub mod studio_native;
#[path = "../../../../crates/media/src/studio_tts.rs"]
pub mod studio_tts;
#[path = "../../../../crates/media/src/studio_assets.rs"]
pub mod studio_assets;
#[path = "../../../../crates/media/src/studio_render.rs"]
pub mod studio_render;
#[path = "../../../../crates/media/src/studio_gallery.rs"]
pub mod studio_gallery;
#[path = "../../../../crates/media/src/studio_queue.rs"]
pub mod studio_queue;
#[path = "../../../../crates/media/src/studio_api.rs"]
pub mod studio_api;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use studio_assets::AssetLibrary;
use studio_native::RgbImage;
use studio_queue::{run_shared_queue, StudioQueue};
use studio_render::*;

fn ffprobe_evidence(mp4: &Path) -> String {
    let out = Command::new("ffprobe")
        .args([
            "-v", "error",
            "-show_entries",
            "stream=index,codec_type,codec_name,width,height,r_frame_rate,sample_rate,channels",
            "-show_entries", "stream_tags=language",
            "-show_entries", "format=duration,size,bit_rate",
            "-of", "default=noprint_wrappers=1",
        ])
        .arg(mp4)
        .output()
        .expect("ffprobe must be installed for the live proof");
    assert!(out.status.success(), "ffprobe failed for {}", mp4.display());
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Extract one frame as PPM (engine) for native pixel analysis, and
/// as PNG for human evidence.
fn extract_frame(mp4: &Path, at_secs: f64, ppm: &Path, png: &Path) {
    for out_path in [ppm, png] {
        let status = Command::new("ffmpeg")
            .args(["-y", "-v", "error", "-ss", &format!("{at_secs:.2}"), "-i"])
            .arg(mp4)
            .args(["-frames:v", "1"])
            .arg(out_path)
            .status()
            .expect("ffmpeg frame extract");
        assert!(status.success(), "frame extract failed at {at_secs}s");
    }
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../..")
        .canonicalize()
        .unwrap();
    let evidence = root.join("evidence/wave11-studio");
    let frames_dir = evidence.join("frames");
    let previews_dir = evidence.join("previews");
    let work = root.join("tests-live/wave11-studio/work");
    for dir in [&evidence, &frames_dir, &previews_dir, &work] {
        std::fs::create_dir_all(dir).unwrap();
    }

    // ---- (a) TTS verdict, honestly reported.
    let provider = detect_tts_provider();
    let status = studio_tts::tts_status();
    println!("voiceover provider: {} (speech={})", provider.label(), provider.is_speech());
    std::fs::write(
        evidence.join("tts-status.json"),
        serde_json::to_string_pretty(&status).unwrap(),
    )
    .unwrap();

    // ---- (c) Templates gallery + native previews.
    let gallery = studio_gallery::gallery_json("", None);
    std::fs::write(
        evidence.join("gallery.json"),
        serde_json::to_string_pretty(&gallery).unwrap(),
    )
    .unwrap();
    let previews = studio_gallery::render_all_previews_native(&previews_dir, 360).unwrap();
    println!(
        "gallery: {} templates, {} native previews",
        gallery["count"], previews.len()
    );
    assert!(previews.len() >= 10);

    // ---- Script -> scenes via a gallery template.
    let script = "Welcome to the studio. This short video was made by one native pipeline.\n\n\
                  The voice is synthesized locally on this machine. Captions are burned into every frame.\n\n\
                  Templates, assets and a batch queue did the rest. That is the whole production line.";
    let project = apply_template_by_id("explainer", "studio-wave11-demo", "en", script).unwrap();
    project.validate().unwrap();
    println!(
        "project: {} scenes, planned {:.1}s",
        project.scenes.len(),
        project.total_duration_secs()
    );

    // ---- (e) Batch queue: burned main render + no-burn twin, with a
    // poller thread sampling progress state exactly like the web UI.
    let main_mp4 = evidence.join("studio-wave11-demo.mp4");
    let twin_mp4 = work.join("studio-wave11-demo-noburn.mp4");
    let mut queue = StudioQueue::new();
    for (id, out, burn, priority) in [
        ("job-burned", &main_mp4, true, 2),
        ("job-noburn", &twin_mp4, false, 1),
    ] {
        queue
            .enqueue(
                RenderJob {
                    id: id.into(),
                    project_name: project.name.clone(),
                    preset_id: "youtube-720".into(),
                    output_path: out.to_string_lossy().into_owned(),
                    priority,
                    status: JobStatus::Queued,
                },
                Some("explainer".into()),
                burn,
            )
            .unwrap();
    }
    // A third job cancelled before start proves the cancel path live.
    queue
        .enqueue(
            RenderJob {
                id: "job-cancelled".into(),
                project_name: "never rendered".into(),
                preset_id: "youtube-720".into(),
                output_path: work.join("never.mp4").to_string_lossy().into_owned(),
                priority: 0,
                status: JobStatus::Queued,
            },
            None,
            true,
        )
        .unwrap();
    queue.cancel("job-cancelled").unwrap();

    let shared = queue.shared();
    let stop = Arc::new(AtomicBool::new(false));
    let poller = {
        let shared = Arc::clone(&shared);
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut samples = Vec::new();
            let mut last = String::new();
            while !stop.load(Ordering::Relaxed) {
                let snap = shared.lock().unwrap().snapshot_json();
                let key = format!(
                    "{}|{}",
                    snap["overall_percent"],
                    snap["jobs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|j| format!("{}:{}:{}", j["id"], j["status"], j["stage"]))
                        .collect::<Vec<_>>()
                        .join(",")
                );
                if key != last {
                    samples.push(snap);
                    last = key;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            samples
        })
    };

    let project_for_jobs = project.clone();
    let outcomes = run_shared_queue(&shared, &provider, &work.join("jobs"), |job| {
        if job.id == "job-cancelled" {
            None
        } else {
            Some(project_for_jobs.clone())
        }
    });
    stop.store(true, Ordering::Relaxed);
    let samples = poller.join().unwrap();

    let mut reports = Vec::new();
    for outcome in &outcomes {
        let report = outcome.as_ref().expect("both renders must succeed");
        println!(
            "rendered {} preset={} scenes={} planned={:.1}s actual={:.1}s vo={} burned={} soft={} bytes={}",
            report.output_path,
            report.preset_id,
            report.scenes_rendered,
            report.planned_duration_secs,
            report.actual_duration_secs,
            report.voiceover_label,
            report.captions_burned,
            report.soft_subtitle_track,
            report.output_bytes
        );
        reports.push(report.clone());
    }
    assert_eq!(reports.len(), 2);
    let burned = &reports[0];
    assert!(burned.captions_burned && burned.soft_subtitle_track);
    assert!(!reports[1].captions_burned);
    if provider.is_speech() {
        assert!(burned.voiceover_is_speech, "speech provider must produce speech scenes");
        assert_eq!(burned.speech_scenes, burned.scenes_rendered);
        assert_eq!(burned.tone_scenes, 0);
    }
    std::fs::write(
        evidence.join("render-report.json"),
        serde_json::to_string_pretty(&reports).unwrap(),
    )
    .unwrap();

    // Progress evidence: intermediate states were really observable.
    let final_snap = shared.lock().unwrap().snapshot_json();
    assert_eq!(final_snap["counts"]["done"], 2);
    assert_eq!(final_snap["counts"]["cancelled"], 1);
    let saw_running = samples.iter().any(|s| {
        s["jobs"].as_array().unwrap().iter().any(|j| {
            j["status"] == "running"
                && j["progress_percent"].as_f64().unwrap() > 0.0
                && j["progress_percent"].as_f64().unwrap() < 100.0
        })
    });
    println!(
        "progress samples: {} distinct, saw intermediate running state: {}",
        samples.len(),
        saw_running
    );
    assert!(saw_running, "poller must observe intermediate progress");
    std::fs::write(
        evidence.join("progress-samples.json"),
        serde_json::to_string_pretty(&samples).unwrap(),
    )
    .unwrap();
    std::fs::write(
        evidence.join("queue-final.json"),
        serde_json::to_string_pretty(&final_snap).unwrap(),
    )
    .unwrap();

    // ---- (b) Burned-caption verification on extracted frames, with
    // native pixel analysis: caption band must differ strongly
    // between burned and twin, top of frame must (nearly) match.
    let durations = &burned.scene_durations_secs;
    let mut starts = Vec::new();
    let mut t = 0.0;
    for d in durations {
        starts.push(t);
        t += d;
    }
    let mut frame_checks = Vec::new();
    for (label, scene_idx) in [("intro", 0usize), ("middle", 2), ("late", durations.len() - 2)] {
        let at = starts[scene_idx] + durations[scene_idx] / 2.0;
        let ppm = frames_dir.join(format!("frame-{label}.ppm"));
        let png = frames_dir.join(format!("frame-{label}.png"));
        extract_frame(&main_mp4, at, &ppm, &png);
        let twin_ppm = work.join(format!("frame-{label}-noburn.ppm"));
        let twin_png = frames_dir.join(format!("frame-{label}-noburn.png"));
        extract_frame(&twin_mp4, at, &twin_ppm, &twin_png);
        let img = RgbImage::read_ppm(&ppm).unwrap();
        let twin = RgbImage::read_ppm(&twin_ppm).unwrap();
        let band_y0 = (img.height as f64 * 0.72) as u32;
        let band_diff = img.mean_abs_diff_rows(&twin, band_y0, img.height).unwrap();
        let top_diff = img
            .mean_abs_diff_rows(&twin, 0, (img.height as f64 * 0.4) as u32)
            .unwrap();
        let bright = img.bright_pixel_ratio_in_bottom_band(0.28);
        let twin_bright = twin.bright_pixel_ratio_in_bottom_band(0.28);
        println!(
            "frame {label} at {at:.1}s: caption-band diff={band_diff:.2} top diff={top_diff:.2} bright={bright:.4} twin-bright={twin_bright:.4}"
        );
        assert!(band_diff > 1.5, "caption band must differ (burn-in present)");
        assert!(band_diff > top_diff * 3.0, "difference must concentrate in caption band");
        assert!(bright > twin_bright, "burned frame must have caption text pixels");
        frame_checks.push(serde_json::json!({
            "label": label,
            "at_secs": at,
            "caption_band_mean_abs_diff": band_diff,
            "top_mean_abs_diff": top_diff,
            "bright_pixel_ratio_bottom_band": bright,
            "twin_bright_pixel_ratio_bottom_band": twin_bright,
            "frame_png": png.to_string_lossy(),
            "twin_frame_png": twin_png.to_string_lossy(),
        }));
        std::fs::remove_file(&ppm).ok();
        std::fs::remove_file(&twin_ppm).ok();
    }
    std::fs::write(
        evidence.join("frame-checks.json"),
        serde_json::to_string_pretty(&frame_checks).unwrap(),
    )
    .unwrap();

    // ---- ffprobe evidence for both renders.
    let probe = format!(
        "=== {} ===\n{}\n=== {} (no-burn twin) ===\n{}",
        main_mp4.display(),
        ffprobe_evidence(&main_mp4),
        twin_mp4.display(),
        ffprobe_evidence(&twin_mp4)
    );
    std::fs::write(evidence.join("ffprobe.txt"), &probe).unwrap();
    println!("{probe}");

    // ---- (d) Asset library: ingest the produced media, dedup a
    // copy, tag and search.
    let mut library = AssetLibrary::open(&work.join("library")).unwrap();
    let ingested = library
        .ingest_file(&main_mp4, &["wave11".into(), "demo".into()])
        .unwrap();
    assert!(!ingested.deduplicated);
    let dup_path = work.join("demo-copy.mp4");
    std::fs::copy(&main_mp4, &dup_path).unwrap();
    let dup = library.ingest_file(&dup_path, &["copy".into()]).unwrap();
    assert!(dup.deduplicated, "identical bytes must dedup by hash");
    library
        .ingest_file(&evidence.join("studio-wave11-demo.srt"), &["wave11".into(), "captions".into()])
        .unwrap();
    library
        .ingest_file(&previews[0], &["preview".into()])
        .unwrap();
    assert_eq!(library.assets.len(), 3);
    assert_eq!(library.search_extended("", None, Some("wave11")).len(), 2);
    assert_eq!(library.search_extended("demo.mp4", None, None).len(), 1);
    library.save_index(&work.join("library/index.json")).unwrap();
    std::fs::write(
        evidence.join("asset-index.json"),
        serde_json::to_string_pretty(&library.list_json("", None, None)).unwrap(),
    )
    .unwrap();
    println!(
        "assets: {} indexed, dedup verified, tags={:?}",
        library.assets.len(),
        library.all_tags()
    );

    println!("WAVE11 STUDIO PROOF PASS");
}
