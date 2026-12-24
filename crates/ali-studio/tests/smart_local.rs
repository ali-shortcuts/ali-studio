//! Smart-local round integration: contact sheet, dHash duplicates,
//! auto chapters, highlight reel and filler removal on synthetic
//! three-scene media. Deterministic rules only — no AI/weights.

use ali_studio::smart_local::*;
use std::path::PathBuf;
use std::process::Command;

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-smart-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make_src(d: &PathBuf) -> PathBuf {
    // 12s: red+loud tone | blue+silence | green+loud tone.
    let src = d.join("src.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error",
            "-f", "lavfi", "-i", "color=red:size=640x360:rate=30:duration=4",
            "-f", "lavfi", "-i", "color=blue:size=640x360:rate=30:duration=4",
            "-f", "lavfi", "-i", "color=green:size=640x360:rate=30:duration=4",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=4",
            "-f", "lavfi", "-i", "anullsrc=r=44100:cl=stereo",
            "-f", "lavfi", "-i", "sine=frequency=880:duration=4",
            "-filter_complex",
            "[0:v][1:v][2:v]concat=n=3:v=1:a=0[v];\
             [3:a]atrim=0:4[a1];[4:a]atrim=0:4[a2];[5:a]atrim=0:4[a3];\
             [a1][a2][a3]concat=n=3:v=0:a=1[a]",
            "-map", "[v]", "-map", "[a]",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
            src.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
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
fn smart_local_end_to_end() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("e2e");
    let src = make_src(&d);
    let src_s = src.to_string_lossy().into_owned();

    // Scene + silence measurement.
    let cuts = scene_times(&src, 0.4).unwrap();
    assert!(cuts.iter().any(|&t| (3500..4500).contains(&t)), "cuts {cuts:?}");
    assert!(cuts.iter().any(|&t| (7500..8500).contains(&t)), "cuts {cuts:?}");
    let sil = silence_intervals(&src, -35.0, 400).unwrap();
    assert!(
        sil.iter().any(|iv| iv.start_ms < 5000 && iv.end_ms > 7000),
        "silences {sil:?}"
    );

    // Contact sheet interval grid.
    let sheet = d.join("sheet.png");
    let r = contact_sheet(&ContactSheetRequest {
        source: src_s.clone(),
        output: sheet.to_string_lossy().into_owned(),
        mode: "interval".into(),
        count: 6,
        cols: 3,
        thumb_width: 320,
        scene_threshold: 0.4,
        timestamps: true,
        font_path: None,
    })
    .unwrap();
    assert_eq!((r.tiles, r.cols, r.rows), (6, 3, 2));
    assert_eq!((r.width, r.height), (960, 360));

    // Scene strip.
    let strip = d.join("strip.png");
    let r = contact_sheet(&ContactSheetRequest {
        source: src_s.clone(),
        output: strip.to_string_lossy().into_owned(),
        mode: "scenes".into(),
        count: 12,
        cols: 0,
        thumb_width: 160,
        scene_threshold: 0.4,
        timestamps: false,
        font_path: None,
    })
    .unwrap();
    assert!(r.tiles >= 3, "scene tiles {}", r.tiles);
    assert_eq!(r.rows, 1);

    // Duplicates: exact copy pairs, different clip does not.
    let copy = d.join("copy.mp4");
    std::fs::copy(&src, &copy).unwrap();
    let other = d.join("other.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-v", "error", "-f", "lavfi",
            "-i", "testsrc2=size=640x360:rate=30:duration=12",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", other.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
    let dup = find_duplicates(
        &[
            src_s.clone(),
            copy.to_string_lossy().into_owned(),
            other.to_string_lossy().into_owned(),
        ],
        5,
        10.0,
    )
    .unwrap();
    assert_eq!(dup.pairs.len(), 1, "pairs {:?}", dup.pairs);
    assert_eq!(dup.pairs[0].verdict, "duplicate");
    assert_eq!(dup.groups, vec![vec![0, 1]]);

    // Auto chapters: silence ends ~8s on the green cut.
    let ch = auto_chapters(&src, 3_000, 0.4).unwrap();
    assert!(ch.chapters.len() >= 2, "chapters {:?}", ch.chapters);
    assert!(ch.youtube_text.starts_with("0:00 Chapter 1"));

    // Highlight: 4s target from 4s segments, rendered + verified.
    let reel = d.join("reel.mp4");
    let h = highlight_reel(&HighlightRequest {
        source: src_s.clone(),
        output: Some(reel.to_string_lossy().into_owned()),
        target_ms: 4_000,
        segment_ms: 4_000,
        face_boxes: vec![FaceBox { start_ms: 8_000, end_ms: 12_000, area_permille: 200 }],
        scene_threshold: 0.4,
    })
    .unwrap();
    assert_eq!(h.segments.iter().filter(|s| s.selected).count(), 1);
    assert_eq!(h.verified, Some(true));
    let measured = h.measured_ms.unwrap();
    assert!((3500..4500).contains(&measured), "reel {measured}ms");

    // Filler removal en + transliterated fa, rendered (English-only product).
    let clean = d.join("clean.mp4");
    let words = vec![
        WordTiming { start_ms: 0, end_ms: 900, text: "Hello".into() },
        WordTiming { start_ms: 1000, end_ms: 1300, text: "um".into() },
        WordTiming { start_ms: 1400, end_ms: 2400, text: "world".into() },
        WordTiming { start_ms: 8000, end_ms: 8900, text: "salam".into() },
        WordTiming { start_ms: 9000, end_ms: 9300, text: "am".into() },
        WordTiming { start_ms: 9400, end_ms: 10400, text: "donya".into() },
    ];
    let f = filler_removal(&FillerRequest {
        source: src_s.clone(),
        output: Some(clean.to_string_lossy().into_owned()),
        words,
        duration_ms: None,
        pad_ms: 80,
        max_gap_ms: Some(1_000),
        remove_fillers: true,
    })
    .unwrap();
    assert_eq!(f.removed_fillers.len(), 2);
    assert_eq!(f.cleaned_text, "Hello world salam donya");
    assert_eq!(f.verified, Some(true));
    assert!(f.kept_ms < 6_000, "kept {}ms of 12000", f.kept_ms);

    // No word timings = named refusal, never invented.
    let e = filler_removal(&FillerRequest {
        source: src_s,
        output: None,
        words: vec![],
        duration_ms: Some(12_000),
        pad_ms: 80,
        max_gap_ms: None,
        remove_fillers: true,
    })
    .unwrap_err();
    assert_eq!(e.mcp_kind(), "unsupported");
}
