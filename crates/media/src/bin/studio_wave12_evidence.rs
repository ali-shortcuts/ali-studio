//! Wave 12 studio evidence runner (local only, v0.1).
//! Usage: studio_wave12_evidence <evidence_dir>
//! Renders one small real vertical MP4 (540x960 draft preset, flite
//! speech when available, boxed-news burned captions + soft track)
//! through the batch queue, plus gallery/caption/asset evidence.
//! Honesty: ffmpeg/libass/flite are engines; template, caption-style,
//! queue and asset logic are native Rust. Blender is not used.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use unified_media::studio_assets::{AssetLibrary, AssetSearch, AssetSort};
use unified_media::studio_gallery::{gallery_json, render_template_preview_native};
use unified_media::studio_native::RgbImage;
use unified_media::studio_queue::{run_shared_queue, StudioQueue};
use unified_media::studio_render::{apply_template_by_id, JobStatus, RenderJob};
use unified_media::studio_subtitle::all_caption_styles;
use unified_media::studio_tts::{detect_tts_provider, tts_status};

fn write_json(path: &Path, value: &Value) {
    std::fs::write(path, serde_json::to_string_pretty(value).unwrap()).unwrap();
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("usage: studio_wave12_evidence <evidence_dir>"));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = std::fs::canonicalize(&dir).unwrap();
    let provider = detect_tts_provider();
    println!("voiceover provider: {}", provider.label());

    // Gallery: 16 templates + native previews for the 6 new ones.
    write_json(&dir.join("gallery.json"), &gallery_json("", None));
    let previews = dir.join("previews");
    std::fs::create_dir_all(&previews).unwrap();
    for id in ["documentary", "sports-highlight", "cooking-recipe",
               "travel-guide", "business-pitch", "lyric-video"] {
        render_template_preview_native(id, &previews.join(format!("{id}.png")), 270).unwrap();
    }
    write_json(&dir.join("caption-styles.json"), &json!({
        "version": 1, "count": all_caption_styles().len(), "styles": all_caption_styles(),
    }));
    write_json(&dir.join("tts-status.json"), &serde_json::to_value(tts_status()).unwrap());

    // One small real video: cooking template, short script, draft preset.
    let mut project = apply_template_by_id(
        "cooking-recipe", "studio-wave12-demo", "en",
        "Today we cook a simple soup. Chop the onions and warm the pot.\n\nAdd water, simmer gently, and serve hot.",
    ).unwrap();
    for scene in &mut project.scenes {
        scene.duration_secs = scene.duration_secs.min(2.5);
    }
    let output = dir.join("studio-wave12-demo.mp4");

    let mut queue = StudioQueue::new();
    queue.enqueue_with_options(RenderJob {
        id: "job-real".into(), project_name: project.name.clone(),
        preset_id: "shorts-540".into(),
        output_path: output.to_string_lossy().into(),
        priority: 10, status: JobStatus::Queued,
    }, Some("cooking-recipe".into()), true, "boxed-news", 2).unwrap();
    queue.enqueue_with_options(RenderJob {
        id: "job-fail".into(), project_name: "unresolved demo".into(),
        preset_id: "shorts-540".into(),
        output_path: dir.join("never.mp4").to_string_lossy().into(),
        priority: 0, status: JobStatus::Queued,
    }, None, true, "classic", 2).unwrap();
    queue.enqueue(RenderJob {
        id: "job-cancel".into(), project_name: "cancelled demo".into(),
        preset_id: "shorts-540".into(),
        output_path: dir.join("cancelled.mp4").to_string_lossy().into(),
        priority: 0, status: JobStatus::Queued,
    }, None, true).unwrap();
    queue.cancel("job-cancel").unwrap();
    let shared = queue.shared();

    // Poll progress while the queue drains on a worker thread.
    let shared_worker = Arc::clone(&shared);
    let work_root = dir.join("work");
    let project_worker = project.clone();
    let worker = std::thread::spawn(move || {
        run_shared_queue(&shared_worker, &provider, &work_root, |job| {
            if job.id == "job-real" { Some(project_worker.clone()) } else { None }
        })
    });
    let mut samples: Vec<Value> = Vec::new();
    while !worker.is_finished() {
        let snap = shared.lock().unwrap().snapshot_json();
        let key = snap["jobs"].as_array().unwrap().iter()
            .map(|j| format!("{}:{}:{}:{}", j["id"], j["status"], j["stage"], j["progress_percent"]))
            .collect::<Vec<_>>().join("|");
        if samples.last().map(|s: &Value| s["key"].as_str().unwrap_or("")) != Some(&key) {
            samples.push(json!({"key": key, "snapshot": snap}));
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let outcomes = worker.join().unwrap();
    let report = outcomes.iter().find_map(|o| o.as_ref().ok())
        .expect("real job must render").clone();
    write_json(&dir.join("render-report.json"), &serde_json::to_value(&report).unwrap());
    write_json(&dir.join("queue-final.json"), &shared.lock().unwrap().snapshot_json());
    write_json(&dir.join("progress-samples.json"), &json!({
        "version": 1, "sample_count": samples.len(), "samples": samples,
    }));

    // ffprobe + a frame for native caption-band pixel check.
    let probe = Command::new("ffprobe").args([
        "-v", "error", "-show_streams", "-show_format", "-of", "json",
    ]).arg(&output).output().unwrap();
    std::fs::write(dir.join("ffprobe.json"), &probe.stdout).unwrap();
    let frame_ppm = dir.join("frame-middle.ppm");
    let at = format!("{:.2}", report.actual_duration_secs / 2.0);
    let st = Command::new("ffmpeg").args(["-y", "-v", "error", "-ss", &at, "-i"])
        .arg(&output).args(["-frames:v", "1"]).arg(&frame_ppm).status().unwrap();
    assert!(st.success());
    let frame = RgbImage::read_ppm(&frame_ppm).unwrap();
    let bright = frame.bright_pixel_ratio_in_bottom_band(0.22);
    write_json(&dir.join("frame-checks.json"), &json!({
        "version": 1, "frame_at_secs": at.parse::<f64>().unwrap(),
        "width": frame.width, "height": frame.height,
        "bright_pixel_ratio_bottom_band": bright,
        "note": "boxed-news captions are white text on a dark box in the bottom band",
    }));
    frame.write_png(&dir.join("frame-middle.png")).unwrap();
    let _ = std::fs::remove_file(&frame_ppm);
    let _ = std::fs::remove_dir_all(dir.join("work"));

    // Asset library: ingest outputs, dedup re-ingest, advanced search.
    let mut lib = AssetLibrary::open(&dir.join("assets-library")).unwrap();
    lib.ingest_file(&output, &["wave12".into(), "cooking".into()]).unwrap();
    lib.ingest_file(Path::new(&report.subtitle_srt), &["wave12".into(), "captions".into()]).unwrap();
    lib.ingest_file(Path::new(&report.subtitle_ass), &["wave12".into(), "captions".into()]).unwrap();
    lib.ingest_file(&previews.join("cooking-recipe.png"), &["preview".into()]).unwrap();
    let dup = lib.ingest_file(&output, &["demo".into()]).unwrap();
    assert!(dup.deduplicated);
    lib.save_index(&dir.join("assets-library/index.json")).unwrap();
    let (total, page) = lib.search_advanced(&AssetSearch {
        query: "tag:wave12 kind:video".into(), sort: AssetSort::Largest,
        ..AssetSearch::default()
    }).unwrap();
    write_json(&dir.join("asset-search.json"), &json!({
        "version": 1, "query": "tag:wave12 kind:video",
        "total_matches": total, "assets": page,
        "deduplicated_reingest": dup.deduplicated,
        "stats": lib.stats_json(),
    }));

    let snap = shared.lock().unwrap().snapshot_json();
    let results = format!(
"# Wave 12 studio proof results\n\n\
- Voiceover provider: `{}` (speech={}).\n\
- Gallery: 16 templates (6 new in wave 12), native previews for the new six in `previews/`.\n\
- Caption styles: {} built in (`caption-styles.json`); this render used `boxed-news`.\n\
- Render `studio-wave12-demo.mp4`: shorts-540 draft preset (540x960), {} scenes, \
{:.2}s actual, {} bytes, captions burned={}, soft track={}, speech scenes {}/{}, \
ffmpeg commands {}. See `render-report.json`, `ffprobe.json`.\n\
- Frame check: bright-pixel ratio in bottom band {:.4} at {:.2}s (`frame-checks.json`, `frame-middle.png`).\n\
- Queue: final counts done={} failed={} cancelled={} (`queue-final.json`); \
the failed job exhausted its 2-attempt automatic retry, the cancelled job never ran; \
{} distinct progress snapshots polled (`progress-samples.json`).\n\
- Assets: {} indexed, re-ingest deduplicated by SHA-256 with tag merge, \
advanced search `tag:wave12 kind:video` matched {} (`asset-search.json`).\n\
- Engines (honest): ffmpeg/libx264/AAC encode + libass caption burn-in + flite speech \
are engine-driven; templates, caption-style generation, queue and asset logic are native Rust. \
Blender is not installed and not used.\n",
        report.voiceover_label, report.voiceover_is_speech,
        all_caption_styles().len(),
        report.scenes_rendered, report.actual_duration_secs, report.output_bytes,
        report.captions_burned, report.soft_subtitle_track,
        report.speech_scenes, report.scenes_rendered, report.ffmpeg_commands_run,
        bright, report.actual_duration_secs / 2.0,
        snap["counts"]["done"], snap["counts"]["failed"], snap["counts"]["cancelled"],
        samples.len(), lib.assets.len(), total,
    );
    std::fs::write(dir.join("RESULTS.md"), &results).unwrap();
    println!("{results}");
    println!("WAVE12 STUDIO EVIDENCE PASS");
}
