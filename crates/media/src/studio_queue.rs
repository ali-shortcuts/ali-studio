//! Batch render queue with pollable progress state (wave 11, lane 2).
//!
//! The wave-10 [`BatchQueue`] stays the scheduling core (priority +
//! FIFO, duplicate rejection). [`StudioQueue`] wraps it with the
//! per-job state a web UI polls: percent, stage, scene counters,
//! timestamps, attempts, output size, cancel/retry. State is plain
//! serde data behind `Arc<Mutex<..>>` ([`SharedQueue`]) so an HTTP
//! handler can snapshot it while a worker thread renders; the exact
//! JSON shape is documented in `docs/studio-wave11.md` and produced
//! by [`StudioQueue::snapshot_json`].

use crate::studio_assets::now_unix;
use crate::studio_project::StudioProject;
use crate::studio_render::{
    preset_by_id, render_project_with_options, BatchQueue, JobStatus, RenderJob, RenderOptions,
    RenderProgress, RenderReport, TtsProvider,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JobState {
    pub progress_percent: f64,
    /// queued | voiceover | scene | concat | captions | mux | done | failed | cancelled
    pub stage: String,
    pub scenes_done: usize,
    pub scenes_total: usize,
    pub message: String,
    pub template_id: Option<String>,
    pub burn_captions: bool,
    pub attempts: u32,
    pub created_unix: u64,
    pub started_unix: Option<u64>,
    pub finished_unix: Option<u64>,
    pub output_bytes: Option<u64>,
    pub cancel_requested: bool,
    /// Burned-caption style id (wave 12).
    #[serde(default = "crate::studio_subtitle::default_caption_style_id")]
    pub caption_style_id: String,
    /// Automatic attempts before the job is marked failed (1..=5).
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    #[serde(default)]
    pub last_error: Option<String>,
    /// Native music bed mixed (ducked) under the voice (wave 14).
    /// `None` = no music. Older queue JSON loads as `None`.
    #[serde(default)]
    pub music_bed_id: Option<String>,
    #[serde(default)]
    pub updated_unix: u64,
}

fn default_max_attempts() -> u32 { 1 }

impl Default for JobState {
    fn default() -> Self {
        Self {
            progress_percent: 0.0,
            stage: "queued".to_string(),
            scenes_done: 0,
            scenes_total: 0,
            message: "Queued".to_string(),
            template_id: None,
            burn_captions: true,
            attempts: 0,
            created_unix: now_unix(),
            started_unix: None,
            finished_unix: None,
            output_bytes: None,
            cancel_requested: false,
            caption_style_id: crate::studio_subtitle::default_caption_style_id(),
            max_attempts: 1,
            last_error: None,
            music_bed_id: None,
            updated_unix: now_unix(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StudioQueue {
    pub queue: BatchQueue,
    pub state: BTreeMap<String, JobState>,
    #[serde(default)]
    pub next_seq: u64,
    /// Paused queues start no new jobs; a running job finishes.
    #[serde(default)]
    pub paused: bool,
}

pub type SharedQueue = Arc<Mutex<StudioQueue>>;

impl StudioQueue {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn shared(self) -> SharedQueue {
        Arc::new(Mutex::new(self))
    }

    /// Generate a collision-free job id (`job-1`, `job-2`, ...).
    pub fn generate_id(&mut self) -> String {
        loop {
            self.next_seq += 1;
            let id = format!("job-{}", self.next_seq);
            if !self.queue.jobs.iter().any(|j| j.id == id) {
                return id;
            }
        }
    }

    pub fn enqueue(
        &mut self,
        job: RenderJob,
        template_id: Option<String>,
        burn_captions: bool,
    ) -> Result<(), String> {
        self.enqueue_with_options(job, template_id, burn_captions, "classic", 1)
    }

    /// Enqueue with caption style + automatic-retry budget (wave 12).
    /// Unknown styles and out-of-range attempt budgets are refused.
    pub fn enqueue_with_options(
        &mut self,
        job: RenderJob,
        template_id: Option<String>,
        burn_captions: bool,
        caption_style_id: &str,
        max_attempts: u32,
    ) -> Result<(), String> {
        self.enqueue_with_render_options(
            job, template_id, burn_captions, caption_style_id, max_attempts, None)
    }

    /// Enqueue with the full render choice set, including the
    /// native music bed (wave 14). Before this, a `music_bed_id`
    /// sent to the API was silently dropped and queued renders
    /// always came out music-free; unknown beds are now refused.
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_with_render_options(
        &mut self,
        job: RenderJob,
        template_id: Option<String>,
        burn_captions: bool,
        caption_style_id: &str,
        max_attempts: u32,
        music_bed_id: Option<&str>,
    ) -> Result<(), String> {
        let style = crate::studio_subtitle::caption_style_by_id(caption_style_id)
            .ok_or_else(|| format!("unknown caption style: {caption_style_id}"))?;
        if !(1..=5).contains(&max_attempts) {
            return Err(format!("max_attempts {max_attempts} out of range 1..=5"));
        }
        let music_bed_id = match music_bed_id {
            None => None,
            Some(id) => Some(
                crate::studio_native::MusicBed::from_id(id)
                    .ok_or_else(|| format!("unknown music bed: {id}"))?
                    .id()
                    .to_string(),
            ),
        };
        let id = job.id.clone();
        self.queue.enqueue(job)?;
        self.state.insert(
            id,
            JobState {
                template_id,
                burn_captions,
                caption_style_id: style.id,
                max_attempts,
                music_bed_id,
                ..JobState::default()
            },
        );
        Ok(())
    }

    pub fn pause(&mut self) { self.paused = true; }
    pub fn resume(&mut self) { self.paused = false; }
    pub fn is_paused(&self) -> bool { self.paused }

    /// Change a queued job's priority (-100..=100, higher first).
    pub fn set_priority(&mut self, id: &str, priority: i32) -> Result<(), String> {
        if !(-100..=100).contains(&priority) {
            return Err(format!("priority {priority} out of range -100..=100"));
        }
        let job = self.queue.jobs.iter_mut().find(|j| j.id == id)
            .ok_or_else(|| format!("unknown job: {id}"))?;
        if job.status != JobStatus::Queued {
            return Err(format!("job {id} is {}; only queued jobs change priority", job.status.id()));
        }
        job.priority = priority;
        Ok(())
    }

    /// Remove one terminal job. Queued/running jobs must be
    /// cancelled/finished first, so work is never silently dropped.
    pub fn remove_job(&mut self, id: &str) -> Result<(), String> {
        let status = self.job(id).map(|j| j.status.clone())
            .ok_or_else(|| format!("unknown job: {id}"))?;
        if !status.is_terminal() {
            return Err(format!("job {id} is {}; cancel it before removal", status.id()));
        }
        self.queue.jobs.retain(|j| j.id != id);
        self.state.remove(id);
        Ok(())
    }

    /// Cancel every queued job (running job is untouched).
    pub fn cancel_all_queued(&mut self) -> usize {
        let ids: Vec<String> = self.queue.jobs.iter()
            .filter(|j| j.status == JobStatus::Queued).map(|j| j.id.clone()).collect();
        let n = ids.len();
        for id in ids { let _ = self.cancel(&id); }
        n
    }

    /// Re-queue every failed/cancelled job. Returns how many.
    pub fn retry_all_finished(&mut self) -> usize {
        let ids: Vec<String> = self.queue.jobs.iter()
            .filter(|j| matches!(j.status, JobStatus::Failed { .. } | JobStatus::Cancelled))
            .map(|j| j.id.clone()).collect();
        let n = ids.len();
        for id in ids { let _ = self.retry(&id); }
        n
    }

    /// Jobs left `running` by a crash/restart go back to `queued`
    /// (attempts preserved, cancel flag cleared). Returns how many.
    pub fn recover_interrupted(&mut self) -> usize {
        let ids: Vec<String> = self.queue.jobs.iter()
            .filter(|j| j.status == JobStatus::Running).map(|j| j.id.clone()).collect();
        for id in &ids {
            self.queue.mark(id, JobStatus::Queued);
            if let Some(state) = self.state.get_mut(id) {
                state.stage = "queued".to_string();
                state.message = "Recovered after restart; queued again".to_string();
                state.progress_percent = 0.0;
                state.scenes_done = 0;
                state.started_unix = None;
                state.finished_unix = None;
                state.cancel_requested = false;
                state.updated_unix = now_unix();
            }
        }
        ids.len()
    }

    /// Repair a loaded queue: state for every job, no orphan state,
    /// clamped progress, sane attempt budgets, collision-free ids,
    /// interrupted running jobs recovered. Returns jobs recovered.
    pub fn repair(&mut self) -> usize {
        let ids: Vec<String> = self.queue.jobs.iter().map(|j| j.id.clone()).collect();
        for id in &ids {
            self.state.entry(id.clone()).or_default();
            if let Some(n) = id.strip_prefix("job-").and_then(|n| n.parse::<u64>().ok()) {
                self.next_seq = self.next_seq.max(n);
            }
        }
        self.state.retain(|id, _| ids.contains(id));
        for state in self.state.values_mut() {
            state.progress_percent = state.progress_percent.clamp(0.0, 100.0);
            if !state.progress_percent.is_finite() { state.progress_percent = 0.0; }
            state.max_attempts = state.max_attempts.clamp(1, 5);
            if crate::studio_subtitle::caption_style_by_id(&state.caption_style_id).is_none() {
                state.caption_style_id = crate::studio_subtitle::default_caption_style_id();
            }
            if let Some(id) = &state.music_bed_id {
                if crate::studio_native::MusicBed::from_id(id).is_none() {
                    state.music_bed_id = None;
                }
            }
        }
        self.recover_interrupted()
    }

    pub fn job(&self, id: &str) -> Option<&RenderJob> {
        self.queue.jobs.iter().find(|j| j.id == id)
    }

    /// Record a renderer progress event. Percent is clamped and never
    /// moves backwards within an attempt.
    pub fn update_progress(&mut self, id: &str, progress: &RenderProgress) {
        if let Some(state) = self.state.get_mut(id) {
            state.progress_percent =
                state.progress_percent.max(progress.percent.clamp(0.0, 100.0));
            state.stage = progress.stage.clone();
            state.scenes_done = progress.scene_index;
            state.scenes_total = progress.scenes_total;
            state.message = progress.message.clone();
            state.updated_unix = now_unix();
        }
    }

    /// Cancel a queued job immediately, or flag a running job so the
    /// worker stops it at the next stage boundary.
    pub fn cancel(&mut self, id: &str) -> Result<(), String> {
        let status = self
            .job(id)
            .map(|j| j.status.clone())
            .ok_or_else(|| format!("unknown job: {id}"))?;
        match status {
            JobStatus::Queued => {
                self.queue.mark(id, JobStatus::Cancelled);
                if let Some(state) = self.state.get_mut(id) {
                    state.stage = "cancelled".to_string();
                    state.message = "Cancelled before start".to_string();
                    state.finished_unix = Some(now_unix());
                }
                Ok(())
            }
            JobStatus::Running => {
                if let Some(state) = self.state.get_mut(id) {
                    state.cancel_requested = true;
                    state.message = "Cancellation requested".to_string();
                }
                Ok(())
            }
            other => Err(format!("job {id} is already {}", other.id())),
        }
    }

    pub fn cancel_requested(&self, id: &str) -> bool {
        self.state.get(id).map(|s| s.cancel_requested).unwrap_or(false)
    }

    /// Re-queue a failed or cancelled job (attempts keep counting).
    pub fn retry(&mut self, id: &str) -> Result<(), String> {
        let status = self
            .job(id)
            .map(|j| j.status.clone())
            .ok_or_else(|| format!("unknown job: {id}"))?;
        if !matches!(status, JobStatus::Failed { .. } | JobStatus::Cancelled) {
            return Err(format!("job {id} is {}; only failed/cancelled jobs retry", status.id()));
        }
        self.queue.mark(id, JobStatus::Queued);
        if let Some(state) = self.state.get_mut(id) {
            state.progress_percent = 0.0;
            state.stage = "queued".to_string();
            state.scenes_done = 0;
            state.message = "Queued for retry".to_string();
            state.started_unix = None;
            state.finished_unix = None;
            state.output_bytes = None;
            state.cancel_requested = false;
        }
        Ok(())
    }

    /// Remove done/failed/cancelled jobs. Returns how many.
    pub fn clear_finished(&mut self) -> usize {
        let before = self.queue.jobs.len();
        let keep: Vec<String> = self
            .queue
            .jobs
            .iter()
            .filter(|j| !j.status.is_terminal())
            .map(|j| j.id.clone())
            .collect();
        self.queue.jobs.retain(|j| keep.contains(&j.id));
        self.state.retain(|id, _| keep.contains(id));
        before - self.queue.jobs.len()
    }

    fn job_json(&self, job: &RenderJob) -> serde_json::Value {
        let state = self.state.get(&job.id).cloned().unwrap_or_default();
        let now = now_unix();
        let elapsed_secs = state.started_unix.map(|t| {
            state.finished_unix.unwrap_or(now).saturating_sub(t)
        });
        let eta_secs = match (job.status.clone(), elapsed_secs) {
            (JobStatus::Running, Some(elapsed))
                if state.progress_percent > 1.0 && state.progress_percent < 100.0 =>
            {
                Some(((elapsed as f64) * (100.0 - state.progress_percent)
                    / state.progress_percent).round() as u64)
            }
            _ => None,
        };
        let error = match &job.status {
            JobStatus::Failed { message } => serde_json::json!(message),
            _ => serde_json::Value::Null,
        };
        serde_json::json!({
            "id": job.id,
            "project_name": job.project_name,
            "preset_id": job.preset_id,
            "template_id": state.template_id,
            "output_path": job.output_path,
            "priority": job.priority,
            "status": job.status.id(),
            "progress_percent": (state.progress_percent * 10.0).round() / 10.0,
            "stage": state.stage,
            "scenes_done": state.scenes_done,
            "scenes_total": state.scenes_total,
            "message": state.message,
            "burn_captions": state.burn_captions,
            "attempts": state.attempts,
            "created_unix": state.created_unix,
            "started_unix": state.started_unix,
            "finished_unix": state.finished_unix,
            "output_bytes": state.output_bytes,
            "cancel_requested": state.cancel_requested,
            "caption_style_id": state.caption_style_id,
            "music_bed_id": state.music_bed_id,
            "max_attempts": state.max_attempts,
            "last_error": state.last_error,
            "updated_unix": state.updated_unix,
            "elapsed_secs": elapsed_secs,
            "eta_secs": eta_secs,
            "error": error,
        })
    }

    /// The pollable snapshot. Shape is a contract with the web UI;
    /// see `docs/studio-wave11.md`.
    pub fn snapshot_json(&self) -> serde_json::Value {
        let (mut queued, mut running, mut done, mut failed, mut cancelled) = (0, 0, 0, 0, 0);
        let mut percent_sum = 0.0;
        for job in &self.queue.jobs {
            match job.status {
                JobStatus::Queued => queued += 1,
                JobStatus::Running => running += 1,
                JobStatus::Done => done += 1,
                JobStatus::Failed { .. } => failed += 1,
                JobStatus::Cancelled => cancelled += 1,
            }
            percent_sum += match job.status {
                JobStatus::Done => 100.0,
                _ => self
                    .state
                    .get(&job.id)
                    .map(|s| s.progress_percent)
                    .unwrap_or(0.0),
            };
        }
        let overall = if self.queue.jobs.is_empty() {
            100.0
        } else {
            percent_sum / self.queue.jobs.len() as f64
        };
        serde_json::json!({
            "version": 1,
            "generated_unix": now_unix(),
            "counts": {
                "queued": queued,
                "running": running,
                "done": done,
                "failed": failed,
                "cancelled": cancelled,
                "total": self.queue.jobs.len(),
            },
            "overall_percent": (overall * 10.0).round() / 10.0,
            "paused": self.paused,
            "jobs": self.queue.jobs.iter().map(|j| self.job_json(j)).collect::<Vec<_>>(),
        })
    }

    pub fn job_snapshot_json(&self, id: &str) -> Option<serde_json::Value> {
        self.job(id).map(|job| self.job_json(job))
    }

    /// Persist queue + state atomically; reload with [`Self::load`].
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(
            &tmp,
            serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".to_string()),
        )?;
        std::fs::rename(&tmp, path)
    }

    /// Load and repair: a queue saved mid-render (running jobs,
    /// missing/orphan state, stale counters) comes back runnable.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read queue {}: {e}", path.display()))?;
        let mut queue: Self =
            serde_json::from_str(&text).map_err(|e| format!("invalid queue JSON: {e}"))?;
        queue.repair();
        Ok(queue)
    }
}

/// Drain a shared queue on the calling thread (spawn it on a worker
/// thread from the server). Progress events lock the shared state
/// briefly, so HTTP polls always see fresh percent/stage; a cancel
/// request makes the renderer stop at the next stage boundary.
/// Returns one outcome per executed job, in execution order.
pub fn run_shared_queue<F>(
    shared: &SharedQueue,
    provider: &TtsProvider,
    work_root: &Path,
    mut resolve: F,
) -> Vec<Result<RenderReport, String>>
where
    F: FnMut(&RenderJob) -> Option<StudioProject>,
{
    let mut outcomes = Vec::new();
    loop {
        let next = {
            let mut guard = shared.lock().unwrap();
            if guard.paused {
                None
            } else {
            match guard.queue.next_pending() {
                Some(job) => {
                    if let Some(state) = guard.state.get_mut(&job.id) {
                        state.attempts += 1;
                        state.started_unix = Some(now_unix());
                        state.finished_unix = None;
                        state.stage = "preparing".to_string();
                        state.message = "Starting render".to_string();
                        state.progress_percent = 0.0;
                    }
                    Some(job)
                }
                None => None,
            }
            }
        };
        let Some(job) = next else { break };
        let (burn_captions, caption_style_id, max_attempts, attempts, music_bed_id) = {
            let guard = shared.lock().unwrap();
            guard.state.get(&job.id)
                .map(|s| (s.burn_captions, s.caption_style_id.clone(),
                          s.max_attempts, s.attempts, s.music_bed_id.clone()))
                .unwrap_or((true, "classic".to_string(), 1, 1, None))
        };
        let result = resolve(&job)
            .ok_or_else(|| format!("no project resolved for job {}", job.id))
            .and_then(|project| {
                let preset = preset_by_id(&job.preset_id)
                    .ok_or_else(|| format!("unknown preset: {}", job.preset_id))?;
                let options = RenderOptions {
                    burn_captions,
                    caption_style_id: caption_style_id.clone(),
                    music_bed_id: music_bed_id.clone(),
                    ..RenderOptions::default()
                };
                let job_id = job.id.clone();
                let shared_cb = Arc::clone(shared);
                render_project_with_options(
                    &project,
                    &preset,
                    Path::new(&job.output_path),
                    &work_root.join(&job.id),
                    provider,
                    &options,
                    &mut |progress| {
                        let mut guard = shared_cb.lock().unwrap();
                        guard.update_progress(&job_id, progress);
                        !guard.cancel_requested(&job_id)
                    },
                )
            });
        {
            let mut guard = shared.lock().unwrap();
            match &result {
                Ok(report) => {
                    guard.queue.mark(&job.id, JobStatus::Done);
                    if let Some(state) = guard.state.get_mut(&job.id) {
                        state.progress_percent = 100.0;
                        state.stage = "done".to_string();
                        state.message = "Render complete".to_string();
                        state.output_bytes = Some(report.output_bytes);
                        state.finished_unix = Some(now_unix());
                    }
                }
                Err(e) if e == "cancelled by user" => {
                    guard.queue.mark(&job.id, JobStatus::Cancelled);
                    if let Some(state) = guard.state.get_mut(&job.id) {
                        state.stage = "cancelled".to_string();
                        state.message = "Cancelled by user".to_string();
                        state.finished_unix = Some(now_unix());
                    }
                }
                Err(e) if attempts < max_attempts => {
                    // Automatic retry within the job's attempt budget;
                    // only the final outcome is reported to the caller.
                    guard.queue.mark(&job.id, JobStatus::Queued);
                    if let Some(state) = guard.state.get_mut(&job.id) {
                        state.stage = "queued".to_string();
                        state.message = format!(
                            "Attempt {attempts}/{max_attempts} failed; retrying: {e}"
                        );
                        state.last_error = Some(e.clone());
                        state.progress_percent = 0.0;
                        state.scenes_done = 0;
                        state.started_unix = None;
                        state.updated_unix = now_unix();
                    }
                }
                Err(e) => {
                    guard.queue.mark(
                        &job.id,
                        JobStatus::Failed { message: e.clone() },
                    );
                    if let Some(state) = guard.state.get_mut(&job.id) {
                        state.stage = "failed".to_string();
                        state.message = e.clone();
                        state.last_error = Some(e.clone());
                        state.finished_unix = Some(now_unix());
                        state.updated_unix = now_unix();
                    }
                }
            }
        }
        let retrying = result.is_err()
            && !matches!(&result, Err(e) if e == "cancelled by user")
            && attempts < max_attempts;
        if !retrying {
            outcomes.push(result);
        }
    }
    outcomes
}

/// Convenience: work directory default for a queue file location.
pub fn default_work_root(queue_file: &Path) -> PathBuf {
    queue_file
        .parent()
        .map(|p| p.join("studio-work"))
        .unwrap_or_else(|| PathBuf::from("studio-work"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(id: &str, out: &str) -> RenderJob {
        RenderJob {
            id: id.into(),
            project_name: "demo".into(),
            preset_id: "youtube-720".into(),
            output_path: out.into(),
            priority: 0,
            status: JobStatus::Queued,
        }
    }

    #[test]
    fn snapshot_shape_progress_and_cancel_retry() {
        let mut q = StudioQueue::new();
        q.enqueue(job("a", "a.mp4"), Some("news".into()), true).unwrap();
        q.enqueue(job("b", "b.mp4"), None, false).unwrap();
        assert!(q.enqueue(job("a", "x.mp4"), None, true).is_err());

        q.update_progress(
            "a",
            &RenderProgress {
                stage: "scene".into(),
                scene_index: 2,
                scenes_total: 5,
                percent: 40.0,
                message: "Rendered scene 2/5".into(),
            },
        );
        // Percent never moves backwards.
        q.update_progress(
            "a",
            &RenderProgress {
                stage: "scene".into(),
                scene_index: 2,
                scenes_total: 5,
                percent: 10.0,
                message: "stale".into(),
            },
        );
        let snap = q.snapshot_json();
        assert_eq!(snap["version"], 1);
        assert_eq!(snap["counts"]["queued"], 2);
        assert_eq!(snap["counts"]["total"], 2);
        let a = &snap["jobs"][0];
        assert_eq!(a["id"], "a");
        assert_eq!(a["status"], "queued");
        assert_eq!(a["progress_percent"], 40.0);
        assert_eq!(a["stage"], "scene");
        assert_eq!(a["template_id"], "news");
        assert_eq!(a["burn_captions"], true);
        assert!(a["error"].is_null());

        // Cancel queued -> cancelled; retry -> queued again.
        q.cancel("b").unwrap();
        assert_eq!(q.snapshot_json()["counts"]["cancelled"], 1);
        assert!(q.cancel("b").is_err());
        q.retry("b").unwrap();
        assert_eq!(q.job_snapshot_json("b").unwrap()["status"], "queued");
        assert!(q.retry("b").is_err()); // not failed/cancelled
        assert!(q.cancel("nope").is_err());
        assert!(q.job_snapshot_json("nope").is_none());

        // Generated ids never collide with existing ones.
        let id = q.generate_id();
        q.enqueue(job(&id, "c.mp4"), None, true).unwrap();
        assert_ne!(q.generate_id(), id);
    }

    #[test]
    fn shared_runner_marks_failures_and_persists() {
        let mut q = StudioQueue::new();
        q.enqueue(job("a", "a.mp4"), None, true).unwrap();
        q.enqueue(job("b", "b.mp4"), None, true).unwrap();
        let shared = q.shared();
        // No project resolves: both fail, neither blocks the other.
        let outcomes = run_shared_queue(
            &shared,
            &TtsProvider::TonePlaceholder,
            Path::new("work"),
            |_| None,
        );
        assert_eq!(outcomes.len(), 2);
        assert!(outcomes.iter().all(|o| o.is_err()));
        let snap = shared.lock().unwrap().snapshot_json();
        assert_eq!(snap["counts"]["failed"], 2);
        assert_eq!(snap["jobs"][0]["attempts"], 1);
        assert_eq!(snap["jobs"][0]["stage"], "failed");
        assert!(snap["jobs"][0]["error"].as_str().unwrap().contains("no project"));

        let dir = std::env::temp_dir().join(format!("studio-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("queue.json");
        shared.lock().unwrap().save(&path).unwrap();
        let loaded = StudioQueue::load(&path).unwrap();
        assert_eq!(loaded.snapshot_json()["counts"]["failed"], 2);
        let mut loaded = loaded;
        assert_eq!(loaded.clear_finished(), 2);
        assert_eq!(loaded.snapshot_json()["overall_percent"], 100.0);
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn music_bed_is_kept_validated_and_persisted() {
        // Wave 14 regression: music_bed_id used to be silently
        // dropped between the API and the queued render.
        let mut q = StudioQueue::new();
        q.enqueue_with_render_options(
            job("m", "m.mp4"), Some("promo".into()), true,
            "bold-yellow", 2, Some("calm-pad")).unwrap();
        assert_eq!(q.job_snapshot_json("m").unwrap()["music_bed_id"], "calm-pad");
        assert!(q.enqueue_with_render_options(
            job("x", "x.mp4"), None, true, "classic", 1, Some("orchestra")).is_err());
        assert!(q.job("x").is_none());
        let dir = std::env::temp_dir().join(format!("studio-queue-w14-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("queue.json");
        q.save(&path).unwrap();
        let loaded = StudioQueue::load(&path).unwrap();
        assert_eq!(loaded.job_snapshot_json("m").unwrap()["music_bed_id"], "calm-pad");
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pause_priority_remove_bulk_and_recovery() {
        let mut q = StudioQueue::new();
        q.enqueue_with_options(job("a", "a.mp4"), None, true, "bold-yellow", 3).unwrap();
        q.enqueue(job("b", "b.mp4"), None, true).unwrap();
        q.enqueue(job("c", "c.mp4"), None, true).unwrap();
        assert!(q.enqueue_with_options(job("d", "d.mp4"), None, true, "nope", 1).is_err());
        assert!(q.enqueue_with_options(job("d", "d.mp4"), None, true, "classic", 9).is_err());
        let snap = q.snapshot_json();
        assert_eq!(snap["jobs"][0]["caption_style_id"], "bold-yellow");
        assert_eq!(snap["jobs"][0]["max_attempts"], 3);
        assert_eq!(snap["paused"], false);
        // Priority change only while queued.
        q.set_priority("c", 50).unwrap();
        assert!(q.set_priority("c", 500).is_err());
        assert!(q.remove_job("c").is_err()); // queued: cancel first
        // Pause: runner starts nothing.
        q.pause();
        let shared = q.shared();
        let outcomes = run_shared_queue(&shared, &TtsProvider::TonePlaceholder, Path::new("work"), |_| None);
        assert!(outcomes.is_empty());
        assert_eq!(shared.lock().unwrap().snapshot_json()["counts"]["queued"], 3);
        // Resume + auto-retry: a (3 attempts) fails finally, b/c once each.
        shared.lock().unwrap().resume();
        let outcomes = run_shared_queue(&shared, &TtsProvider::TonePlaceholder, Path::new("work"), |_| None);
        assert_eq!(outcomes.len(), 3);
        let snap = shared.lock().unwrap().snapshot_json();
        assert_eq!(snap["counts"]["failed"], 3);
        let a = snap["jobs"].as_array().unwrap().iter().find(|j| j["id"] == "a").unwrap();
        assert_eq!(a["attempts"], 3);
        assert!(a["last_error"].as_str().unwrap().contains("no project"));
        // Bulk retry, bulk cancel, remove terminal.
        let mut q = shared.lock().unwrap().clone();
        assert_eq!(q.retry_all_finished(), 3);
        assert_eq!(q.cancel_all_queued(), 3);
        q.remove_job("a").unwrap();
        assert!(q.job("a").is_none());
        // Recovery: a persisted running job reloads as queued, repaired.
        let mut q2 = StudioQueue::new();
        q2.enqueue(job("job-7", "x.mp4"), None, true).unwrap();
        q2.queue.mark("job-7", JobStatus::Running);
        q2.state.get_mut("job-7").unwrap().progress_percent = 250.0;
        q2.state.insert("orphan".into(), JobState::default());
        let dir = std::env::temp_dir().join(format!("studio-queue-w12-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("queue.json");
        q2.save(&path).unwrap();
        let mut loaded = StudioQueue::load(&path).unwrap();
        let snap = loaded.snapshot_json();
        assert_eq!(snap["counts"]["queued"], 1);
        assert_eq!(snap["counts"]["running"], 0);
        assert_eq!(snap["jobs"][0]["progress_percent"], 0.0);
        assert!(snap["jobs"][0]["message"].as_str().unwrap().contains("Recovered"));
        assert!(!loaded.state.contains_key("orphan"));
        assert_ne!(loaded.generate_id(), "job-7");
        // Old queue JSON (no wave-12 fields) still loads.
        let old = r#"{"queue":{"jobs":[{"id":"job-1","project_name":"p","preset_id":"youtube-720","output_path":"a.mp4","priority":0,"status":"Queued"}]},"state":{"job-1":{"progress_percent":0.0,"stage":"queued","scenes_done":0,"scenes_total":0,"message":"Queued","template_id":null,"burn_captions":true,"attempts":0,"created_unix":1,"started_unix":null,"finished_unix":null,"output_bytes":null,"cancel_requested":false}},"next_seq":1}"#;
        std::fs::write(&path, old).unwrap();
        let loaded = StudioQueue::load(&path).unwrap();
        assert_eq!(loaded.snapshot_json()["jobs"][0]["caption_style_id"], "classic");
        assert_eq!(loaded.snapshot_json()["jobs"][0]["max_attempts"], 1);
        std::fs::remove_dir_all(&dir).ok();
    }
}
