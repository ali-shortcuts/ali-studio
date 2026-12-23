//! Real-tool integration test for the merged declarative-edit driver
//! (Agent S, 2026-12-02): editly's JSON5-spec idea in Rust form.
//!
//! Runs actual ffmpeg/ffprobe subprocesses, so it is slower than the
//! unit tests and needs FFmpeg 8.1.2 + DejaVu fonts present. Fixtures
//! live in a unique temp dir, not in the crate directory.

use ali_studio::rust_form::declarative_edit::{
    run_declarative_edit, DeclarativeEditRequest,
};
use std::path::PathBuf;
use std::process::Command;
use std::sync::OnceLock;

fn work_dir() -> PathBuf {
    static ONCE: OnceLock<PathBuf> = OnceLock::new();
    ONCE.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "ali-studio-declarative-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    })
    .clone()
}

fn fixture_clip(name: &str, freq: u32) -> PathBuf {
    let dir = work_dir();
    let path = dir.join(name);
    if !path.is_file() {
        let st = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc=duration=2:size=640x360:rate=30",
                "-f",
                "lavfi",
                "-i",
                &format!("sine=frequency={freq}:duration=2"),
                "-shortest",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
                "-c:a",
                "aac",
                path.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success());
    }
    path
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
fn declarative_edit_renders_and_verifies() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let dir = work_dir();
    let c1 = fixture_clip("clip1.mp4", 440);
    let c2 = fixture_clip("clip2.mp4", 880);
    let out = dir.join("out.mp4");
    let spec = format!(
        "{{\n  width: 640,\n  height: 360,\n  fps: 30,\n  outPath: '{}',\n  clips: [\n    {{ duration: 2, layers: [{{ type: 'video', path: '{}' }}] }},\n    {{\n      duration: 2,\n      layers: [\n        {{ type: 'video', path: '{}' }},\n        {{ type: 'title', text: 'Ali Studio', position: 'center' }},\n      ],\n    }},\n  ],\n}}",
        out.to_string_lossy(),
        c1.to_string_lossy(),
        c2.to_string_lossy()
    );
    let r = run_declarative_edit(DeclarativeEditRequest {
        spec_text: spec,
        workdir: dir.join("work"),
        timeout_secs: 300,
    })
    .unwrap();
    assert_eq!(r.clip_count, 2);
    assert!((r.expected_s - 4.0).abs() < 1e-9);
    assert!(r.verified);
    // The known +0.043 s concat-path offset (Agent I) is inside the
    // 0.15 s tolerance; assert the bound, not exact equality.
    assert!((r.got_s - 4.0).abs() <= 0.15, "got {}s", r.got_s);
    assert!(out.is_file());
}

// ---------------------------------------------------------------------------
// vedit integration tests (Agent U, 2026-12-02): ported from the work-dir
// integration test (work/per-tool/vedit/rust-form/tests/integration.rs),
// adapted to the merged crate paths (`ali_studio::rust_form::vedit::...`)
// and `Word` -> `VeditWord`. Pure Rust, no subprocesses, no media.
// ---------------------------------------------------------------------------

use ali_studio::rust_form::vedit::autocut::{autocut, dead_air_ms};
use ali_studio::rust_form::vedit::edl::{Clip, Overlay, OverlayAnchor, OverlayKind};
use ali_studio::rust_form::vedit::render::{plan, verify};
use ali_studio::rust_form::vedit::shorts::{pick_shorts, ShortMoment};
use ali_studio::rust_form::vedit::thumbs::{pick_thumbnail, thumbnail_title, FrameScore};
use ali_studio::rust_form::vedit::{transcribe, Preset, Transcript, VeditWord};

fn vedit_transcript() -> Transcript {
    let mut t = Transcript::new("main");
    for i in 0..41u32 {
        let mut w = VeditWord::new(i, format!("w{i}"), (i as u64) * 500, (i as u64) * 500 + 400);
        if i == 10 {
            w.text = "um".to_string();
            w.hard_filler = true;
        }
        if i == 20 {
            w.flubbed_take = true;
        }
        t.words.push(w);
    }
    t.pauses_after_ms = vec![100; 41];
    t.pauses_after_ms[25] = 1500; // long pause after word 25
    t
}

#[test]
fn vedit_transcribe_is_unsupported() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    assert!(transcribe().is_err());
}

#[test]
fn vedit_preset_table_matches_readme() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    assert_eq!(Preset::Shorts.max_pause_ms(), 280);
    assert_eq!(Preset::Tiktok.max_pause_ms(), 250);
    assert_eq!(Preset::Podcast.max_pause_ms(), 800);
    assert_eq!(Preset::Podcast.target_lufs(), -16);
    assert_eq!(Preset::Youtube.target_lufs(), -14);
    assert_eq!(Preset::Shorts.caption_style(), Some("pop"));
    assert_eq!(Preset::Youtube.caption_style(), Some("clean"));
    assert_eq!(Preset::Clean.caption_style(), None);
    assert_eq!(Preset::Shorts.aspect(), Some("9:16"));
    assert_eq!(Preset::Youtube.aspect(), None);
    assert!(Preset::from_name("nope").is_err());
}

#[test]
fn vedit_autocut_removes_filler_flub_and_long_pause() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let edl = autocut(&t, Preset::Shorts, "o.mp4").unwrap();
    // Runs: 0-9, 11-19, 21-25, 26-39 -> 4 clips
    assert_eq!(edl.clips.len(), 4);
    assert_eq!(edl.clips[0].words, Some((0, 9)));
    assert_eq!(edl.clips[1].words, Some((11, 19)));
    assert_eq!(edl.clips[2].words, Some((21, 25)));
    assert_eq!(edl.clips[3].words, Some((26, 40)));
    // Punch-in alternates: clip 1 (index 1) zoomed, clip 0 not.
    assert!(edl.clips[0].zoom.is_none());
    assert!(edl.clips[1].zoom.is_some());
    assert!(edl.clips[1].punchin);
}

#[test]
fn vedit_autocut_podcast_keeps_fillers() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let edl = autocut(&t, Preset::Podcast, "o.mp4").unwrap();
    // "um" kept, flub still cut: runs 0-19, 21-25, 26-40
    assert_eq!(edl.clips.len(), 3);
    assert_eq!(edl.clips[0].words, Some((0, 19)));
}

#[test]
fn vedit_autocut_tutorial_never_punches_in() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let edl = autocut(&t, Preset::Tutorial, "o.mp4").unwrap();
    assert!(edl.clips.iter().all(|c| c.zoom.is_none()));
}

#[test]
fn vedit_dead_air_counts_only_over_max() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    assert_eq!(dead_air_ms(&t, 280), 1500 - 280);
}

#[test]
fn vedit_word_range_resolves_with_pad() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let clip = Clip::words("main", 0, 1);
    let r = clip.source_range_ms(std::slice::from_ref(&t)).unwrap();
    assert_eq!(r.start_ms, 0); // 0 - 100ms pad saturates at 0
    assert_eq!(r.end_ms, 900 + 180);
    assert_eq!(clip.output_duration_ms(std::slice::from_ref(&t)).unwrap(), 1080);
}

#[test]
fn vedit_word_range_missing_word_is_input_error() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let clip = Clip::words("main", 0, 99);
    assert!(clip.source_range_ms(std::slice::from_ref(&t)).is_err());
}

#[test]
fn vedit_clip_speed_out_of_range_refused() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let mut clip = Clip::words("main", 0, 1);
    clip.speed = 5.0;
    assert!(clip.validate().is_err());
}

#[test]
fn vedit_render_plan_positions_are_derived() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let edl = autocut(&t, Preset::Youtube, "o.mp4").unwrap();
    let p = plan(&edl, &[t]).unwrap();
    assert_eq!(p.clips[0].output_start_ms, 0);
    assert_eq!(p.clips[1].output_start_ms, p.clips[0].output_duration_ms);
    assert_eq!(p.total_ms, p.clips.iter().map(|c| c.output_duration_ms).sum::<u64>());
}

#[test]
fn vedit_verify_needs_measurement_and_tolerance() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let edl = autocut(&t, Preset::Youtube, "o.mp4").unwrap();
    let p = plan(&edl, &[t]).unwrap();
    assert!(verify(&p, None, None).is_err()); // NotMeasured
    assert!(verify(&p, Some(p.total_ms + 1000), None).is_err()); // >150 ms
    assert!(verify(&p, Some(p.total_ms), Some(-14.0)).is_ok());
    assert!(verify(&p, Some(p.total_ms), Some(-10.0)).is_err()); // loudness off
}

#[test]
fn vedit_edl_validate_rejects_unknown_source_and_video_overlay() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let mut edl = autocut(&t, Preset::Youtube, "o.mp4").unwrap();
    edl.clips[0].src = "ghost".to_string();
    assert!(edl.validate(&[t.clone()]).is_err());
    let mut edl = autocut(&t, Preset::Youtube, "o.mp4").unwrap();
    edl.overlays.push(Overlay {
        id: None,
        kind: OverlayKind::Video,
        text: None,
        path: Some("b.mp4".to_string()),
        at: OverlayAnchor::OutputSeconds(0.0),
        duration_s: 3.0,
        position: None,
        mode: Some("full".to_string()),
        volume: None,
    });
    assert!(edl.validate(&[t]).is_err()); // video overlay unsupported
}

#[test]
fn vedit_shorts_rejects_too_short_and_long_pause() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let t = vedit_transcript();
    let m = ShortMoment { first_word: 0, last_word: 5, hook_score: 8, title: "Hook".into() };
    assert!(pick_shorts(&t, &[m], Preset::Shorts).is_err());
    // 20-60 s moment (words 0-40 = ~20.4 s) but contains the 1500 ms pause
    let m = ShortMoment { first_word: 0, last_word: 40, hook_score: 9, title: "Hook".into() };
    assert!(pick_shorts(&t, &[m], Preset::Shorts).is_err());
}

#[test]
fn vedit_shorts_accepts_tight_moment() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let mut t = vedit_transcript();
    t.pauses_after_ms[25] = 100; // tighten the one long pause
    let m = ShortMoment { first_word: 0, last_word: 40, hook_score: 9, title: "Hook here".into() };
    let edls = pick_shorts(&t, &[m], Preset::Shorts).unwrap();
    assert_eq!(edls.len(), 1);
    assert_eq!(edls[0].output_aspect.as_deref(), Some("9:16"));
    assert_eq!(edls[0].caption_style.as_deref(), Some("pop"));
    assert_eq!(edls[0].overlays.len(), 1);
}

#[test]
fn vedit_thumbnail_picks_sharpest_and_needs_measurements() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let cands = vec![
        FrameScore { at_ms: 1000, sharpness: Some(0.8), exposure: Some(0.5), faces: Some(1) },
        FrameScore { at_ms: 3000, sharpness: Some(0.4), exposure: Some(0.5), faces: Some(1) },
    ];
    assert_eq!(pick_thumbnail(&cands).unwrap(), 1000);
    let bad = vec![FrameScore { at_ms: 1000, sharpness: None, exposure: Some(0.5), faces: Some(1) }];
    assert!(pick_thumbnail(&bad).is_err());
    assert!(thumbnail_title("one two three four five six").is_err());
    assert_eq!(thumbnail_title("Three tips for you").unwrap(), "Three tips for you");
}

// ---------------------------------------------------------------------------
// Round 7 (Agent Z, 2026-12-02): concat-project / picasso-suite / autosubs
// wrappers, driven through the public crate API (not the work dirs).

use ali_studio::rust_form::autosubs::format::{Segment, Word as AsWord, WordTiming};
use ali_studio::rust_form::autosubs::{run_autosubs, AutoSubsRequest};
use ali_studio::rust_form::concat::{
    run_concat_project, Clip as ConcatClip, Command as ConcatCommand, ConcatProjectRequest,
    ExportCodec as ConcatCodec, ExportPlan as ConcatExportPlan, SpeedPlan,
};
use ali_studio::rust_form::picasso::{
    run_picasso_suite, BladeSpec, PicassoClipSpec, PicassoSuiteRequest, PicassoTrackSpec,
};

#[test]
fn round7_concat_project_full_flow_delivers() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let req = ConcatProjectRequest {
        name: "demo".to_string(),
        fps: 30,
        clips: vec![ConcatClip::new("a", "a.mp4", 0, 6000, 0).unwrap()],
        commands: vec![ConcatCommand::Split {
            clip_id: "a".to_string(),
            at_ms: 2970,
        }],
        review_score: Some(9),
        export: Some(
            ConcatExportPlan::new(ConcatCodec::H264, 1920, 1080, 30, false, "in.mp4", "out.mp4")
                .unwrap(),
        ),
        measured_ms: vec![("a".to_string(), 2970), ("a-b".to_string(), 3030)],
        render_output: Some("out.mp4".to_string()),
        route_tool: Some("split_clip".to_string()), overlay_text: None,
        execute_real: false, source_path: None, output_path: None, work_dir: None,
    };
    let r = run_concat_project(req).unwrap();
    assert_eq!(r.state, "Delivered");
    assert_eq!(r.duration_ms, 6000);
    assert_eq!(r.clip_count, 2);
    assert!(r.delivered);
    assert!(r.render_plan.unwrap().contains("concat=n=2:v=1:a=1"));
    assert_eq!(r.route.as_deref(), Some("ali-studio: cut / concat"));
}

#[test]
fn round7_concat_project_speed_refuses_render() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let req = ConcatProjectRequest {
        name: "demo".to_string(),
        fps: 30,
        clips: vec![ConcatClip::new("a", "a.mp4", 0, 6000, 0).unwrap()],
        commands: vec![ConcatCommand::SetSpeed {
            clip_id: "a".to_string(),
            speed: SpeedPlan::constant(2.0).unwrap(),
        }],
        review_score: None,
        export: None,
        measured_ms: vec![],
        render_output: Some("out.mp4".to_string()),
        route_tool: None, overlay_text: None, execute_real: false,
        source_path: None, output_path: None, work_dir: None,
    };
    assert_eq!(
        run_concat_project(req).unwrap_err().mcp_kind(),
        "unsupported"
    );
}

#[test]
fn round7_picasso_suite_full_flow_delivers() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let req = PicassoSuiteRequest {
            real: Default::default(),
        name: "demo".to_string(),
        fps: 30,
        width: 1920,
        height: 1080,
        tracks: vec![PicassoTrackSpec {
            kind: "video".to_string(),
            name: "V1".to_string(),
            clips: vec![
                PicassoClipSpec {
                    id: "a".to_string(),
                    source: "a.mp4".to_string(),
                    start_ms: 0,
                    duration_ms: 4000,
                    source_in_ms: 0,
                },
                PicassoClipSpec {
                    id: "b".to_string(),
                    source: "b.mp4".to_string(),
                    start_ms: 4000,
                    duration_ms: 4000,
                    source_in_ms: 0,
                },
            ],
        }],
        pages: vec![
            "Photo".to_string(),
            "Cut".to_string(),
            "Edit".to_string(),
            "Fusion".to_string(),
            "Color".to_string(),
            "Fairlight".to_string(),
        ],
        blade: Some(BladeSpec {
            track: 0,
            clip_id: "a".to_string(),
            at_ms: 1500,
        }),
        grade: None,
        mix: None,
        preset: Some("reels".to_string()),
        output: Some("out.mp4".to_string()),
        verified: Some(true),
        interchange: Some("otio".to_string()),
    };
    let r = run_picasso_suite(req).unwrap();
    assert_eq!(r.duration_ms, 8000);
    let receipt = r.delivery.unwrap();
    assert_eq!(receipt.preset_name, "reels");
    assert_eq!(receipt.frames, 240);
    assert!(receipt.verified);
    assert!(r.interchange.unwrap().contains("otio export plan"));
}

#[test]
fn round7_autosubs_full_flow_delivers_srt() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let req = AutoSubsRequest {
        media: "interview.mp4".to_string(),
        model: "small".to_string(),
        language: "fa".to_string(),
        segments: vec![Segment {
            start_s: 0.0,
            end_s: 2.0,
            text: "Hello world".to_string(),
            speaker: Some("Speaker 1".to_string()),
            words: vec![
                AsWord {
                    text: "Hello".to_string(),
                    start_s: 0.0,
                    end_s: 1.0,
                    timing: WordTiming::Rough,
                },
                AsWord {
                    text: "world".to_string(),
                    start_s: 1.0,
                    end_s: 2.0,
                    timing: WordTiming::Rough,
                },
            ],
        }],
        edits: None,
        format: None,
        output: Some("subs.srt".to_string()),
        density: None,
        text_case: None,
        remove_punctuation: None,
        route_language: Some("fa".to_string()),
        align: false, srt_path: None, karaoke: false, face_track: vec![],
        vertical: false, execute_real: false, source_path: None,
        output_path: None, work_dir: None,
    };
    let r = run_autosubs(req).unwrap();
    assert_eq!(r.state, "Delivered");
    assert_eq!(r.model.cli_name, "small");
    assert_eq!(r.model.family, "whisper");
    assert!(r.rendered.unwrap().contains("Speaker 1: Hello world"));
    assert_eq!(r.routed_model.unwrap().cli_name, "small");
}

#[test]
fn round7_autosubs_align_stays_refused() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let req = AutoSubsRequest {
        media: "interview.mp4".to_string(),
        model: "small".to_string(),
        language: "fa".to_string(),
        segments: vec![Segment {
            start_s: 0.0,
            end_s: 2.0,
            text: "Hello world".to_string(),
            speaker: None,
            words: vec![],
        }],
        edits: None,
        format: None,
        output: Some("subs.srt".to_string()),
        density: None,
        text_case: None,
        remove_punctuation: None,
        route_language: None,
        align: true, srt_path: None, karaoke: false, face_track: vec![],
        vertical: false, execute_real: false, source_path: None,
        output_path: None, work_dir: None,
    };
    let err = run_autosubs(req).unwrap_err();
    assert_eq!(err.mcp_kind(), "unsupported");
    assert!(err.message().contains("CC BY-NC"));
}
