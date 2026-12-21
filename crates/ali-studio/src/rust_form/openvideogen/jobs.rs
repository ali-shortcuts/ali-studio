//! Async job lifecycle, mirroring upstream `JobStatusEnum` and the
//! `/submit` -> `/status/{job_id}` -> `/download/{job_id}` flow.
//!
//! The state machine is real: a job moves Queued -> Loading -> Generating
//! -> Completed | Failed, and only a Completed job can be downloaded.
//! The generation step itself is refused as `Unsupported` — this module
//! never runs a diffusion pipeline (no GPU, no weights, generation out of
//! Ali Studio's scope). A job therefore can only reach `Failed` (with the
//! honest refusal recorded) or stay in its pre-generation states in this
//! environment; `Completed` is reachable only from a caller-supplied
//! measurement (an already-generated file), never by generating here.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use crate::rust_form::openvideogen::requests::{GenParams, ImageToVideoRequest, MultiPromptRequest, TextToVideoRequest};

/// Upstream job states.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Queued,
    Loading,
    Generating,
    Completed,
    Failed,
}

impl JobState {
    pub fn as_str(&self) -> &'static str {
        match self {
            JobState::Queued => "queued",
            JobState::Loading => "loading",
            JobState::Generating => "generating",
            JobState::Completed => "completed",
            JobState::Failed => "failed",
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(self, JobState::Completed | JobState::Failed)
    }
}

/// Which kind of generation a job is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobKind {
    TextToVideo,
    ImageToVideo,
    MultiPrompt,
}

/// One job. `job_id` is assigned by the caller (upstream uses a UUID);
/// this module never invents ids.
#[derive(Debug, Clone)]
pub struct Job {
    pub job_id: String,
    pub kind: JobKind,
    pub model_name: String,
    pub params: GenParams,
    pub state: JobState,
    /// Human-readable failure reason, set on transition to Failed.
    pub error: Option<String>,
    /// Path of the generated file — only set when Completed, and only
    /// from a caller-supplied measurement, never from generation here.
    pub output_path: Option<String>,
}

impl Job {
    pub fn new(job_id: impl Into<String>, kind: JobKind, model_name: impl Into<String>, params: GenParams) -> Result<Self> {
        let job_id = job_id.into();
        if job_id.trim().is_empty() {
            return Err(DriverError::Input("job_id is empty".into()));
        }
        params.validate()?;
        Ok(Self {
            job_id,
            kind,
            model_name: model_name.into(),
            params,
            state: JobState::Queued,
            error: None,
            output_path: None,
        })
    }

    pub fn from_t2v(job_id: impl Into<String>, req: &TextToVideoRequest) -> Result<Self> {
        Self::new(job_id, JobKind::TextToVideo, req.model_name.clone(), req.params.clone())
    }

    pub fn from_i2v(job_id: impl Into<String>, req: &ImageToVideoRequest) -> Result<Self> {
        Self::new(job_id, JobKind::ImageToVideo, req.model_name.clone(), req.params.clone())
    }

    pub fn from_multi(job_id: impl Into<String>, req: &MultiPromptRequest) -> Result<Self> {
        Self::new(job_id, JobKind::MultiPrompt, req.model_name.clone(), req.params.clone())
    }

    /// Queued -> Loading. Only from Queued.
    pub fn start_loading(&mut self) -> Result<()> {
        if self.state != JobState::Queued {
            return Err(DriverError::Input(format!(
                "cannot start loading from state {}",
                self.state.as_str()
            )));
        }
        self.state = JobState::Loading;
        Ok(())
    }

    /// Loading -> Generating. The model must be in the registry and its
    /// weights licence verified; otherwise the job fails honestly instead
    /// of downloading anything.
    pub fn start_generating(&mut self, registry: &[crate::rust_form::openvideogen::models::ModelEntry]) -> Result<()> {
        if self.state != JobState::Loading {
            return Err(DriverError::Input(format!(
                "cannot start generating from state {}",
                self.state.as_str()
            )));
        }
        let model = crate::rust_form::openvideogen::models::find_model(registry, &self.model_name)?;
        model.validate()?;
        if !model.download_allowed() {
            self.state = JobState::Failed;
            self.error = Some(format!(
                "weights licence for model '{}' is unverified; download refused",
                self.model_name
            ));
            return Err(DriverError::Unsupported(format!(
                "weights licence for model '{}' is unverified; check the Hugging Face model card before any download",
                self.model_name
            )));
        }
        self.state = JobState::Generating;
        Ok(())
    }

    /// The generation step itself. Always refused: no GPU, no weights,
    /// and video generation is out of Ali Studio's scope. The job is
    /// marked Failed with the honest reason.
    pub fn generate(&mut self) -> Result<()> {
        if self.state != JobState::Generating {
            return Err(DriverError::Input(format!(
                "cannot generate from state {}",
                self.state.as_str()
            )));
        }
        self.state = JobState::Failed;
        self.error = Some(
            "video generation is unsupported: no GPU, no weights, generation is out of Ali Studio scope".into(),
        );
        Err(DriverError::Unsupported(
            "video generation is unsupported: no GPU, no weights, generation is out of Ali Studio scope".into(),
        ))
    }

    /// Mark a job Completed from a caller-supplied, already-generated
    /// file. The file is never created here; the caller asserts it exists
    /// and supplies its measured duration.
    pub fn complete_from_existing(&mut self, output_path: impl Into<String>, measured_duration_ms: u64) -> Result<()> {
        if self.state != JobState::Generating && self.state != JobState::Loading {
            return Err(DriverError::Input(format!(
                "cannot complete from state {}",
                self.state.as_str()
            )));
        }
        let expected = self.params.duration_ms();
        if measured_duration_ms.abs_diff(expected) > 150 {
            return Err(DriverError::NotMeasured(format!(
                "measured duration {measured_duration_ms} ms does not match requested {expected} ms (±150 ms)"
            )));
        }
        self.output_path = Some(output_path.into());
        self.state = JobState::Completed;
        Ok(())
    }

    /// Download is only allowed for Completed jobs.
    pub fn download_path(&self) -> Result<&str> {
        if self.state != JobState::Completed {
            return Err(DriverError::Input(format!(
                "job {} is {}, not completed; nothing to download",
                self.job_id,
                self.state.as_str()
            )));
        }
        Ok(self.output_path.as_deref().unwrap_or(""))
    }

    /// Upstream retention: generated files are purged after
    /// `file_retention_time` (default 86400 s). This is data, not a timer.
    pub fn retention_seconds() -> u64 {
        86_400
    }

    /// Upstream model unload: inactive models are unloaded after 3600 s.
    pub fn model_inactivity_timeout_seconds() -> u64 {
        3_600
    }
}

/// Route an upstream API operation name to what Ali Studio can do with it.
/// Generation operations are always `Unsupported`; status/download are
/// plans over a caller-supplied job record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    /// Health / models listing: registry data only.
    Registry,
    /// Submit a job: validation + queueing only, generation refused.
    QueueOnly,
    /// Status / download: read-only over a caller-supplied job.
    ReadOnly,
    /// Not an upstream operation.
    Unknown,
}

pub fn route_op(op: &str) -> Route {
    match op {
        "health" | "models" | "list_models" => Route::Registry,
        "submit" | "submit_image_video" | "submit_multi" => Route::QueueOnly,
        "status" | "download" | "webui" => Route::ReadOnly,
        _ => Route::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rust_form::openvideogen::models::{default_registry, ModelEntry, ModelType};
    use crate::rust_form::openvideogen::requests::{GenParams, TextToVideoRequest};

    fn params() -> GenParams {
        GenParams { nb_frames: 60, fps: 12, width: 832, height: 480, steps: 50, guidance_scale: 7.0 }
    }

    fn t2v_job() -> Job {
        let req = TextToVideoRequest::new("a cat", None, "wan_1_3b", params()).unwrap();
        Job::from_t2v("job-1", &req).unwrap()
    }

    #[test]
    fn lifecycle_states_are_ordered() {
        let mut job = t2v_job();
        assert_eq!(job.state, JobState::Queued);
        assert!(!job.state.is_terminal());
        assert!(job.start_loading().is_ok());
        assert_eq!(job.state, JobState::Loading);
        // Unverified weights licence -> honest failure, no download.
        let reg = default_registry();
        let err = job.start_generating(&reg).unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert_eq!(job.state, JobState::Failed);
        assert!(job.state.is_terminal());
    }

    #[test]
    fn generate_is_always_refused() {
        let mut job = t2v_job();
        job.start_loading().unwrap();
        let mut reg = default_registry();
        reg[0].weights_licence = crate::rust_form::openvideogen::models::WeightsLicence::Verified;
        assert!(job.start_generating(&reg).is_ok());
        let err = job.generate().unwrap_err();
        assert_eq!(err.mcp_kind(), "unsupported");
        assert_eq!(job.state, JobState::Failed);
    }

    #[test]
    fn complete_from_existing_needs_matching_duration() {
        let mut job = t2v_job();
        job.start_loading().unwrap();
        let mut reg = default_registry();
        reg[0].weights_licence = crate::rust_form::openvideogen::models::WeightsLicence::Verified;
        job.start_generating(&reg).unwrap();
        // Wrong duration -> NotMeasured, job stays Generating.
        let err = job.complete_from_existing("/tmp/out.mp4", 9000).unwrap_err();
        assert_eq!(err.mcp_kind(), "not_measured");
        assert_eq!(job.state, JobState::Generating);
        // Matching duration -> Completed, downloadable.
        assert!(job.complete_from_existing("/tmp/out.mp4", 5000).is_ok());
        assert_eq!(job.download_path().unwrap(), "/tmp/out.mp4");
    }

    #[test]
    fn download_before_completion_is_refused() {
        let job = t2v_job();
        assert_eq!(job.download_path().unwrap_err().mcp_kind(), "input");
    }

    #[test]
    fn out_of_order_transitions_are_refused() {
        let mut job = t2v_job();
        assert!(job.generate().is_err());
        assert!(job.start_generating(&default_registry()).is_err());
        assert_eq!(job.state, JobState::Queued);
    }

    #[test]
    fn unknown_model_fails_at_generate_start() {
        let req = TextToVideoRequest::new("a cat", None, "sora", params()).unwrap();
        let mut job = Job::from_t2v("job-9", &req).unwrap();
        job.start_loading().unwrap();
        let err = job.start_generating(&default_registry()).unwrap_err();
        assert_eq!(err.mcp_kind(), "input");
    }

    #[test]
    fn route_op_maps_the_api_surface() {
        assert_eq!(route_op("health"), Route::Registry);
        assert_eq!(route_op("models"), Route::Registry);
        assert_eq!(route_op("submit"), Route::QueueOnly);
        assert_eq!(route_op("submit_image_video"), Route::QueueOnly);
        assert_eq!(route_op("submit_multi"), Route::QueueOnly);
        assert_eq!(route_op("status"), Route::ReadOnly);
        assert_eq!(route_op("download"), Route::ReadOnly);
        assert_eq!(route_op("teleport"), Route::Unknown);
    }

    #[test]
    fn retention_and_unload_timeouts_are_data() {
        assert_eq!(Job::retention_seconds(), 86_400);
        assert_eq!(Job::model_inactivity_timeout_seconds(), 3_600);
    }

    #[test]
    fn model_entry_reexport_used() {
        // Keeps the import honest: registry entries are the model type.
        let m = ModelEntry::new("m", "x/y", ModelType::Mochi);
        assert!(m.validate().is_ok());
    }
}
