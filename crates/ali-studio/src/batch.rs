//! Batch queue (titles-batch round, 2026-12-14).
//!
//! A persisted JSON queue of pipeline jobs run sequentially with
//! progress events, cooperative cancel (checked between jobs and
//! passed into pipeline stages), and resume: job status is saved
//! atomically after every job, so re-running the same queue file
//! skips `done` jobs and continues where it stopped — including
//! jobs built from a saved `.aliproject` (resume from project).
//!
//! Job kinds: `pipeline` (spec = PipelineRequest JSON), `shape`
//! (spec = {name, spec} via the shape catalog), `decorate`
//! (spec = DecorateSpec JSON), `project` (project_path =
//! .aliproject; pipeline request rebuilt from its pipeline state,
//! measured by probing the source — goal/preset/paths from the
//! project, review recorded as owner-approval because queueing
//! the job is the approval, exactly like the GUI Run button).
//! A failed job records its error kind and the queue continues;
//! nothing is marked done without a real result.

use crate::driver_common::DriverError;
use crate::rust_form::Result;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

pub const QUEUE_FORMAT: &str = "ali-studio-batch-queue";
pub const QUEUE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchJob {
    pub id: String,
    /// pipeline | shape | decorate | project
    pub kind: String,
    #[serde(default)]
    pub spec: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_path: Option<String>,
    /// queued | running | done | failed | cancelled
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
fn default_status() -> String { "queued".into() }

impl BatchJob {
    pub fn new(id: &str, kind: &str, spec: serde_json::Value) -> Self {
        Self {
            id: id.to_string(),
            kind: kind.to_string(),
            spec,
            project_path: None,
            status: default_status(),
            attempts: 0,
            result: None,
            error: None,
        }
    }
    pub fn project(id: &str, project_path: &str) -> Self {
        Self {
            project_path: Some(project_path.to_string()),
            ..Self::new(id, "project", serde_json::Value::Null)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchQueue {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub jobs: Vec<BatchJob>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatchSummary {
    pub total: usize,
    pub done: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub queued: usize,
    /// Jobs actually executed in this run (resume skips the rest).
    pub ran: usize,
    pub queue_path: String,
    /// Worker threads used (templates/perf round; 1 = sequential).
    #[serde(default = "one_worker")]
    pub workers: usize,
    /// Measured wall time of this run.
    #[serde(default)]
    pub elapsed_ms: u64,
}
fn one_worker() -> usize { 1 }

impl Default for BatchQueue {
    fn default() -> Self {
        Self { format: QUEUE_FORMAT.into(), version: QUEUE_VERSION, jobs: Vec::new() }
    }
}

impl BatchQueue {
    pub fn validate(&self) -> Result<()> {
        if self.format != QUEUE_FORMAT {
            return Err(DriverError::Input(format!(
                "not an Ali Studio batch queue: format {:?} (expected {QUEUE_FORMAT:?})",
                self.format
            )));
        }
        if self.version == 0 || self.version > QUEUE_VERSION {
            return Err(DriverError::Input(format!(
                "batch queue version {} not readable by this build (1..={QUEUE_VERSION})",
                self.version
            )));
        }
        if self.jobs.len() > 10_000 {
            return Err(DriverError::Input(format!(
                "batch queue has {} jobs, over the 10000 parser cap",
                self.jobs.len()
            )));
        }
        let mut seen = std::collections::BTreeSet::new();
        for j in &self.jobs {
            // Job id becomes a work-dir path component: slug only,
            // so "../../x" cannot escape the batch scratch dir.
            if j.id.is_empty()
                || j.id.len() > 64
                || !j.id.chars().all(|c| {
                    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_'
                })
                || !seen.insert(j.id.clone())
            {
                return Err(DriverError::Input(format!(
                    "batch job ids must be non-empty and unique (got {:?})", j.id
                )));
            }
            if !matches!(j.kind.as_str(), "pipeline" | "shape" | "decorate" | "project") {
                return Err(DriverError::Input(format!(
                    "batch job {}: unknown kind {:?} (pipeline | shape | decorate | project)",
                    j.id, j.kind
                )));
            }
            if j.kind == "project" && j.project_path.as_deref().unwrap_or("").is_empty() {
                return Err(DriverError::Input(format!(
                    "batch job {}: project kind needs project_path", j.id
                )));
            }
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = crate::driver_common::read_text_capped(
            path,
            crate::driver_common::CAP_SPEC_JSON,
            "batch queue",
        )?;
        let q: BatchQueue = serde_json::from_str(&text).map_err(|e| {
            DriverError::Input(format!("invalid batch queue {}: {e}", path.display()))
        })?;
        q.validate()?;
        Ok(q)
    }

    /// Load if present, else a fresh empty queue (for batch-add).
    pub fn load_or_new(path: &Path) -> Result<Self> {
        if path.is_file() {
            Self::load(path)
        } else {
            Ok(Self::default())
        }
    }

    /// Atomic save (tmp + rename), same pattern as .aliproject.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| DriverError::Input(format!("cannot serialise batch queue: {e}")))?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| DriverError::Input(format!("batch queue dir: {e}")))?;
            }
        }
        let tmp = PathBuf::from(format!("{}.tmp-{}", path.to_string_lossy(), std::process::id()));
        std::fs::write(&tmp, text)
            .map_err(|e| DriverError::Input(format!("batch queue write: {e}")))?;
        std::fs::rename(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            DriverError::Input(format!("batch queue rename: {e}"))
        })
    }

    pub fn add(&mut self, job: BatchJob) -> Result<()> {
        if self.jobs.iter().any(|j| j.id == job.id) {
            return Err(DriverError::Input(format!(
                "batch job id {:?} already in queue", job.id
            )));
        }
        // Validate before mutating: a refused add leaves the
        // queue unchanged (never a poisoned queue file).
        let mut probe = self.clone();
        probe.jobs.push(job.clone());
        probe.validate()?;
        self.jobs.push(job);
        Ok(())
    }

    pub fn summary(&self, queue_path: &Path, ran: usize) -> BatchSummary {
        let count = |s: &str| self.jobs.iter().filter(|j| j.status == s).count();
        BatchSummary {
            total: self.jobs.len(),
            done: count("done"),
            failed: count("failed"),
            cancelled: count("cancelled"),
            queued: count("queued") + count("running"),
            ran,
            queue_path: queue_path.to_string_lossy().into_owned(),
            workers: 1,
            elapsed_ms: 0,
        }
    }
}

fn run_one(job: &BatchJob, cancel: &Option<crate::CancelFlag>) -> Result<serde_json::Value> {
    match job.kind.as_str() {
        "pipeline" => {
            let mut req: crate::rust_form::pipeline::PipelineRequest =
                serde_json::from_value(job.spec.clone()).map_err(|e| {
                    DriverError::Input(format!("batch job {}: bad pipeline spec: {e}", job.id))
                })?;
            if req.work_dir.as_deref().unwrap_or("").is_empty() {
                // Parallel jobs must not share pipeline scratch.
                req.work_dir = Some(format!(
                    "ali-studio-batch-work/{}-{}", std::process::id(), job.id));
            }
            let r = crate::rust_form::pipeline::run_pipeline_with_log_cancel(
                req,
                None,
                cancel.clone(),
            )?;
            serde_json::to_value(&r)
                .map_err(|e| DriverError::Input(format!("batch result serialise: {e}")))
        }
        "shape" => {
            let name = job.spec.get("name").and_then(|v| v.as_str()).ok_or_else(|| {
                DriverError::Input(format!("batch job {}: shape spec needs {{name, spec}}", job.id))
            })?;
            let mut spec = job.spec.get("spec").cloned().unwrap_or(serde_json::json!({}));
            if let Some(obj) = spec.as_object_mut() {
                obj.entry("work_dir").or_insert_with(|| serde_json::json!(
                    format!("ali-studio-batch-work/{}-{}", std::process::id(), job.id)));
            }
            crate::rust_form::catalog::run_shape(name, spec)
        }
        "decorate" => {
            let spec: crate::decorate::DecorateSpec =
                serde_json::from_value(job.spec.clone()).map_err(|e| {
                    DriverError::Input(format!("batch job {}: bad decorate spec: {e}", job.id))
                })?;
            let r = crate::decorate::run_decorate(&spec)?;
            serde_json::to_value(&r)
                .map_err(|e| DriverError::Input(format!("batch result serialise: {e}")))
        }
        "project" => {
            let path = job.project_path.as_deref().unwrap_or_default();
            let ap = crate::project_file::AliProject::load(Path::new(path))
                .map_err(|e| DriverError::Input(format!("batch job {}: {e}", job.id)))?;
            let source = ap.pipeline.source_path.clone();
            if source.trim().is_empty() {
                return Err(DriverError::Input(format!(
                    "batch job {}: project {path} has no pipeline source_path", job.id
                )));
            }
            let (duration_ms, width, height) =
                crate::rust_form::real_render::probe(Path::new(&source))?;
            let has_srt = !ap.pipeline.srt_path.trim().is_empty();
            let req = crate::rust_form::pipeline::PipelineRequest {
                goal: if ap.pipeline.goal.is_empty() {
                    "talking-head".into()
                } else {
                    ap.pipeline.goal.clone()
                },
                preset: if ap.pipeline.preset.is_empty() {
                    None
                } else {
                    Some(ap.pipeline.preset.clone())
                },
                source_path: source,
                duration_ms,
                width,
                height,
                fps: ap.project.timeline.fps.clamp(1, 240) as u32,
                // Unmeasured in project state; 900 = do not
                // silence-trim (same recorded choice as the GUI).
                speech_ratio_permille: 900,
                scene_count: None,
                has_transcript: has_srt,
                transcript_words: if has_srt { 1 } else { 0 },
                transcribe_weights_available: false,
                has_music_track: false,
                // Queueing the job is the owner approval (recorded,
                // gate never skipped in core).
                review_rounds: vec![vec![
                    crate::rust_form::pipeline::PipelineReviewScore {
                        axis: "owner-approval".into(),
                        score: 8,
                    },
                ]],
                measured_ms: None,
                agent_responses: Vec::new(),
                execute_real: true,
                work_dir: if ap.pipeline.work_dir.is_empty() {
                    None
                } else {
                    Some(ap.pipeline.work_dir.clone())
                },
                output_path: if ap.pipeline.output_path.is_empty() {
                    None
                } else {
                    Some(ap.pipeline.output_path.clone())
                },
                srt_path: if has_srt { Some(ap.pipeline.srt_path.clone()) } else { None },
                overlay_text: None,
            };
            let r = crate::rust_form::pipeline::run_pipeline_with_log_cancel(
                req,
                None,
                cancel.clone(),
            )?;
            serde_json::to_value(&r)
                .map_err(|e| DriverError::Input(format!("batch result serialise: {e}")))
        }
        other => Err(DriverError::Input(format!("batch job {}: unknown kind {other:?}", job.id))),
    }
}

/// Run the queue at `path` sequentially. `done` jobs are skipped
/// (resume); `failed` jobs re-run only with `retry_failed`;
/// `cancelled`/`running`/`queued` jobs run. Status is persisted
/// after every job. Progress lines go to `on_event` as
/// `batch <id> <status> (<done>/<total>)` plus the job note.
pub fn run_batch(
    path: &Path,
    retry_failed: bool,
    cancel: Option<crate::CancelFlag>,
    on_event: Option<&dyn Fn(String)>,
) -> Result<BatchSummary> {
    let mut queue = BatchQueue::load(path)?;
    let total = queue.jobs.len();
    let mut ran = 0usize;
    let emit = |line: String| {
        if let Some(cb) = on_event {
            cb(line);
        }
    };
    for idx in 0..total {
        let status = queue.jobs[idx].status.clone();
        if status == "done" || (status == "failed" && !retry_failed) {
            emit(format!(
                "batch {} skipped ({status}) ({}/{total})",
                queue.jobs[idx].id,
                idx + 1
            ));
            continue;
        }
        if cancel.as_ref().map(|c| c.load(Ordering::SeqCst)).unwrap_or(false) {
            queue.jobs[idx].status = "cancelled".into();
            queue.jobs[idx].error = Some("cancelled before start".into());
            queue.save(path)?;
            emit(format!("batch {} cancelled ({}/{total})", queue.jobs[idx].id, idx + 1));
            continue;
        }
        queue.jobs[idx].status = "running".into();
        queue.jobs[idx].attempts += 1;
        queue.jobs[idx].error = None;
        queue.save(path)?;
        emit(format!("batch {} running ({}/{total})", queue.jobs[idx].id, idx + 1));
        let job = queue.jobs[idx].clone();
        ran += 1;
        match run_one(&job, &cancel) {
            Ok(result) => {
                queue.jobs[idx].status = "done".into();
                queue.jobs[idx].result = Some(result);
                queue.save(path)?;
                emit(format!("batch {} done ({}/{total})", job.id, idx + 1));
            }
            Err(e) => {
                let cancelled = e.mcp_kind() == "cancelled";
                queue.jobs[idx].status =
                    if cancelled { "cancelled".into() } else { "failed".into() };
                queue.jobs[idx].error = Some(format!("[{}] {e}", e.mcp_kind()));
                queue.save(path)?;
                emit(format!(
                    "batch {} {} ({}/{total}): [{}] {e}",
                    job.id,
                    queue.jobs[idx].status,
                    idx + 1,
                    e.mcp_kind()
                ));
            }
        }
    }
    Ok(queue.summary(path, ran))
}


/// Parallel batch render (templates/perf round). `workers` is
/// clamped to 1..=available_parallelism (CPU cap: never spawn
/// more render threads than cores, whatever the caller asks).
/// Jobs are independent queue entries; status is persisted under
/// a lock after every job exactly like the sequential runner, so
/// resume semantics are identical. Progress events carry a
/// measured ETA: mean finished-job duration x remaining jobs /
/// workers (labelled eta_s, only after the first job finishes —
/// before that there is nothing measured to estimate from).
pub fn run_batch_parallel(
    path: &Path,
    retry_failed: bool,
    workers: usize,
    cancel: Option<crate::CancelFlag>,
    on_event: Option<&(dyn Fn(String) + Sync)>,
) -> Result<BatchSummary> {
    let started = std::time::Instant::now();
    let cores = std::thread::available_parallelism()
        .map(|n| n.get()).unwrap_or(4);
    let workers = workers.clamp(1, cores.max(1));
    if workers == 1 {
        let mut s = run_batch(path, retry_failed, cancel,
            on_event.map(|cb| cb as &dyn Fn(String)))?;
        s.elapsed_ms = started.elapsed().as_millis() as u64;
        return Ok(s);
    }
    let queue = BatchQueue::load(path)?;
    let total = queue.jobs.len();
    let runnable: Vec<usize> = queue.jobs.iter().enumerate()
        .filter(|(_, j)| !(j.status == "done"
            || (j.status == "failed" && !retry_failed)))
        .map(|(i, _)| i).collect();
    let emit = |line: String| {
        if let Some(cb) = on_event { cb(line); }
    };
    emit(format!(
        "batch parallel: {} runnable of {total} job(s), {workers} worker(s) (CPU cap {cores})",
        runnable.len()));
    let shared = std::sync::Mutex::new(queue);
    let next = std::sync::atomic::AtomicUsize::new(0);
    let finished = std::sync::atomic::AtomicUsize::new(0);
    let durations_ms = std::sync::Mutex::new(Vec::<u64>::new());
    let ran = std::sync::atomic::AtomicUsize::new(0);
    let save_err = std::sync::Mutex::new(None::<String>);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::SeqCst);
                if k >= runnable.len() { break; }
                let idx = runnable[k];
                let cancelled = cancel.as_ref()
                    .map(|c| c.load(Ordering::SeqCst)).unwrap_or(false);
                let job = {
                    let mut q = shared.lock().unwrap();
                    if cancelled {
                        q.jobs[idx].status = "cancelled".into();
                        q.jobs[idx].error = Some("cancelled before start".into());
                    } else {
                        q.jobs[idx].status = "running".into();
                        q.jobs[idx].attempts += 1;
                        q.jobs[idx].error = None;
                    }
                    if let Err(e) = q.save(path) {
                        *save_err.lock().unwrap() = Some(e.to_string());
                    }
                    q.jobs[idx].clone()
                };
                if cancelled {
                    emit(format!("batch {} cancelled ({}/{total})", job.id, idx + 1));
                    finished.fetch_add(1, Ordering::SeqCst);
                    continue;
                }
                emit(format!("batch {} running ({}/{total})", job.id, idx + 1));
                ran.fetch_add(1, Ordering::SeqCst);
                let t0 = std::time::Instant::now();
                let outcome = run_one(&job, &cancel);
                let dur = t0.elapsed().as_millis() as u64;
                let done_count = {
                    let mut q = shared.lock().unwrap();
                    match &outcome {
                        Ok(result) => {
                            q.jobs[idx].status = "done".into();
                            q.jobs[idx].result = Some(result.clone());
                        }
                        Err(e) => {
                            q.jobs[idx].status = if e.mcp_kind() == "cancelled" {
                                "cancelled".into()
                            } else { "failed".into() };
                            q.jobs[idx].error =
                                Some(format!("[{}] {e}", e.mcp_kind()));
                        }
                    }
                    if let Err(e) = q.save(path) {
                        *save_err.lock().unwrap() = Some(e.to_string());
                    }
                    q.jobs[idx].status.clone()
                };
                durations_ms.lock().unwrap().push(dur);
                let fin = finished.fetch_add(1, Ordering::SeqCst) + 1;
                let remaining = runnable.len().saturating_sub(fin);
                let eta = {
                    let ds = durations_ms.lock().unwrap();
                    if ds.is_empty() || remaining == 0 {
                        String::new()
                    } else {
                        let mean = ds.iter().sum::<u64>() as f64 / ds.len() as f64;
                        format!(" eta_s={:.1}",
                            mean * remaining as f64 / workers as f64 / 1000.0)
                    }
                };
                match &outcome {
                    Ok(_) => emit(format!(
                        "batch {} done ({}/{total}){eta}", job.id, idx + 1)),
                    Err(e) => emit(format!(
                        "batch {} {} ({}/{total}): [{}] {e}{eta}",
                        job.id, done_count, idx + 1, e.mcp_kind())),
                }
            });
        }
    });
    if let Some(e) = save_err.lock().unwrap().take() {
        return Err(DriverError::Input(format!("batch queue save failed: {e}")));
    }
    let queue = shared.into_inner().unwrap();
    let mut summary = queue.summary(path, ran.load(Ordering::SeqCst));
    summary.workers = workers;
    summary.elapsed_ms = started.elapsed().as_millis() as u64;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_round_trip_and_validation() {
        let dir = std::env::temp_dir().join(format!("ali-batch-{}", std::process::id()));
        let path = dir.join("queue.json");
        let mut q = BatchQueue::default();
        q.add(BatchJob::new("a", "decorate", serde_json::json!({}))).unwrap();
        assert!(q.add(BatchJob::new("a", "decorate", serde_json::json!({}))).is_err());
        assert!(q.add(BatchJob::new("b", "sparkle", serde_json::json!({}))).is_err());
        q.save(&path).unwrap();
        let back = BatchQueue::load(&path).unwrap();
        assert_eq!(back.jobs.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn run_batch_skips_done_and_records_failure() {
        let dir = std::env::temp_dir().join(format!("ali-batch2-{}", std::process::id()));
        let path = dir.join("queue.json");
        let mut q = BatchQueue::default();
        let mut done = BatchJob::new("done1", "decorate", serde_json::json!({}));
        done.status = "done".into();
        q.add(done).unwrap();
        // Decorate with missing source fails honestly, queue continues.
        q.add(BatchJob::new(
            "bad1",
            "decorate",
            serde_json::json!({"source_path":"nope.mp4","output_path":"o.mp4",
                "titles":[{"kind":"lower_third","text":"x"}]}),
        ))
        .unwrap();
        q.save(&path).unwrap();
        let s = run_batch(&path, false, None, None).unwrap();
        assert_eq!((s.done, s.failed, s.ran), (1, 1, 1));
        // Resume: failed not retried without flag.
        let s2 = run_batch(&path, false, None, None).unwrap();
        assert_eq!(s2.ran, 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parallel_batch_runs_and_clamps_workers() {
        let dir = std::env::temp_dir().join(format!("ali-batch3-{}", std::process::id()));
        let path = dir.join("queue.json");
        let mut q = BatchQueue::default();
        for id in ["p1", "p2", "p3"] {
            q.add(BatchJob::new(id, "decorate",
                serde_json::json!({"source_path":"nope.mp4","output_path":"o.mp4",
                    "titles":[{"kind":"lower_third","text":"x"}]}))).unwrap();
        }
        q.save(&path).unwrap();
        let events = std::sync::Mutex::new(Vec::<String>::new());
        let cb = |line: String| events.lock().unwrap().push(line);
        // Asking for 999 workers must clamp to core count.
        let s = run_batch_parallel(&path, false, 999, None, Some(&cb)).unwrap();
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        assert_eq!(s.workers, cores.max(1));
        assert_eq!((s.failed, s.ran), (3, 3));
        assert!(events.lock().unwrap().iter()
            .any(|l| l.contains("CPU cap")), "{:?}", events.lock().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
