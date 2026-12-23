//! Real-render wiring: shorts / talking-head / transcript-edit /
//! rank-clips with `execute_real: true` produce verified MP4s from
//! synthetic media + caller transcript. Default plan mode unchanged.

use ali_studio::rust_form::autoclip::{run_rank_clips, RankClipsRequest};
use ali_studio::rust_form::shorts::{run_shorts, ShortsRequest};
use ali_studio::rust_form::talking_head::{run_talking_head, TakeCandidate, TalkingHeadRequest, Word};
use ali_studio::rust_form::transcript_edit::{run_transcript_edit, TranscriptEditRequest};
use ali_studio::rust_form::{TimeRangeMs, TranscriptSegment};
use std::path::PathBuf;
use std::process::Command;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!(
        "ali-studio-real-render-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn fixture(d: &PathBuf) -> PathBuf {
    let input = d.join("src.mp4");
    let st = Command::new("ffmpeg")
        .args([
            "-y", "-f", "lavfi", "-i", "testsrc=duration=8:size=640x360:rate=30",
            "-f", "lavfi", "-i", "sine=frequency=440:duration=8",
            "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
            "-c:a", "aac", input.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
    input
}

fn seg(s: u64, e: u64, t: &str) -> TranscriptSegment {
    let mut x = TranscriptSegment::new(s, e, t).unwrap();
    x.speech_ms = Some(e - s);
    x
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
fn real_render_all_four_shapes() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir("all");
    let src = fixture(&d);
    let sp = Some(src.to_string_lossy().into_owned());

    // shorts: 2 vertical clips, captioned, loudnorm
    let r = run_shorts(ShortsRequest {
        segments: vec![seg(0, 3000, "hello shorts"), seg(4000, 7000, "second clip")],
        src_w: 640, src_h: 360, preset: "shorts".into(), take: 2, cue_count: 2,
        execute_real: true, source_path: sp.clone(),
        output_dir: Some(d.join("shorts").to_string_lossy().into_owned()),
        output_path: None, work_dir: None, karaoke_words: vec![], face_track: vec![],
    }).unwrap();
    assert_eq!(r.outputs.len(), 2);
    for o in &r.outputs {
        assert!(o.verified, "{o:?}");
        assert_eq!((o.width, o.height), (1080, 1920));
        assert!((o.duration_ms as i64 - 3000).abs() <= 350, "{o:?}");
        let l = o.loudness_lufs.expect("loudness measured");
        assert!((l + 14.0).abs() <= 2.5, "loudness {l}");
        assert!(PathBuf::from(&o.path).is_file());
    }

    // talking-head: best takes -> one vertical reel
    let r = run_talking_head(TalkingHeadRequest {
        src_w: 640, src_h: 360,
        words: vec![
            Word::new(200, 800, "hello").unwrap(),
            Word::new(900, 1600, "world").unwrap(),
            Word::new(4200, 4800, "again").unwrap(),
            Word::new(4900, 5600, "now").unwrap(),
        ],
        takes: vec![
            TakeCandidate { sentence_idx: 0, start_ms: 200, end_ms: 1600, word_count: 2 },
            TakeCandidate { sentence_idx: 0, start_ms: 200, end_ms: 800, word_count: 1 },
            TakeCandidate { sentence_idx: 1, start_ms: 4200, end_ms: 5600, word_count: 2 },
        ],
        style: "clean".into(), approved: true,
        execute_real: true, source_path: sp.clone(),
        output_path: Some(d.join("reel.mp4").to_string_lossy().into_owned()),
        work_dir: None,
    }).unwrap();
    assert_eq!(r.outputs.len(), 1);
    let o = &r.outputs[0];
    assert!(o.verified, "{o:?}");
    assert_eq!((o.width, o.height), (1080, 1920));
    // (1600+200)-(200-100) + (5600+200)-(4200-100) = 1700+1700
    assert!((o.duration_ms as i64 - 3400).abs() <= 350, "{o:?}");
    assert!(o.loudness_lufs.is_some());

    // transcript-edit: EDL keep 0,2 -> concat + captions, measured
    let r = run_transcript_edit(TranscriptEditRequest {
        project: "demo".into(), duration_ms: 8000,
        segments: vec![seg(0, 2000, "first part"), seg(2500, 4000, "drop me"), seg(5000, 7000, "last part")],
        keep: vec![0, 2], cue_count: 2, rendered_ms: None, scene_cuts_ms: vec![],
        execute_real: true, source_path: sp.clone(),
        output_path: Some(d.join("edit.mp4").to_string_lossy().into_owned()),
        work_dir: None, vertical: false,
    }).unwrap();
    assert_eq!(r.outputs.len(), 1);
    let o = &r.outputs[0];
    assert!(o.verified, "{o:?}");
    assert!((o.duration_ms as i64 - 4000).abs() <= 350, "{o:?}");
    assert_eq!(o.height, 360);

    // rank-clips micro: selected rendered vertical
    let r = run_rank_clips(RankClipsRequest {
        scene_cuts_ms: vec![4000],
        kept: vec![TimeRangeMs::new(0, 8000).unwrap()],
        total_ms: 8000, profile: "micro".into(),
        speech_density: vec![0.95, 0.95],
        execute_real: true, source_path: sp.clone(),
        output_dir: Some(d.join("ranked").to_string_lossy().into_owned()),
        output_path: None, work_dir: None,
    }).unwrap();
    assert!(!r.selected.is_empty());
    assert_eq!(r.outputs.len(), r.selected.len());
    for o in &r.outputs {
        assert!(o.verified, "{o:?}");
        assert_eq!((o.width, o.height), (1080, 1920));
    }
}

#[test]
fn real_render_refusals_and_plan_default() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    // plan default: no outputs, no media touched
    let r = run_shorts(ShortsRequest {
        segments: vec![seg(0, 3000, "x")],
        src_w: 640, src_h: 360, preset: "shorts".into(), take: 1, cue_count: 1,
        execute_real: false, source_path: None, output_dir: None,
        output_path: None, work_dir: None, karaoke_words: vec![], face_track: vec![],
    }).unwrap();
    assert!(r.outputs.is_empty());
    // execute_real without source refuses input (transcribe not faked)
    let e = run_shorts(ShortsRequest {
        segments: vec![seg(0, 3000, "x")],
        src_w: 640, src_h: 360, preset: "shorts".into(), take: 1, cue_count: 1,
        execute_real: true, source_path: None, output_dir: None,
        output_path: None, work_dir: None, karaoke_words: vec![], face_track: vec![],
    }).unwrap_err();
    assert_eq!(e.mcp_kind(), "input");
    assert!(e.message().contains("transcribe is Unsupported"), "{}", e.message());
}
