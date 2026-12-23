//! Perf/cache integration: disk cache hits (thumbnail, waveform,
//! scopes, proxy, nested-sequence render cache) measured with
//! real ffmpeg, plus the large-project stress test (500 clips /
//! 100 media: save/load/render-plan timings). One test fn because
//! ALI_STUDIO_CACHE is process-global env.

use ali_studio::project_file::{AliProject, MediaEntry};
use ali_studio::{
    Clip, FfmpegEngine, Project, RationalTime, RenderProgress, RenderRequest,
    TimeRange, Timeline, TimelineItem, Track, TrackKind, VideoEngine,
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-perf-cache-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn clip_file() -> PathBuf {
    let p = dir().join("src.mp4");
    if !p.is_file() {
        let st = Command::new("ffmpeg")
            .args([
                "-y", "-f", "lavfi", "-i",
                "color=red:duration=2:size=640x360:rate=30",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=2",
                "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                "-c:a", "aac", p.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
    }
    p
}

fn mkclip(name: &str, src: PathBuf, frames: i64) -> Clip {
    Clip {
        name: name.into(),
        source: src,
        source_range: TimeRange {
            start: RationalTime { value: 0, rate: 30 },
            duration: RationalTime { value: frames, rate: 30 },
        },
        available_range: Some(TimeRange {
            start: RationalTime { value: 0, rate: 30 },
            duration: RationalTime { value: frames, rate: 30 },
        }),
        ..Default::default()
    }
}

// Bare CI runners have no ffmpeg/ffprobe: these are real-render
// integration tests, so skip gracefully there instead of failing
// on a missing external engine. Set UNIFIED_REQUIRE_FFMPEG=1 to
// force-run (and fail honestly) where the engines must exist.
fn ffmpeg_tools_available() -> bool {
    if std::env::var("UNIFIED_REQUIRE_FFMPEG").is_ok_and(|v| v == "1") {
        return true;
    }
    ["ffmpeg", "ffprobe"].iter().all(|tool| {
        std::process::Command::new(tool)
            .arg("-version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    })
}

#[tokio::test]
async fn cache_hits_and_large_project_stress() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let cache_root = dir().join("cache");
    let _ = std::fs::remove_dir_all(&cache_root);
    std::env::set_var("ALI_STUDIO_CACHE", &cache_root);
    let src = clip_file();

    // Thumbnail: cold import stores, warm import (thumb dir wiped)
    // must restore from cache.
    let thumbs = dir().join("thumbs");
    let t0 = Instant::now();
    let item = ali_studio::media::import_media(&src, Some(&thumbs)).unwrap();
    let cold_thumb = t0.elapsed();
    assert!(item.thumbnail_path.is_some());
    std::fs::remove_dir_all(&thumbs).unwrap();
    let t0 = Instant::now();
    let item2 = ali_studio::media::import_media(&src, Some(&thumbs)).unwrap();
    let warm_thumb = t0.elapsed();
    assert!(item2
        .thumbnail_path
        .as_ref()
        .map(|p| PathBuf::from(p).is_file())
        .unwrap_or(false));
    let stats = ali_studio::cache::cache_stats();
    assert!(
        stats.by_kind.iter().any(|(k, n, _)| k == "thumbnails" && *n >= 1),
        "thumbnail cache entry missing: {stats:?}"
    );

    // Waveform: identical peaks, second call served from cache.
    let t0 = Instant::now();
    let w1 = ali_studio::media::waveform_peaks(&src, 512).unwrap();
    let cold_wave = t0.elapsed();
    let t0 = Instant::now();
    let w2 = ali_studio::media::waveform_peaks(&src, 512).unwrap();
    let warm_wave = t0.elapsed();
    assert_eq!(w1.peaks, w2.peaks);

    // Scopes: second call is a labelled cache hit.
    let scopes_dir = dir().join("scopes");
    let s1 = ali_studio::color_audio::scopes(&src, 500, &scopes_dir).unwrap();
    assert!(!s1.cache_hit);
    let t0 = Instant::now();
    let s2 = ali_studio::color_audio::scopes(&src, 500, &scopes_dir).unwrap();
    let warm_scopes = t0.elapsed();
    assert!(s2.cache_hit, "second scopes call must hit cache");
    assert_eq!(s1.y_avg, s2.y_avg);

    // Proxy: second generation labelled cache hit.
    let proxies = dir().join("proxies");
    let p1 = ali_studio::media::make_proxy(&src, &proxies).unwrap();
    assert!(!p1.label.contains("cache hit"), "{}", p1.label);
    let p2 = ali_studio::media::make_proxy(&src, &proxies).unwrap();
    assert!(p2.label.contains("cache hit"), "{}", p2.label);
    assert_eq!(p2.height, 540);

    // Render cache: nested sequence rendered once, second render
    // of the unchanged project reports a cache hit via progress.
    let seq = Timeline {
        fps: 30,
        tracks: vec![Track {
            kind: TrackKind::Video,
            name: "V1".into(),
            items: vec![TimelineItem::Clip(mkclip("inner", src.clone(), 30))],
            ..Default::default()
        }],
        markers: vec![],
    };
    let mut outer_clip = mkclip("outer", PathBuf::from("unused.mp4"), 30);
    outer_clip.sequence_ref = Some("intro".into());
    let mut project = Project {
        name: "cache-render".into(),
        timeline: Timeline {
            fps: 30,
            tracks: vec![Track {
                kind: TrackKind::Video,
                name: "V1".into(),
                items: vec![TimelineItem::Clip(outer_clip)],
                ..Default::default()
            }],
            markers: vec![],
        },
        ..Default::default()
    };
    project.sequences.insert("intro".into(), seq);
    let steps = Arc::new(Mutex::new(Vec::<String>::new()));
    let render = |out: &str, steps: Arc<Mutex<Vec<String>>>| {
        let project = project.clone();
        let output = dir().join(out);
        async move {
            let cb_steps = steps.clone();
            FfmpegEngine
                .render(RenderRequest {
                    project,
                    output: output.clone(),
                    progress: Some(Arc::new(move |p: RenderProgress| {
                        cb_steps.lock().unwrap().push(p.step);
                    })),
                    cancel: None,
                })
                .await
                .unwrap();
            output
        }
    };
    let t0 = Instant::now();
    render("nested1.mp4", steps.clone()).await;
    let cold_render = t0.elapsed();
    steps.lock().unwrap().clear();
    let t0 = Instant::now();
    render("nested2.mp4", steps.clone()).await;
    let warm_render = t0.elapsed();
    assert!(
        steps
            .lock()
            .unwrap()
            .iter()
            .any(|s| s.contains("render cache hit")),
        "second nested render must hit render cache: {:?}",
        steps.lock().unwrap()
    );

    // Large project stress: 100 media entries, 500 clips
    // (2 video + 2 audio tracks, inside render limits).
    let mut tracks = Vec::new();
    for (kind, name, per) in [
        (TrackKind::Video, "V1", 200usize),
        (TrackKind::Video, "V2", 100),
        (TrackKind::Audio, "A1", 100),
        (TrackKind::Audio, "A2", 100),
    ] {
        let items = (0..per)
            .map(|i| {
                TimelineItem::Clip(mkclip(
                    &format!("{name}-{i}"),
                    dir().join(format!("media-{}.mp4", i % 100)),
                    30,
                ))
            })
            .collect();
        tracks.push(Track {
            kind,
            name: name.into(),
            items,
            ..Default::default()
        });
    }
    let big = Project {
        name: "stress-500".into(),
        timeline: Timeline { fps: 30, tracks, markers: vec![] },
        ..Default::default()
    };
    let media: Vec<MediaEntry> = (0..100)
        .map(|i| MediaEntry {
            path: dir().join(format!("media-{i}.mp4")).to_string_lossy().into_owned(),
            kind: "video".into(),
            duration_ms: Some(2000),
            detail: "640x360".into(),
            proxy_path: None,
            thumbnail_path: None,
        })
        .collect();
    let mut ap = AliProject::new(big);
    ap.media = media;
    let proj_path = dir().join("stress.aliproject");
    let t0 = Instant::now();
    ap.save(&proj_path).unwrap();
    let save_ms = t0.elapsed().as_millis();
    let t0 = Instant::now();
    let loaded = AliProject::load(&proj_path).unwrap();
    let load_ms = t0.elapsed().as_millis();
    let clip_count: usize = loaded
        .project
        .timeline
        .tracks
        .iter()
        .map(|t| t.items.len())
        .sum();
    assert_eq!(clip_count, 500);
    assert_eq!(loaded.media.len(), 100);
    // Render-plan timing: duration + sequence graph + chapters +
    // render-cache key over the whole 500-clip project.
    let t0 = Instant::now();
    let dur = loaded.project.timeline.duration_seconds();
    ali_studio::timeline_pro::check_sequence_graph(&loaded.project).unwrap();
    let _key = ali_studio::cache::render_cache_key(&loaded.project);
    let plan_ms = t0.elapsed().as_millis();
    assert!(dur > 0.0);
    // Regression ceilings (labelled, generous for CI machines).
    assert!(save_ms < 5000, "save {save_ms} ms");
    assert!(load_ms < 5000, "load {load_ms} ms");
    assert!(plan_ms < 5000, "plan {plan_ms} ms");

    eprintln!(
        "perf-cache timings: thumb cold {cold_thumb:?} warm {warm_thumb:?}; \
         waveform cold {cold_wave:?} warm {warm_wave:?}; scopes warm {warm_scopes:?}; \
         nested render cold {cold_render:?} warm {warm_render:?}; \
         stress save {save_ms} ms load {load_ms} ms plan {plan_ms} ms"
    );

    // Clear removes everything and reports it.
    let report = ali_studio::cache::clear_cache(None).unwrap();
    assert!(report.removed_entries >= 5, "{report:?}");
    assert_eq!(ali_studio::cache::cache_stats().entries, 0);
    std::env::remove_var("ALI_STUDIO_CACHE");
}
