//! Demo: run caption, overlay, loudness, export on one synthetic clip.
//!
//! Agent L's demo, moved into the main crate by Agent M (crate name and
//! ffmpeg-skill dir resolution adapted; the chain is unchanged).
//!
//! Usage (from `~/workspace/ali-studio`):
//! ```sh
//! cargo run --offline -p ali-studio --example demo_tools
//! ```
//! Generates `demo-input.mp4` (5 s testsrc 1280x720 + 440 Hz sine) and
//! `demo.srt` (2 cues, verbatim) in a unique temp dir, then runs the
//! four tools in sequence, writing `<name>.json` contracts next to each
//! output and printing them. Exit 0 only if all four verify. Never
//! overwrites the input.

use ali_studio::{
    ffmpeg_skill_dir,
    tools::{
        caption::{run_caption, CaptionRequest},
        export::{run_export, ExportRequest},
        loudness::{run_loudness, LoudnessRequest},
        overlay::{run_overlay, OverlayRequest},
    },
};
use std::process::Command;

fn main() {
    let dir = std::env::temp_dir().join(format!(
        "ali-studio-demo-tools-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let skill = ffmpeg_skill_dir();
    let input = dir.join("demo-input.mp4");
    let srt = dir.join("demo.srt");
    std::fs::write(
        &srt,
        "1\n00:00:00,500 --> 00:00:02,000\nHello and welcome\n\n2\n00:00:02,500 --> 00:00:04,500\nSecond line\n",
    )
    .unwrap();
    if !input.is_file() {
        let st = Command::new("ffmpeg")
            .args([
                "-y", "-f", "lavfi", "-i", "testsrc=duration=5:size=1280x720:rate=30",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=5",
                "-shortest", "-c:v", "libx264", "-pix_fmt", "yuv420p",
                "-c:a", "aac", input.to_str().unwrap(),
            ])
            .status()
            .unwrap();
        assert!(st.success(), "ffmpeg failed to generate demo input");
    }

    // 1. caption (burn, SRT only)
    let cap_out = dir.join("demo-captioned.mp4");
    let cap = run_caption(&CaptionRequest {
        input: input.clone(),
        srt: srt.clone(),
        output: cap_out,
        mode: "burn".into(),
        transcribe: false,
        timeout_secs: 300,
        ffmpeg_skill_dir: skill.clone(),
    })
    .expect("caption failed");
    let cap_json = cap.to_json("burn");
    std::fs::write(dir.join("demo-captioned.caption.json"), &cap_json).unwrap();
    println!("caption: {cap_json}");

    // 2. overlay (direct ffmpeg drawtext, on the captioned output)
    let ov_out = dir.join("demo-overlay.mp4");
    let ov = run_overlay(&OverlayRequest {
        input: cap.output.clone(),
        text: "Episode 12".into(),
        output: ov_out,
        position: "top-right".into(),
        margin: 24,
        font_file: None,
        font_family: None,
        font_size: 48,
        font_color: "white".into(),
        opacity: 0.9,
        start_s: Some(1.0),
        end_s: Some(4.0),
        fade_s: 0.3,
        timeout_secs: 300,
    })
    .expect("overlay failed");
    let ov_json = ov.to_json("Episode 12", "top-right");
    std::fs::write(dir.join("demo-overlay.overlay.json"), &ov_json).unwrap();
    println!("overlay: {ov_json}");

    // 3. loudness (two-pass, -14 LUFS / -1 dBTP, video stream-copied)
    let loud_out = dir.join("demo-loudnorm.mp4");
    let loud_req = LoudnessRequest {
        input: ov.output.clone(),
        output: Some(loud_out),
        target_lufs: -14.0,
        true_peak_db: -1.0,
        lra: 11.0,
        measure_only: false,
        timeout_secs: 300,
        ffmpeg_skill_dir: skill.clone(),
    };
    let loud = run_loudness(&loud_req).expect("loudness failed");
    let loud_json = loud.to_json(&loud_req);
    std::fs::write(dir.join("demo-loudnorm.loudness.json"), &loud_json).unwrap();
    println!("loudness: {loud_json}");

    // 4. export (reels preset: 1080x1920, cap 90 s)
    let exp_out = dir.join("demo-reels.mp4");
    let exp = run_export(&ExportRequest {
        input: loud.output.clone().unwrap(),
        output: exp_out,
        preset: "reels".into(),
        fit: "pad".into(),
        allow_long: false,
        overwrite: true,
        timeout_secs: 300,
        ffmpeg_skill_dir: skill,
    })
    .expect("export failed");
    let exp_json = exp.to_json();
    std::fs::write(dir.join("demo-reels.export.json"), &exp_json).unwrap();
    println!("export: {exp_json}");

    println!("demo: all four tools verified (work dir: {})", dir.display());
}
