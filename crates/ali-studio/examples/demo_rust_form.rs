//! Demo: run all three Rust-form pipelines on synthetic, caller-supplied
//! input (ported from Agent P's `work/rust-form-shorts/examples/demo.rs`).
//! No audio is read, no transcript is invented, no repo code runs.
//! Prints a short line per step; exits non-zero if any step fails.
//!
//! Generic shorts shape only — NOT a port of claude-shorts' workflow.

use ali_studio::rust_form::shorts::{run_shorts, ShortsRequest};
use ali_studio::rust_form::talking_head::{
    run_talking_head, TakeCandidate, TalkingHeadRequest, Word,
};
use ali_studio::rust_form::transcript_edit::{
    run_transcript_edit, TranscriptEditRequest,
};
use ali_studio::rust_form::TranscriptSegment;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // --- shorts (generic shorts shape) ---
    let exp = run_shorts(ShortsRequest {
        segments: vec![
            TranscriptSegment::new(0, 20_000, "first")?,
            TranscriptSegment::new(30_000, 90_000, "second")?,
        ],
        src_w: 1920,
        src_h: 1080,
        preset: "shorts".to_string(),
        take: 2,
        cue_count: 4,
        execute_real: false, source_path: None, output_dir: None, output_path: None, work_dir: None, karaoke_words: vec![], face_track: vec![],
    })?;
    println!("shorts: export {exp:?}");

    // --- transcript edit (video-use shape) ---
    let edit = run_transcript_edit(TranscriptEditRequest {
        project: "demo-project".to_string(),
        duration_ms: 120_000,
        segments: vec![
            TranscriptSegment::new(0, 10_000, "hello")?,
            TranscriptSegment::new(15_000, 25_000, "world")?,
        ],
        keep: vec![0, 1],
        cue_count: 2,
        rendered_ms: Some(20_000),
        scene_cuts_ms: vec![0, 15_000],
        execute_real: false, source_path: None, output_path: None, work_dir: None, vertical: false,
    })?;
    println!("transcript-edit: {edit:?}");

    // --- talking head (ghost-editor shape) ---
    let render = run_talking_head(TalkingHeadRequest {
        src_w: 1920,
        src_h: 1080,
        words: vec![
            Word::new(1000, 1500, "hello")?,
            Word::new(1600, 2200, "world")?,
        ],
        takes: vec![TakeCandidate {
            sentence_idx: 0,
            start_ms: 1000,
            end_ms: 2200,
            word_count: 2,
        }],
        style: "clean".to_string(),
        approved: true,
        execute_real: false, source_path: None, output_path: None, work_dir: None,
    })?;
    println!("talking-head: render {render:?}");

    // --- honest refusals ---
    println!(
        "refusals: transcribe -> {:?}",
        ali_studio::rust_form::shorts::ShortsPipeline::transcribe("audio.wav")
            .unwrap_err()
    );
    println!(
        "refusals: hyperframes -> {:?}",
        ali_studio::rust_form::talking_head::TalkingHeadPipeline::new()
            .render_via_hyperframes()
            .unwrap_err()
    );

    Ok(())
}
