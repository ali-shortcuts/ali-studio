//! OpenVideoGen wrapper (Agent AD, round 11).
//!
//! Rust-form workflow shape only — NOT a port of ParisNeo/OpenVideoGen's
//! code (Apache-2.0). This module does NOT generate video: OpenVideoGen
//! is a diffusion text-to-video / image-to-video service, which is out
//! of Ali Studio's scope (Ali Studio edits footage; it does not create
//! new pixels).
//!
//! DEDUP at merge: the work dir's `Error` struct (+ its `ErrorKind`,
//! which carried a `NotFound` kind the crate's `DriverError` does not
//! have) was dropped for the crate's single
//! `driver_common::DriverError`. An unknown model is an `Input` error
//! here (no `NotFound` kind exists in `DriverError`); the message
//! still names the unknown model.
//!
//! What this wrapper merges is ONLY the job-queue shape as a CLI plan:
//! validate a request -> queue a job (`Queued`) -> `Loading` ->
//! `Generating` (only when the caller attests the weights licence was
//! verified from the Hugging Face model card — the registry ships
//! every entry as `Unverified`, and no weights licence is ever
//! claimed here) -> `Completed` only from a caller-supplied,
//! already-generated file, never by generating here. `generate()` is
//! NEVER called by this wrapper and stays `Unsupported`; there is NO
//! MCP tool for OpenVideoGen (generation must not be reachable from
//! the MCP server).

pub mod jobs;
pub mod models;
pub mod requests;

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use jobs::{route_op, Job, JobState, Route};
use models::{default_registry, WeightsLicence};
use requests::{GenParams, ImageToVideoRequest, MultiPromptRequest, TextToVideoRequest};

/// One OpenVideoGen job-queue plan, as written in the CLI spec.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenVideoGenRequest {
    /// t2v | i2v | multi.
    pub kind: String,
    /// Caller-assigned job id (upstream uses a UUID); never invented here.
    pub job_id: String,
    /// Prompt (t2v / i2v).
    #[serde(default)]
    pub prompt: Option<String>,
    /// Prompts (multi only).
    #[serde(default)]
    pub prompts: Option<Vec<String>>,
    /// Negative prompt (t2v only).
    #[serde(default)]
    pub negative_prompt: Option<String>,
    /// Image path (i2v only; referenced, never read here).
    #[serde(default)]
    pub image_path: Option<String>,
    /// Model config key, e.g. "wan_1_3b".
    pub model_name: String,
    pub nb_frames: u32,
    pub fps: u32,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub guidance_scale: f32,
    /// Caller attestation that the weights licence was verified from
    /// the Hugging Face model card (with `licence_note` naming the
    /// source). Absent/false: the job fails honestly, no download.
    #[serde(default)]
    pub licence_verified: bool,
    #[serde(default)]
    pub licence_note: Option<String>,
    /// Path of an already-generated file (caller-supplied measurement);
    /// completes the job without generating anything here.
    #[serde(default)]
    pub existing_output: Option<String>,
    /// Measured duration in ms of `existing_output` (±150 ms of the
    /// requested duration).
    #[serde(default)]
    pub measured_duration_ms: Option<u64>,
    /// Round 4: real render stays refused (named blocker in
    /// the run fn); default false = plan only.
    #[serde(default)]
    pub execute_real: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct OpenVideoGenResult {
    pub job_id: String,
    pub kind: String,
    pub model_name: String,
    /// queued | loading | generating | completed | failed.
    pub state: String,
    /// Route of the submit operation: queue_only (validation + queueing).
    pub route: String,
    /// Human-readable failure reason, when the job failed.
    #[serde(default)]
    pub error: Option<String>,
    /// Path of the generated file (only when Completed).
    #[serde(default)]
    pub output_path: Option<String>,
    /// Download path (only when Completed).
    #[serde(default)]
    pub download: Option<String>,
    /// Upstream retention: generated files purge after this many seconds.
    pub retention_seconds: u64,
    /// Upstream model unload: inactive models unload after this many seconds.
    pub model_inactivity_timeout_seconds: u64,
    /// The honest generation refusal (generation is out of scope).
    #[serde(default)]
    pub generation_refused: Option<String>,
}

fn route_name(route: Route) -> &'static str {
    match route {
        Route::Registry => "registry",
        Route::QueueOnly => "queue_only",
        Route::ReadOnly => "read_only",
        Route::Unknown => "unknown",
    }
}

pub fn run_openvideogen(req: OpenVideoGenRequest) -> Result<OpenVideoGenResult> {
    // Round 4: execute_real refused with named blocker.
    crate::rust_form::real_render::refuse_blocked(
        "openvideogen", req.execute_real,
        "video generation out of scope; generation weights not downloaded")?;
    let params = GenParams {
        nb_frames: req.nb_frames,
        fps: req.fps,
        width: req.width,
        height: req.height,
        steps: req.steps,
        guidance_scale: req.guidance_scale,
    };
    params.validate()?;
    let mut registry = default_registry();
    if req.licence_verified {
        let entry = registry.iter_mut().find(|m| m.name == req.model_name);
        match entry {
            Some(m) => {
                m.weights_licence = WeightsLicence::Verified;
                m.licence_note = req.licence_note.clone().or_else(|| {
                    Some("caller attested the Hugging Face model card".to_string())
                });
            }
            None => {
                return Err(DriverError::Input(format!(
                    "unknown model {:?}",
                    req.model_name
                )))
            }
        }
    }
    let mut job = match req.kind.as_str() {
        "t2v" => {
            let prompt = req.prompt.clone().ok_or_else(|| {
                DriverError::Input("t2v needs prompt".into())
            })?;
            let r = TextToVideoRequest::new(
                &prompt,
                req.negative_prompt.as_deref(),
                &req.model_name,
                params,
            )?;
            Job::from_t2v(&req.job_id, &r)?
        }
        "i2v" => {
            let prompt = req.prompt.clone().ok_or_else(|| {
                DriverError::Input("i2v needs prompt".into())
            })?;
            let image_path = req.image_path.clone().ok_or_else(|| {
                DriverError::Input("i2v needs image_path".into())
            })?;
            let r = ImageToVideoRequest::new(&image_path, &prompt, &req.model_name, params)?;
            Job::from_i2v(&req.job_id, &r)?
        }
        "multi" => {
            let prompts = req.prompts.clone().ok_or_else(|| {
                DriverError::Input("multi needs prompts".into())
            })?;
            let refs: Vec<&str> = prompts.iter().map(|s| s.as_str()).collect();
            let r = MultiPromptRequest::new(&refs, &req.model_name, params)?;
            Job::from_multi(&req.job_id, &r)?
        }
        other => {
            return Err(DriverError::Input(format!(
                "unknown kind {other:?} (t2v | i2v | multi)"
            )))
        }
    };
    job.start_loading()?;
    match job.start_generating(&registry) {
        Ok(()) => {}
        Err(e) if e.mcp_kind() == "unsupported" => {
            // Unverified weights licence: the job fails honestly, no
            // download, no generation. The failure is the plan's
            // result, not a CLI crash — the job record carries it.
            return Ok(OpenVideoGenResult {
                job_id: req.job_id,
                kind: req.kind,
                model_name: req.model_name,
                state: job.state.as_str().to_string(),
                route: route_name(route_op("submit")).to_string(),
                error: job.error.clone(),
                output_path: None,
                download: None,
                retention_seconds: Job::retention_seconds(),
                model_inactivity_timeout_seconds: Job::model_inactivity_timeout_seconds(),
                generation_refused: Some(e.message()),
            });
        }
        Err(e) => return Err(e),
    }
    // Generating, but generate() is NEVER called here: no GPU, no
    // weights, generation out of scope. A caller-supplied,
    // already-generated file is the only way to Completed.
    let mut generation_refused = Some(
        "video generation is unsupported: no GPU, no weights, generation is out of Ali Studio scope"
            .to_string(),
    );
    if let (Some(output), Some(measured)) = (&req.existing_output, req.measured_duration_ms) {
        job.complete_from_existing(output, measured)?;
        generation_refused = None;
    }
    let download = if job.state == JobState::Completed {
        Some(job.download_path()?.to_string())
    } else {
        None
    };
    Ok(OpenVideoGenResult {
        job_id: req.job_id,
        kind: req.kind,
        model_name: req.model_name,
        state: job.state.as_str().to_string(),
        route: route_name(route_op("submit")).to_string(),
        error: job.error.clone(),
        output_path: job.output_path.clone(),
        download,
        retention_seconds: Job::retention_seconds(),
        model_inactivity_timeout_seconds: Job::model_inactivity_timeout_seconds(),
        generation_refused,
    })
}

#[cfg(test)]
mod wrapper_tests {
    use super::*;

    fn sample_request() -> OpenVideoGenRequest {
        OpenVideoGenRequest {
            execute_real: false,
            kind: "t2v".to_string(),
            job_id: "job-demo-1".to_string(),
            prompt: Some("Astronaut riding a horse on the moon, cinematic".to_string()),
            prompts: None,
            negative_prompt: Some("low quality, blurry".to_string()),
            image_path: None,
            model_name: "wan_1_3b".to_string(),
            nb_frames: 60,
            fps: 12,
            width: 832,
            height: 480,
            steps: 50,
            guidance_scale: 7.0,
            licence_verified: false,
            licence_note: None,
            existing_output: None,
            measured_duration_ms: None,
        }
    }

    #[test]
    fn openvideogen_unverified_licence_fails_honestly() {
        let r = run_openvideogen(sample_request()).unwrap();
        assert_eq!(r.state, "failed");
        assert_eq!(r.route, "queue_only");
        assert!(r.error.as_deref().unwrap().contains("unverified"));
        assert!(r.generation_refused.as_deref().unwrap().contains("unverified"));
        assert_eq!(r.retention_seconds, 86_400);
        assert_eq!(r.model_inactivity_timeout_seconds, 3_600);
    }

    #[test]
    fn openvideogen_verified_licence_queues_without_generating() {
        let mut req = sample_request();
        req.licence_verified = true;
        req.licence_note = Some("HF card checked by owner".to_string());
        let r = run_openvideogen(req).unwrap();
        assert_eq!(r.state, "generating");
        assert!(r.generation_refused.is_some());
        assert_eq!(r.error, None);
    }

    #[test]
    fn openvideogen_completes_from_existing_file_only() {
        let mut req = sample_request();
        req.licence_verified = true;
        req.existing_output = Some("/tmp/generated.mp4".to_string());
        req.measured_duration_ms = Some(5000);
        let r = run_openvideogen(req).unwrap();
        assert_eq!(r.state, "completed");
        assert_eq!(r.download.as_deref(), Some("/tmp/generated.mp4"));
        assert_eq!(r.generation_refused, None);
    }

    #[test]
    fn openvideogen_unknown_model_is_input() {
        let mut req = sample_request();
        req.model_name = "sora".to_string();
        assert_eq!(run_openvideogen(req).unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn openvideogen_generate_stays_unsupported() {
        // generate() itself is never invoked by the wrapper; the
        // underlying state machine still refuses it.
        let mut req = sample_request();
        req.licence_verified = true;
        let r = run_openvideogen(req).unwrap();
        assert_eq!(r.state, "generating");
        let mut job = {
            let params = GenParams {
                nb_frames: 60,
                fps: 12,
                width: 832,
                height: 480,
                steps: 50,
                guidance_scale: 7.0,
            };
            let treq = TextToVideoRequest::new("a cat", None, "wan_1_3b", params).unwrap();
            Job::from_t2v("job-x", &treq).unwrap()
        };
        job.start_loading().unwrap();
        let mut reg = default_registry();
        reg[0].weights_licence = WeightsLicence::Verified;
        job.start_generating(&reg).unwrap();
        assert_eq!(job.generate().unwrap_err().mcp_kind(), "unsupported");
        assert_eq!(job.state, JobState::Failed);
    }

    #[test]
    fn openvideogen_empty_prompt_is_input() {
        let mut req = sample_request();
        req.prompt = Some("   ".to_string());
        assert_eq!(run_openvideogen(req).unwrap_err().mcp_kind(), "input");
    }
}
