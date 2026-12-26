//! Multi-round-10 integration: subtitle editor + colour
//! match/WB + export farm end to end on synthetic media.

use ali_studio::color_match::{run_color_match, ColorMatchRequest};
use ali_studio::export_farm::{run_export_farm, ExportFarmRequest};
use ali_studio::subtitle_editor::{run_subtitle_edit, EditOp, SubtitleEditRequest};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join(format!("ali-studio-mr10-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ffmpeg(args: &[&str]) {
    let out = Command::new("ffmpeg").args(args).output().unwrap();
    assert!(out.status.success(), "ffmpeg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

/// Neutral gradient + sine, optionally warm-cast.
fn clip(path: &Path, cast: bool, secs: u32) {
    let vf = if cast {
        "format=rgb24,colorchannelmixer=rr=1.35:gg=1.0:bb=0.55,format=yuv420p"
    } else {
        "format=yuv420p"
    };
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i",
        &format!("gradients=s=640x360:r=30:d={secs}:seed=42:c0=0x404040:c1=0xC0C0C0:c2=0x808080:c3=0x606060"),
        "-f", "lavfi", "-i", &format!("sine=frequency=440:duration={secs}"),
        "-vf", vf,
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        path.to_str().unwrap(),
    ]);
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
fn white_balance_and_match_reduce_cast() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let cast = d.join("cast.mp4");
    let neutral = d.join("neutral.mp4");
    clip(&cast, true, 3);
    clip(&neutral, false, 3);
    let wb_out = d.join("wb.mp4");
    let r = run_color_match(&ColorMatchRequest {
        action: "white-balance".into(),
        source: Some(cast.display().to_string()),
        output: wb_out.display().to_string(),
        ..Default::default()
    }).unwrap();
    assert!(r.verified, "{r:?}");
    assert!(r.spread_before.unwrap() > 0.2, "cast spread {:?}", r.spread_before);
    assert!(r.spread_after.unwrap() < 0.05, "wb spread {:?}", r.spread_after);

    let match_out = d.join("match.mp4");
    let m = run_color_match(&ColorMatchRequest {
        action: "match".into(),
        source: Some(cast.display().to_string()),
        reference: Some(neutral.display().to_string()),
        output: match_out.display().to_string(),
        skin_protect: 0.8,
        ..Default::default()
    }).unwrap();
    assert!(m.verified);
    assert!(m.mean_delta_after.unwrap() < m.mean_delta_before.unwrap());

    let skin_out = d.join("skin.mp4");
    let s = run_color_match(&ColorMatchRequest {
        action: "skin-protect".into(),
        source: Some(cast.display().to_string()),
        output: skin_out.display().to_string(),
        saturation: 0.4,
        ..Default::default()
    }).unwrap();
    assert!(s.verified);

    let bad = run_color_match(&ColorMatchRequest {
        action: "match".into(),
        source: Some(cast.display().to_string()),
        output: d.join("x.mp4").display().to_string(),
        ..Default::default()
    });
    assert!(bad.is_err(), "match without reference refused");
}

#[test]
fn subtitle_edit_snap_spell_translate() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let media = d.join("speech.mp4");
    // Silence 0-1s, tone 1-3s, silence 3-4s.
    ffmpeg(&[
        "-y", "-v", "error",
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=30:d=4",
        "-f", "lavfi", "-i",
        "aevalsrc='if(between(t\\,1\\,3)\\,sin(2*PI*440*t)*0.8\\,0)':s=44100:d=4",
        "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac", "-shortest",
        media.to_str().unwrap(),
    ]);
    let srt = d.join("in.srt");
    std::fs::write(&srt, "1\n00:00:00,850 --> 00:00:03,150\nhelo world friend\n\n2\n00:00:03,200 --> 00:00:03,900\nسلام دنیا\n").unwrap();
    let out = d.join("out.srt");
    let r = run_subtitle_edit(&SubtitleEditRequest {
        action: "snap".into(),
        input: Some(srt.display().to_string()),
        output: out.display().to_string(),
        media_path: Some(media.display().to_string()),
        ..Default::default()
    }).unwrap();
    assert!(r.snapped >= 1, "{r:?}");
    assert!((r.cues[0].start_ms as i64 - 1000).abs() <= 150, "start {}", r.cues[0].start_ms);

    let spell = run_subtitle_edit(&SubtitleEditRequest {
        action: "spellcheck".into(),
        input: Some(srt.display().to_string()),
        ..Default::default()
    }).unwrap();
    assert!(spell.spell_issues.iter().any(|i| i.word == "helo"));

    let mut dict = BTreeMap::new();
    dict.insert("helo".to_string(), "سلام".to_string());
    dict.insert("world".to_string(), "دنیا".to_string());
    let tr = run_subtitle_edit(&SubtitleEditRequest {
        action: "translate".into(),
        input: Some(srt.display().to_string()),
        dictionary: dict,
        ..Default::default()
    }).unwrap();
    assert!(tr.cues[0].text.contains("سلام"));
    assert_eq!(tr.untranslated, vec!["friend".to_string()]);

    let ed = run_subtitle_edit(&SubtitleEditRequest {
        action: "edit".into(),
        input: Some(srt.display().to_string()),
        ops: vec![
            EditOp { kind: "split".into(), index: 0, at_ms: 2000, ..Default::default() },
            EditOp { kind: "merge".into(), index: 0, ..Default::default() },
            EditOp { kind: "shift".into(), index: -1, delta_ms: 100, ..Default::default() },
        ],
        ..Default::default()
    }).unwrap();
    assert_eq!(ed.cues_out, 2);
    assert_eq!(ed.cues[0].start_ms, 950);
}

#[test]
fn export_farm_packages() {
    if !ffmpeg_tools_available() { eprintln!("skipping: ffmpeg/ffprobe not available"); return; }
    let d = dir();
    let src = d.join("source.mp4");
    clip(&src, false, 4);
    let srt = d.join("caps.srt");
    std::fs::write(&srt, "1\n00:00:00,200 --> 00:00:02,000\nسلام دنیا این یک ویدیوی آزمایشی است\n\n2\n00:00:02,200 --> 00:00:03,800\nhello world video test\n").unwrap();
    let out_dir = d.join("farm");
    let r = run_export_farm(&ExportFarmRequest {
        action: "run".into(),
        source: Some(src.display().to_string()),
        output: out_dir.display().to_string(),
        platforms: vec!["youtube".into(), "shorts".into(), "podcast".into()],
        title: "ویدیوی آزمایشی علی".into(),
        transcript: "سلام دنیا ویدیو آموزش تدوین فیلم سلام ویدیو".into(),
        srt_path: Some(srt.display().to_string()),
        ..Default::default()
    }).unwrap();
    assert_eq!(r.packages.len(), 3);
    assert!(r.verified, "{r:?}");
    assert!(Path::new(&r.manifest).is_file());
    let yt = &r.packages[0];
    assert_eq!((yt.width, yt.height), (1920, 1080));
    assert!(Path::new(&yt.media).is_file());
    assert!(Path::new(&yt.thumbnail).is_file());
    assert_eq!(yt.captions.len(), 2);
    assert!(Path::new(&yt.description_file).is_file());
    assert!(!yt.qc_verdict.is_empty(), "qc auto-check ran");
    assert!(yt.integrated_lufs.is_some(), "loudness measured");
    let shorts = &r.packages[1];
    assert_eq!((shorts.width, shorts.height), (1080, 1920));
    let podcast = &r.packages[2];
    assert!(podcast.media.ends_with(".mp3"));
    assert!(Path::new(&podcast.media).is_file());

    let plan = run_export_farm(&ExportFarmRequest {
        action: "plan".into(),
        source: Some(src.display().to_string()),
        output: d.join("farm-plan").display().to_string(),
        platforms: vec!["tiktok".into(), "x".into()],
        ..Default::default()
    }).unwrap();
    assert_eq!(plan.packages.len(), 2);
    assert!(!plan.verified, "plan is labelled not verified");
    let bad = run_export_farm(&ExportFarmRequest {
        action: "run".into(),
        source: Some(src.display().to_string()),
        output: d.join("farm-bad").display().to_string(),
        platforms: vec!["myspace".into()],
        ..Default::default()
    });
    assert!(bad.is_err());
}
