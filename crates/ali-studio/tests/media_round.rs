//! Media round: real media bin import + thumbnail, waveform peaks
//! (PCM decode in Rust), markers -> YouTube chapters + embedded
//! MP4 chapters, 540p proxy, relink missing media, add-to-timeline.
//! Synthetic media only, no weights.

use ali_studio::media::*;
use ali_studio::project_file::AliProject;
use ali_studio::{Project, Timeline};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-media-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let st = Command::new("ffmpeg").args(args).status().unwrap();
    assert!(st.success(), "ffmpeg {args:?}");
}

fn src_mp4(d: &PathBuf) -> PathBuf {
    let src = d.join("clip.mp4");
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=size=1280x720:rate=30:duration=4",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
        "-af", "volume=3.0",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-shortest", src.to_str().unwrap(),
    ]);
    src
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

#[test]
fn media_import_waveform_proxy_chapters_relink() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("main");
    let src = src_mp4(&d);
    let thumbs = d.join("thumbs");

    // Import: measured metadata + thumbnail file.
    let mut item = import_media(&src, Some(&thumbs)).unwrap();
    assert_eq!(item.kind, "video");
    assert_eq!(item.width, Some(1280));
    assert_eq!(item.height, Some(720));
    assert!((item.duration_ms as i64 - 4000).abs() < 300, "{}", item.duration_ms);
    assert!(item.has_audio);
    let thumb = item.thumbnail_path.clone().expect("thumbnail written");
    assert!(PathBuf::from(&thumb).exists());
    // Missing file refuses, never invented.
    assert!(import_media(&d.join("nope.mp4"), None).is_err());

    // Waveform: peaks from real PCM decode; sine at 0.5 volume.
    let w = waveform_peaks(&src, 64).unwrap();
    assert_eq!(w.peaks.len(), 64);
    let peak = w.peaks.iter().cloned().fold(0.0f32, f32::max);
    assert!(peak > 0.3 && peak <= 1.0, "peak {peak}");
    assert!(w.peak_dbfs < 0.0 && w.peak_dbfs > -20.0, "{}", w.peak_dbfs);
    assert!(level_dbfs_at(&w, 1000) > -20.0);

    // Audio-only import + video-only waveform refusal.
    let wav = d.join("tone.wav");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i",
        "sine=frequency=220:duration=2", wav.to_str().unwrap()]);
    let audio = import_media(&wav, Some(&thumbs)).unwrap();
    assert_eq!(audio.kind, "audio");
    assert!(audio.thumbnail_path.is_some(), "waveform thumb");
    let silent = d.join("silent.mp4");
    ffmpeg(&["-y", "-v", "error", "-f", "lavfi", "-i",
        "color=c=red:size=320x240:rate=30:duration=1",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", silent.to_str().unwrap()]);
    assert!(waveform_peaks(&silent, 32).is_err(), "no audio refuses");

    // Proxy: verified 540p, labelled, toggle resolution honest.
    let proxy = make_proxy(&src, &d.join("proxies")).unwrap();
    assert_eq!(proxy.height, 540);
    assert!(PathBuf::from(&proxy.proxy_path).exists());
    item.proxy_path = Some(proxy.proxy_path.clone());
    assert_eq!(item.resolve_source(true).1, "proxy-540p");
    assert_eq!(item.resolve_source(false).1, "original");
    assert!(make_proxy(&wav, &d.join("proxies")).is_err(), "audio proxy refuses");

    // Timeline: add video + audio, markers, chapters.
    let mut project = Project { name: "media".into(), timeline: Timeline::new(30), ..Default::default() };
    let (vt, _) = add_to_timeline(&mut project, &item).unwrap();
    let (at, _) = add_to_timeline(&mut project, &audio).unwrap();
    assert_ne!(vt, at);
    assert_eq!(project.timeline.clip_count(), 2);
    add_marker(&mut project, 0, "Intro").unwrap();
    add_marker(&mut project, 60, "Middle").unwrap();
    let yt = youtube_chapters_text(&project).unwrap();
    assert!(yt.starts_with("0:00 Intro\n0:02 Middle"), "{yt}");

    // Embed chapters into MP4, verified inside embed_chapters.
    let chaptered = d.join("chaptered.mp4");
    let n = embed_chapters(&src, &chaptered, &project).unwrap();
    assert_eq!(n, 2);
    assert!(chaptered.exists());

    // Relink: move the source, bin entry goes missing, relink finds it.
    let moved_dir = d.join("moved");
    std::fs::create_dir_all(&moved_dir).unwrap();
    let moved = moved_dir.join("clip.mp4");
    std::fs::rename(&src, &moved).unwrap();
    let mut ap = AliProject::new(project);
    ap.media = vec![item.to_entry(), audio.to_entry()];
    assert_eq!(missing_media(&ap.media).len(), 1);
    let rep = relink_missing(&mut ap.project, &mut ap.media, &moved_dir).unwrap();
    assert_eq!(rep.relinked.len(), 1);
    assert!(rep.still_missing.is_empty());
    assert!(missing_media(&ap.media).is_empty());
    // Clip source updated too.
    let clip_src = &ap.project.timeline.tracks[vt].items[0];
    match clip_src {
        ali_studio::TimelineItem::Clip(c) => assert_eq!(c.source, moved),
        _ => panic!("expected clip"),
    }
    // Project round-trip keeps proxy/thumbnail paths.
    let proj_path = d.join("p.aliproject");
    ap.save(&proj_path).unwrap();
    let back = AliProject::load(&proj_path).unwrap();
    assert_eq!(back.media[0].proxy_path, item.proxy_path);
    assert_eq!(back.media[0].thumbnail_path, item.thumbnail_path);
    assert_eq!(back.project.timeline.markers.len(), 2);
}
