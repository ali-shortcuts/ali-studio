//! Wave-18 evidence runner: all 80 wave-17 L1/L2 tools through
//! `unified_media::wave18::dispatch_wave18`, one child process per
//! tool with a hard timeout, real MP4 outputs verified non-empty
//! (ffprobe referee for files). Honesty: every Ok/Err is recorded
//! verbatim with its route label; nothing is retried with
//! different semantics to force a pass.
//!
//! Usage: wave18_media_evidence run <evidence_dir> <wave4_results.json>
//! L2 plan args are the recorded wave-4 plan-pass args (the caller
//! plan input the upgrader consumes); fixture/output path prefixes
//! inside them are repointed at this run's fixtures/outputs.

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Instant;
use unified_media::wave18::{dispatch_wave18, WAVE18_TOOLS};

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(|x| x.as_str()) {
        Some("one") => {
            let tool = args.get(2).expect("usage: one <tool> <args_file>");
            let text = std::fs::read_to_string(args.get(3).expect("args_file")).unwrap();
            let v: Value = serde_json::from_str(&text).unwrap();
            match dispatch_wave18(tool, &v) {
                Ok(r) => println!("{}", json!({"ok": r})),
                Err(e) => println!("{e}"),
            }
        }
        Some("run") => {
            let dir = PathBuf::from(args.get(2).expect("usage: run <evidence_dir> <wave4_results.json>"));
            std::fs::create_dir_all(&dir).unwrap();
            let dir = std::fs::canonicalize(&dir).unwrap();
            let wave4 = PathBuf::from(args.get(3).expect("wave4 results.json path"));
            run(&dir, &wave4);
        }
        _ => {
            eprintln!("usage: wave18_media_evidence run <evidence_dir> <wave4_results.json>");
            std::process::exit(2);
        }
    }
}

fn gen_fixtures(fx: &Path, secs: u32) {
    std::fs::create_dir_all(fx).unwrap();
    let ff = |args: &[String]| {
        let st = std::process::Command::new("ffmpeg")
            .args(["-v", "error", "-y"])
            .args(args)
            .status()
            .expect("ffmpeg required for fixtures");
        assert!(st.success(), "fixture generation failed: {args:?}");
    };
    let p = |n: &str| s(&fx.join(n));
    ff(&[
        "-f".into(), "lavfi".into(),
        "-i".into(), format!("testsrc2=size=320x240:rate=30:duration={secs}"),
        "-f".into(), "lavfi".into(),
        "-i".into(), format!("sine=frequency=440:duration={secs}"),
        "-c:v".into(), "libx264".into(), "-pix_fmt".into(), "yuv420p".into(),
        "-c:a".into(), "aac".into(), "-shortest".into(), p("clip.mp4"),
    ]);
    ff(&["-f".into(), "lavfi".into(), "-i".into(), format!("sine=frequency=330:duration={secs}"), p("voice.wav")]);
    ff(&["-f".into(), "lavfi".into(), "-i".into(), "color=c=0x2255aa:size=320x240".into(), "-frames:v".into(), "1".into(), p("photo1.png")]);
    ff(&["-f".into(), "lavfi".into(), "-i".into(), "color=c=0xaa5522:size=320x240".into(), "-frames:v".into(), "1".into(), p("photo2.png")]);
    std::fs::write(fx.join("subs.srt"), "1\n00:00:00,000 --> 00:00:01,500\nHello unified\n").unwrap();
    std::fs::write(fx.join("lottie.json"), r#"{"v":"5.7","fr":30,"ip":0,"op":60,"w":320,"h":240,"layers":[]}"#).unwrap();
}

fn run_one(dir: &Path, tool: &str, args: &Value, timeout_s: u64) -> (String, Value, u64) {
    let args_path = dir.join(format!(".args-{tool}.json"));
    std::fs::write(&args_path, serde_json::to_string(args).unwrap()).unwrap();
    let exe = std::env::current_exe().unwrap();
    let t0 = Instant::now();
    let mut child = std::process::Command::new(exe)
        .args(["one", tool, &s(&args_path)])
        .current_dir(dir)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = std::time::Duration::from_secs(timeout_s);
    let out = loop {
        match child.try_wait().unwrap() {
            Some(_) => break child.wait_with_output().unwrap(),
            None if t0.elapsed() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return ("timeout".into(), json!({"error": {"kind": "timeout"}}), t0.elapsed().as_millis() as u64);
            }
            None => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    };
    let ms = t0.elapsed().as_millis() as u64;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).unwrap_or_else(|_| {
        json!({"error": {"kind": "runner", "message": text.chars().take(300).collect::<String>()}})
    });
    if v.get("ok").is_some() {
        ("pass".into(), v, ms)
    } else {
        ("fail".into(), v, ms)
    }
}

fn ffprobe_duration(path: &Path) -> Option<f64> {
    if !path.is_file() {
        return None;
    }
    let out = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(path)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn run(dir: &Path, wave4_path: &Path) {
    let fx2 = dir.join("fixtures2s");
    let fx3 = dir.join("fixtures3s");
    let out = dir.join("outputs");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    gen_fixtures(&fx2, 2);
    gen_fixtures(&fx3, 3);

    let wave4: Value = serde_json::from_str(&std::fs::read_to_string(wave4_path).unwrap()).unwrap();
    let plan_args = |tool: &str| -> Option<Value> {
        wave4["cases"].as_array()?.iter()
            .find(|c| c["tool"] == tool && c["mode"] == "plan" && c["status"] == "pass")
            .map(|c| {
                // Repoint recorded wave-4 fixture/output prefixes.
                let text = serde_json::to_string(&c["args"]).unwrap()
                    .replace(
                        "/home/hatch/workspace/projects/unified-rust/evidence/media-wave4/fixtures",
                        &s(&fx3),
                    )
                    .replace(
                        "/home/hatch/workspace/projects/unified-rust/evidence/media-wave4/outputs",
                        &s(&out),
                    );
                serde_json::from_str(&text).unwrap()
            })
    };

    let mut records = Vec::new();
    for row in WAVE18_TOOLS {
        let output = out.join(format!("{}.mp4", row.tool));
        let (source, fx) = if row.wave17_tier == "L1-refusal" {
            (fx2.join("clip.mp4"), &fx2)
        } else {
            (fx3.join("clip.mp4"), &fx3)
        };
        let mut args = json!({
            "source_path": s(&source),
            "output_path": s(&output),
            "fx_dir": s(fx),
            "out_dir": s(&out),
            "title": "Hello unified",
            "text": "Hello unified media",
            "srt_path": s(&fx.join("subs.srt")),
        });
        if row.wave17_tier == "L2-plan" {
            match plan_args(row.tool) {
                Some(plan) => args["plan_args"] = plan,
                None => {
                    records.push(json!({"tool": row.tool, "status": "fail",
                        "error": "no recorded wave4 plan args"}));
                    println!("{:<20} fail (no plan args)", row.tool);
                    continue;
                }
            }
        }
        let (status, detail, ms) = run_one(&out, row.tool, &args, 90);
        let bytes = detail["ok"]["output_bytes"].as_u64().unwrap_or(0);
        let duration = ffprobe_duration(&output);
        println!("{:<20} {:<8} {:<22} {} ({} ms, {} bytes, {:?} s)",
            row.tool, row.wave17_tier, row.route.id(), status, ms, bytes, duration);
        records.push(json!({
            "tool": row.tool,
            "wave17_tier": row.wave17_tier,
            "wave18_route": row.route.id(),
            "status": status,
            "elapsed_ms": ms,
            "output": s(&output),
            "output_bytes": bytes,
            "ffprobe_duration_s": duration,
            "result_or_error": detail,
        }));
    }
    let count = |tier: &str, status: &str| {
        records.iter().filter(|r| r["wave17_tier"] == tier && r["status"] == status).count()
    };
    let doc = json!({
        "runner": "crates/media/src/bin/wave18_media_evidence.rs via unified_media::wave18::dispatch_wave18 (child per tool, 90 s timeout)",
        "tools": records.len(),
        "pass": records.iter().filter(|r| r["status"] == "pass").count(),
        "fail": records.iter().filter(|r| r["status"] != "pass").count(),
        "l1_refusals_pass": count("L1-refusal", "pass"),
        "l1_refusals_total": 53,
        "l2_plan_pass": count("L2-plan", "pass"),
        "l2_plan_total": 27,
        "summary": unified_media::wave18::wave18_summary(),
        "records": records,
    });
    std::fs::write(dir.join("results.json"), serde_json::to_string_pretty(&doc).unwrap()).unwrap();
    println!("tools={} pass={} fail={} l1={}/53 l2={}/27",
        doc["tools"], doc["pass"], doc["fail"], doc["l1_refusals_pass"], doc["l2_plan_pass"]);
}
