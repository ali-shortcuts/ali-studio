//! Wave 20 lane H evidence runner: real outputs for the remaining
//! 2/179 transcribe tools (when user-local engines are supplied
//! via env), native loudnorm + vidstabdetect file tools, licence
//! labels / bridge / dropped-by-design registry.
//!
//! Usage: wave20_media_evidence <evidence_dir> <speech_wav>
//! Env: ALI_STUDIO_WHISPER_CPP, ALI_STUDIO_WHISPER_MODEL,
//!      ALI_STUDIO_FW_SIDECAR, ALI_STUDIO_FW_MODEL, ALI_STUDIO_FW_PYTHON
//! Missing engines are recorded as structured refusals, never
//! fabricated passes.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use unified_media::wave20::{dispatch_wave20, wave20_doctor};

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("evidence dir"));
    let speech = PathBuf::from(args.next().expect("speech wav"));
    std::fs::create_dir_all(&dir).unwrap();
    let mut results = Vec::new();
    let mut record = |name: &str, value: Value| {
        println!("{name}: {}", serde_json::to_string(&value).unwrap());
        results.push(json!({"name": name, "result": value}));
    };

    // Remaining 2/179: real execution when engines are present.
    for tool in ["transcribe-cpp", "transcribe-fast"] {
        let out_srt = dir.join(format!("{tool}.srt"));
        let call = json!({
            "input": speech.display().to_string(),
            "output_srt": out_srt.display().to_string(),
            "language": "en",
            "execute_real": true,
            "timeout_secs": 600,
        });
        // Explicit env paths win over PATH detection in dispatch.
        let mut call = call;
        let (bin_env, model_env) = if tool == "transcribe-cpp" {
            ("ALI_STUDIO_WHISPER_CPP", "ALI_STUDIO_WHISPER_MODEL")
        } else {
            ("ALI_STUDIO_FW_SIDECAR", "ALI_STUDIO_FW_MODEL")
        };
        if let Ok(v) = std::env::var(bin_env) {
            call["binary"] = json!(v);
        }
        if let Ok(v) = std::env::var(model_env) {
            call["model"] = json!(v);
        }
        let result = unified_media::dispatch_media_tool(tool, &call)
            .unwrap_or_else(|e| json!({"dispatch_error": e}));
        let srt_text = std::fs::read_to_string(&out_srt).unwrap_or_default();
        record(tool, json!({"call": call, "result": result, "srt": srt_text}));
    }

    // Native loudnorm equivalent on a quiet tone WAV (real file out).
    let tone = unified_engines::wav::synthesize_tone(440.0, 2.0, 48_000, "sine", 0.03).unwrap();
    let tone_path = dir.join("quiet-tone.wav");
    std::fs::write(&tone_path, unified_engines::wav::encode_wav_pcm16(&tone)).unwrap();
    let loud_out = dir.join("loudnorm-out.wav");
    let result = dispatch_wave20(
        "loudnorm-native",
        &json!({"input": tone_path.display().to_string(),
                "output": loud_out.display().to_string(),
                "target_lufs": -16.0, "ceiling_dbtp": -1.0, "linear": false}),
    )
    .unwrap_or_else(|e| json!({"dispatch_error": e}));
    record("loudnorm-native", result);

    // Native vidstabdetect equivalent on jittered textured frames.
    let frames_dir = dir.join("shaky-frames");
    std::fs::create_dir_all(&frames_dir).unwrap();
    let offsets = [(0, 0), (3, 1), (-2, 2), (2, -2), (-3, -1), (1, 3), (0, 0), (-1, -3)];
    for (i, (ox, oy)) in offsets.iter().enumerate() {
        let mut img = unified_engines::image::Image::new(128, 96, [30, 30, 30]).unwrap();
        for y in 0..96i32 {
            for x in 0..128i32 {
                let (sx, sy) = (x - ox, y - oy);
                if (16..112).contains(&sx) && (12..84).contains(&sy) && ((sx.wrapping_mul(2654435761u32 as i32)) ^ sy.wrapping_mul(40503)) % 7 < 2 {
                    img.pixels[(y * 128 + x) as usize] = [220, 200, 160];
                }
            }
        }
        std::fs::write(
            frames_dir.join(format!("frame-{i:03}.png")),
            unified_engines::image::encode_png(&img).unwrap(),
        )
        .unwrap();
    }
    let transforms = dir.join("vidstab-transforms.txt");
    let result = dispatch_wave20(
        "vidstab-detect",
        &json!({"frames_dir": frames_dir.display().to_string(),
                "result": transforms.display().to_string(), "fps": 10.0}),
    )
    .unwrap_or_else(|e| json!({"dispatch_error": e}));
    record("vidstab-detect", result);

    record("wave20-doctor", wave20_doctor());
    let doc = json!({
        "lane": "wave20-H",
        "speech_fixture": speech.display().to_string(),
        "results": results,
    });
    std::fs::write(
        Path::new(&dir).join("results.json"),
        serde_json::to_string_pretty(&doc).unwrap(),
    )
    .unwrap();
    println!("evidence written to {}", dir.display());
}
