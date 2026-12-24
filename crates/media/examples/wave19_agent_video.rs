//! Wave 19 VIDEO-BY-AGENT live example: the agent alone makes one
//! finished video end to end (prompt -> research notes -> script ->
//! scenes -> voice -> subtitles -> visuals -> music -> MP4 render ->
//! QC probe -> JSON report).
//!
//! Usage (from the workspace root):
//!   cargo run -j2 -p unified-media --example wave19_agent_video
//!   cargo run -j2 -p unified-media --example wave19_agent_video -- \
//!       --out evidence/wave19-agent-video \
//!       --prompt "Make a vertical promo about our bakery opening" \
//!       --style promo-pop --aspect 9:16 --quality draft
//!   ... --batch   (also renders a square variant into a subfolder)
//!
//! Default output: evidence/wave19-agent-video/ with the MP4,
//! SRT/ASS sidecars, posters, plan/research/script/scenes/project/
//! voiceover/render/probe/QC JSON, report.json and DELIVERY.md.

use std::path::PathBuf;
use unified_media::agent_video::{
    run_agent_video, run_agent_video_batch, AgentVideoRequest, Aspect, Quality, VisualMode,
};

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.windows(2).find(|w| w[0] == name).map(|w| w[1].clone())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        println!("wave19_agent_video [--out DIR] [--prompt TEXT] [--style ID] \
                  [--aspect 9:16|16:9|1:1|4:5|3:4|21:9] \
                  [--quality draft|standard|full] [--batch]");
        return;
    }
    let out = PathBuf::from(
        arg_value(&args, "--out").unwrap_or_else(|| "evidence/wave19-agent-video".into()));
    let prompt = arg_value(&args, "--prompt").unwrap_or_else(|| {
        "Make a short vertical promo video about a new bakery opening in Kabul \
         this Friday, with bright music and bold yellow captions"
            .into()
    });

    let mut request = AgentVideoRequest::new(prompt);
    request.title = Some("Kabul Bakery Opening".into());
    request.output_name = Some("kabul-bakery-opening".into());
    // Caller-supplied research notes: the script uses these sentences
    // verbatim; the native pipeline invents no facts of its own.
    request.research_notes = vec![
        "The bakery opens this Friday morning in the heart of Kabul.".into(),
        "Fresh naan and sweet pastries are baked on site every single day.".into(),
        "Opening week guests receive a free cup of tea with every loaf.".into(),
    ];
    request.style_id = arg_value(&args, "--style");
    request.aspect = match arg_value(&args, "--aspect").as_deref() {
        Some("9:16") => Some(Aspect::Vertical9x16),
        Some("16:9") => Some(Aspect::Wide16x9),
        Some("1:1") => Some(Aspect::Square1x1),
        Some("4:5") => Some(Aspect::Portrait4x5),
        Some("3:4") => Some(Aspect::Portrait3x4),
        Some("21:9") => Some(Aspect::Cinema21x9),
        Some(other) => {
            eprintln!("unknown aspect: {other}");
            std::process::exit(2);
        }
        None => Some(Aspect::Vertical9x16),
    };
    request.quality = match arg_value(&args, "--quality").as_deref() {
        Some("standard") => Some(Quality::Standard),
        Some("full") => Some(Quality::Full),
        _ => Some(Quality::Draft),
    };
    request.visual_mode = Some(VisualMode::GradientPosters);
    request.scene_count = Some(5);

    match run_agent_video(&request, &out) {
        Ok(report) => {
            println!("agent video ok: {}", report.ok);
            println!("video: {} ({}x{}, {:.2}s, {} bytes)",
                     report.video_path, report.width, report.height,
                     report.duration_secs, report.video_bytes);
            println!("sha256: {}", report.video_sha256);
            println!("voice: {} (speech: {})", report.voice_label, report.voice_is_speech);
            println!("music: {}", if report.music_label.is_empty() {
                "none".to_string() } else { report.music_label.clone() });
            println!("captions: {} burned={} soft={} cues={}",
                     report.caption_mode, report.captions_burned,
                     report.soft_subtitle_track, report.cue_count);
            println!("qc: score {:.0}, {} pass / {} warn / {} fail",
                     report.qc.score, report.qc.passed, report.qc.warned, report.qc.failed);
            println!("report: {}", out.join("report.json").display());
            for stage in &report.stages {
                println!("  stage {:<24} {:>6} ms  {}", stage.stage, stage.elapsed_ms, stage.detail);
            }
            if !report.ok {
                std::process::exit(1);
            }
        }
        Err(e) => {
            eprintln!("agent video failed: {e}");
            std::process::exit(1);
        }
    }

    if args.iter().any(|a| a == "--batch") {
        let mut square = request.clone();
        square.output_name = Some("kabul-bakery-square".into());
        square.aspect = Some(Aspect::Square1x1);
        square.title = Some("Kabul Bakery Opening (square)".into());
        let mut wide = request.clone();
        wide.output_name = Some("kabul-bakery-wide".into());
        wide.aspect = Some(Aspect::Wide16x9);
        wide.title = Some("Kabul Bakery Opening (wide)".into());
        let batch_out = out.join("batch");
        match run_agent_video_batch(&[square, wide], &batch_out) {
            Ok(batch) => {
                println!("batch: {}/{} succeeded -> {}",
                         batch.succeeded, batch.total,
                         batch_out.join("batch-report.json").display());
                if batch.failed > 0 {
                    std::process::exit(1);
                }
            }
            Err(e) => {
                eprintln!("batch failed: {e}");
                std::process::exit(1);
            }
        }
    }
}
