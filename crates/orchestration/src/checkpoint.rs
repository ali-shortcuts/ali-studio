//! DAG persistence: checkpoint save/load, resume, append-only event log.
//!
//! A checkpoint is a single JSON file holding every task (in insertion
//! order) with its status and result. Saving is write-temp-then-rename so
//! a crash mid-save never leaves a torn checkpoint behind.
//!
//! Resume semantics ([`resume_dag`] / [`resume_checkpoint`]):
//! - `Done` tasks are kept as-is (with results) and never re-run —
//!   [`Dag::ready`] only yields `Pending` tasks, so they are skipped.
//! - `Running` tasks were in flight when the process died, so their
//!   outcome is unknown: they are requeued as `Pending` and any partial
//!   result is cleared.
//! - `Pending`, `Failed`, and `Blocked` tasks are preserved unchanged
//!   (fail-closed: a failed task is not silently retried on resume).
//!
//! The event log is append-only JSONL (one JSON object per line), in the
//! same spirit as [`crate::Memory`]. Appends never rewrite earlier lines,
//! and reading tolerates a torn final line from a crash mid-append.
//!
//! Integrity (format v2): every checkpoint carries a SHA-256 checksum
//! over its canonical payload plus a monotonic `generation`. A v2 file
//! with a missing/mismatched checksum is corrupt and rejected; legacy
//! v1 files (no checksum) still load and are upgraded on next save.
//! [`CheckpointStore`] also rotates the previous valid checkpoint to
//! `checkpoint.prev.json`; resume falls back to it if the primary is
//! corrupt, and says so in the report — never silently.
//!
//! Bug monitor: checkpoint save/load/resume and memory save/load
//! record start/finish/fail pairs in the one unified bug file with
//! the exact fault cause code (checksum mismatch/absent, parse,
//! version, hash-chain break, IO); paths and contents never recorded.
//! See [`crate::monitor`].
//!
//! Provenance memory ([`ProvenanceMemory`]) lives here too: records with
//! source, timestamp and confidence, linear supersede chains, a hash
//! chain over the record sequence (tamper/reorder/deletion-evident),
//! and an explicit compaction/pruning policy. It can be embedded in a
//! checkpoint so a resumed run recovers its memory with the DAG.

use crate::monitor::{classify_failure_text, dependency_blocked_cause, point, MonitorOp, MonitorSink};
use crate::{Dag, Task, TaskStatus};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use unified_core::bug_monitor::{Cause, EventKind, Outcome};

/// In-process per-path save lock. Concurrent saves of the SAME
/// checkpoint path (parallel nodes sharing a file, two store
/// handles on one dir) must serialize their read-rotate-write
/// sequence, or generations collide and the backup copy can tear.
/// Distinct paths never block each other. (Cross-process writers
/// still need external coordination; the atomic rename keeps each
/// individual file whole regardless.)
pub(crate) fn path_lock(path: &Path) -> std::sync::Arc<std::sync::Mutex<()>> {
    use std::sync::{Arc, Mutex, OnceLock};
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>> = OnceLock::new();
    let registry = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut map = registry.lock().unwrap_or_else(|p| p.into_inner());
    // Opportunistic cleanup so distinct-path churn cannot grow the
    // registry without bound: drop entries nobody else holds.
    if map.len() > 256 {
        map.retain(|_, lock| Arc::strong_count(lock) > 1);
    }
    Arc::clone(map.entry(path.to_path_buf()).or_insert_with(|| Arc::new(Mutex::new(()))))
}

/// Whether `e` is a transient Windows sharing/access conflict
/// (`ERROR_ACCESS_DENIED` 5, `ERROR_SHARING_VIOLATION` 32,
/// `ERROR_LOCK_VIOLATION` 33): the destination of a rename is
/// momentarily open in a reader, a scanner holds the just-written
/// temp file, or a name is delete-pending. These clear on their
/// own; on Unix the same errnos are genuine permission errors.
fn is_transient_windows_conflict(e: &std::io::Error) -> bool {
    #[cfg(windows)]
    {
        matches!(e.raw_os_error(), Some(5 | 32 | 33))
    }
    #[cfg(not(windows))]
    {
        let _ = e;
        false
    }
}

/// Rename `tmp` over `path`, retrying briefly through transient
/// Windows sharing conflicts. `std::fs::rename` on Windows is
/// `MoveFileExW` with `MOVEFILE_REPLACE_EXISTING`, so replacing an
/// existing destination is not itself the problem — replacing one
/// that is still open elsewhere is, and that clears quickly.
fn rename_retrying(tmp: &Path, path: &Path) -> std::io::Result<()> {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    let mut delay = std::time::Duration::from_millis(5);
    loop {
        match std::fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_windows_conflict(&e) && std::time::Instant::now() < deadline => {
                std::thread::sleep(delay);
                delay = (delay * 2).min(std::time::Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Atomic file replace: write sibling temp, fsync, rename over target.
/// Readers only ever see a complete old or complete new file.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("create dir {}: {e}", parent.display()))?;
        }
    }
    // Unique per call, not just per process: concurrent saves from
    // threads of one process must not share a temp file.
    static TMP_COUNTER: std::sync::atomic::AtomicUsize =
        std::sync::atomic::AtomicUsize::new(0);
    let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let tmp = path.with_extension(format!("tmp-{}-{n}", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("create {}: {e}", tmp.display()))?;
        f.write_all(bytes)
            .and_then(|()| f.sync_all())
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
    }
    if let Err(first) = rename_retrying(&tmp, path) {
        // Last resort, Windows only, and only when the failure is
        // about the existing destination (a sharing/access
        // conflict that outlasted the retries, or AlreadyExists):
        // remove it, then rename. Any other failure (missing temp,
        // unwritable directory, ...) must leave the old file
        // untouched — deleting the destination and then failing
        // anyway would destroy the previous checkpoint. The
        // second rename retries too: removing a still-open
        // destination leaves the name delete-pending, and renaming
        // onto it fails until the holder closes.
        let dest_conflict = cfg!(windows)
            && (is_transient_windows_conflict(&first)
                || first.kind() == std::io::ErrorKind::AlreadyExists);
        if !dest_conflict {
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("rename to {}: {first}", path.display()));
        }
        let _ = std::fs::remove_file(path);
        rename_retrying(&tmp, path).map_err(|e| {
            let _ = std::fs::remove_file(&tmp);
            format!("rename to {}: {e}", path.display())
        })?;
    }
    // Durability of the rename itself (best-effort, Unix).
    #[cfg(unix)]
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if let Ok(dir) = std::fs::File::open(parent) {
            let _ = dir.sync_all();
        }
    }
    Ok(())
}


/// Cap on a checkpoint / provenance-memory file accepted by the
/// loaders. A corrupt or hostile file must fail on size before it
/// is read into memory whole.
pub const MAX_CHECKPOINT_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// Cap on the append-only event log accepted by `read_all`
/// (compact it before it grows past this).
pub const MAX_EVENT_LOG_FILE_BYTES: u64 = 64 * 1024 * 1024;

/// Bounded file read: metadata size check first, then a capped
/// reader so a file growing during the read still cannot allocate
/// without bound. `Err` distinguishes too-large from other IO.
fn read_bounded(path: &Path, cap: u64) -> Result<String, BoundedReadError> {
    use std::io::Read as _;
    let meta = std::fs::metadata(path).map_err(BoundedReadError::Io)?;
    if meta.len() > cap {
        return Err(BoundedReadError::TooLarge(meta.len()));
    }
    let file = std::fs::File::open(path).map_err(BoundedReadError::Io)?;
    let mut buf = Vec::new();
    file.take(cap + 1)
        .read_to_end(&mut buf)
        .map_err(BoundedReadError::Io)?;
    if buf.len() as u64 > cap {
        return Err(BoundedReadError::TooLarge(buf.len() as u64));
    }
    String::from_utf8(buf).map_err(|e| {
        BoundedReadError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
    })
}

enum BoundedReadError {
    Io(std::io::Error),
    TooLarge(u64),
}

/// Whether a checkpoint's integrity was actually checked.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ChecksumStatus {
    /// v2 checksum present and matches the payload.
    Verified,
    /// Legacy v1 file: no checksum existed to check.
    LegacyUnchecked,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct IntegrityReport {
    pub version: u32,
    pub generation: u64,
    pub checksum: ChecksumStatus,
    pub tasks: usize,
    pub memory_records: usize,
}

/// On-disk checkpoint format. `tasks` is stored in DAG insertion order,
/// which doubles as the restored `Dag::order`. `memory` is the embedded
/// provenance memory (empty for DAG-only checkpoints).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Checkpoint {
    pub version: u32,
    pub saved_at_ms: u64,
    pub tasks: Vec<Task>,
    /// Monotonic save counter (0 for a standalone `from_dag`; the store
    /// increments it per save). A resume seeing a lower generation than
    /// expected knows it recovered an older state.
    #[serde(default)]
    pub generation: u64,
    #[serde(default)]
    pub memory: ProvenanceMemory,
    /// SHA-256 hex over the canonical payload (this struct serialized
    /// with `checksum: None`, domain-prefixed). `None` only in legacy
    /// v1 files or a not-yet-saved hand-built struct.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checksum: Option<String>,
}

impl Checkpoint {
    pub const VERSION: u32 = 2;
    pub const MIN_SUPPORTED_VERSION: u32 = 1;

    pub fn from_dag(dag: &Dag) -> Self {
        Self::from_parts(dag, ProvenanceMemory::default(), 0)
    }

    pub fn from_parts(dag: &Dag, memory: ProvenanceMemory, generation: u64) -> Self {
        let mut cp = Self {
            version: Self::VERSION,
            saved_at_ms: unified_core::now_ms() as u64,
            tasks: {
                // Insertion order first, then any task a hand-built
                // DAG forgot to list in `order` (sorted by id for
                // determinism). Silently dropping it would lose work
                // on resume; duplicating it would fail integrity.
                let mut seen = HashSet::new();
                let mut tasks: Vec<Task> = dag
                    .order
                    .iter()
                    .filter(|id| seen.insert((*id).clone()))
                    .filter_map(|id| dag.tasks.get(id).cloned())
                    .collect();
                let mut missing: Vec<&Task> = dag
                    .tasks
                    .values()
                    .filter(|t| !seen.contains(&t.id))
                    .collect();
                missing.sort_by(|a, b| a.id.cmp(&b.id));
                tasks.extend(missing.into_iter().cloned());
                tasks
            },
            generation,
            memory,
            checksum: None,
        };
        cp.stamp_checksum();
        cp
    }

    fn compute_checksum(&self) -> String {
        let mut bare = self.clone();
        bare.checksum = None;
        // Field order is fixed by the struct and there are no maps in
        // the payload, so this serialization is canonical.
        let payload = serde_json::to_vec(&bare).unwrap_or_default();
        let mut input = b"unified-checkpoint-v2\n".to_vec();
        input.extend_from_slice(&payload);
        unified_core::bug_monitor::sha256_hex(&input)
    }

    pub fn stamp_checksum(&mut self) {
        self.checksum = Some(self.compute_checksum());
    }

    /// Full integrity check: supported version, checksum (required and
    /// matching for v2), unique non-empty task ids, no self-dependency
    /// or dependency cycle, and a valid provenance-memory chain.
    /// Dependencies on absent tasks stay allowed (forward references,
    /// matching `Dag::add`); such tasks simply never become ready.
    pub fn verify_integrity(&self) -> Result<IntegrityReport, String> {
        self.verify_integrity_inner().map_err(|(_, msg)| msg)
    }

    /// Like [`Self::verify_integrity`] but also returns the stable
    /// bug-monitor cause code for the exact fault, so callers record
    /// the root cause without parsing the message text.
    fn verify_integrity_inner(&self) -> Result<IntegrityReport, (&'static str, String)> {
        if !(Self::MIN_SUPPORTED_VERSION..=Self::VERSION).contains(&self.version) {
            return Err((
                "CHECKPOINT_VERSION_UNSUPPORTED_CONFIG",
                format!(
                    "unsupported checkpoint version {} (supported {}..={})",
                    self.version,
                    Self::MIN_SUPPORTED_VERSION,
                    Self::VERSION
                ),
            ));
        }
        let checksum = match &self.checksum {
            Some(stored) => {
                if *stored != self.compute_checksum() {
                    return Err((
                        "CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL",
                        "corrupt checkpoint: checksum mismatch (tampered or torn write)"
                            .into(),
                    ));
                }
                ChecksumStatus::Verified
            }
            None if self.version >= 2 => {
                return Err((
                    "CHECKPOINT_CHECKSUM_ABSENT_INTERNAL",
                    "corrupt checkpoint: v2 checkpoint without checksum".into(),
                ));
            }
            None => ChecksumStatus::LegacyUnchecked,
        };
        let mut ids = HashSet::new();
        for task in &self.tasks {
            if task.id.trim().is_empty() {
                return Err((
                    "CHECKPOINT_EMPTY_TASK_ID_CONFIG",
                    "corrupt checkpoint: empty task id".into(),
                ));
            }
            if !ids.insert(task.id.as_str()) {
                return Err((
                    "CHECKPOINT_DUPLICATE_TASK_ID_CONFIG",
                    format!("corrupt checkpoint: duplicate task id: {}", task.id),
                ));
            }
            {
                let mut deps = HashSet::new();
                if task.depends_on.iter().any(|d| !deps.insert(d.as_str())) {
                    return Err((
                        "CHECKPOINT_DUPLICATE_DEPENDENCY_CONFIG",
                        format!(
                            "corrupt checkpoint: task {} lists a dependency twice",
                            task.id
                        ),
                    ));
                }
            }
            if task.depends_on.iter().any(|d| d == &task.id) {
                return Err((
                    "CHECKPOINT_SELF_DEPENDENCY_CONFIG",
                    format!("corrupt checkpoint: task {} depends on itself", task.id),
                ));
            }
        }
        // Cycle check over present tasks (absent deps cannot cycle).
        let deps: HashMap<&str, &[String]> = self
            .tasks
            .iter()
            .map(|t| (t.id.as_str(), t.depends_on.as_slice()))
            .collect();
        // Iterative DFS: a crafted checkpoint with a very deep
        // dependency chain must be rejected/accepted, never crash
        // the loader with a stack overflow.
        #[derive(Clone, Copy, PartialEq)]
        enum Mark { Visiting, Done }
        let mut marks: HashMap<&str, Mark> = HashMap::new();
        for task in &self.tasks {
            if marks.get(task.id.as_str()) == Some(&Mark::Done) {
                continue;
            }
            // (id, children-expanded?) frames.
            let mut stack: Vec<(&str, bool)> = vec![(task.id.as_str(), false)];
            while let Some((id, expanded)) = stack.pop() {
                if expanded {
                    marks.insert(id, Mark::Done);
                    continue;
                }
                match marks.get(id) {
                    Some(Mark::Done) => continue,
                    Some(Mark::Visiting) => {
                        return Err((
                            "CHECKPOINT_DEPENDENCY_CYCLE_CONFIG",
                            format!("corrupt checkpoint: dependency cycle at {id}"),
                        ));
                    }
                    None => {}
                }
                marks.insert(id, Mark::Visiting);
                stack.push((id, true));
                if let Some(ds) = deps.get(id) {
                    for d in *ds {
                        if deps.contains_key(d.as_str()) {
                            stack.push((d.as_str(), false));
                        }
                    }
                }
            }
        }
        self.memory.verify_inner()?;
        Ok(IntegrityReport {
            version: self.version,
            generation: self.generation,
            checksum,
            tasks: self.tasks.len(),
            memory_records: self.memory.records.len(),
        })
    }

    /// Upgrade a legacy checkpoint in place to the current format
    /// (version + checksum). Tasks, generation and `saved_at_ms` are
    /// preserved; a no-op for an already-current, verified checkpoint.
    pub fn migrate(&mut self) -> Result<(), String> {
        self.migrate_with_monitor(&MonitorSink::default())
    }

    /// [`Self::migrate`] with an explicit bug-monitor sink; an
    /// integrity fault is recorded with its exact cause code.
    pub fn migrate_with_monitor(&mut self, sink: &MonitorSink) -> Result<(), String> {
        if let Err((code, msg)) = self.verify_integrity_inner() {
            point(sink, EventKind::Storage, "checkpoint-migrate", Outcome::Failed,
                Some(Cause::new(code)), None,
                |e| e.detail_int("version", self.version as i64)
                    .detail_int("generation", self.generation as i64));
            return Err(msg);
        }
        self.version = Self::VERSION;
        self.stamp_checksum();
        Ok(())
    }

    /// Rebuild the DAG, preserving task order. Corrupt files (see
    /// [`Self::verify_integrity`]) are rejected, never partially loaded.
    pub fn into_dag(self) -> Result<Dag, String> {
        Ok(self.into_parts()?.0)
    }

    pub fn into_dag_with_monitor(self, sink: &MonitorSink) -> Result<Dag, String> {
        Ok(self.into_parts_with_monitor(sink)?.0)
    }

    /// Like [`Self::into_dag`] but also returns the embedded provenance
    /// memory and the integrity report.
    pub fn into_parts(self) -> Result<(Dag, ProvenanceMemory, IntegrityReport), String> {
        self.into_parts_with_monitor(&MonitorSink::default())
    }

    /// [`Self::into_parts`] with an explicit sink. The restored DAG
    /// carries the same sink, so its later task events land in the
    /// same bug file.
    pub fn into_parts_with_monitor(
        self,
        sink: &MonitorSink,
    ) -> Result<(Dag, ProvenanceMemory, IntegrityReport), String> {
        let report = match self.verify_integrity_inner() {
            Ok(report) => report,
            Err((code, msg)) => {
                point(sink, EventKind::Storage, "checkpoint-load", Outcome::Failed,
                    Some(Cause::new(code)), None,
                    |e| e.detail_int("version", self.version as i64)
                        .detail_int("generation", self.generation as i64)
                        .detail_int("tasks_count", self.tasks.len() as i64));
                return Err(msg);
            }
        };
        let mut dag = Dag { bug_monitor: sink.clone(), ..Dag::default() };
        for task in self.tasks {
            dag.order.push(task.id.clone());
            dag.tasks.insert(task.id.clone(), task);
        }
        Ok((dag, self.memory, report))
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        self.save_to_with_monitor(path, &MonitorSink::default())
    }

    /// [`Self::save_to`] with an explicit sink: one `checkpoint-save`
    /// start/finish/fail pair. The file path is never recorded.
    pub fn save_to_with_monitor(&self, path: &Path, sink: &MonitorSink) -> Result<(), String> {
        let op = MonitorOp::begin(sink, EventKind::Storage, "checkpoint-save", None, |e| {
            e.detail_int("version", self.version as i64)
                .detail_int("generation", self.generation as i64)
                .detail_int("tasks_count", self.tasks.len() as i64)
                .detail_int("memory_records_count", self.memory.records.len() as i64)
        });
        // Saving is authoring: a legacy/unstamped struct is upgraded and
        // stamped; a struct whose checksum no longer matches its payload
        // was mutated after stamping and is refused, not re-stamped over.
        let mut out = self.clone();
        if out.checksum.is_none() {
            out.version = Self::VERSION;
            out.stamp_checksum();
        }
        if let Err((code, msg)) = out.verify_integrity_inner() {
            op.fail(Cause::new(code), Outcome::Failed, |e| {
                e.detail_int("generation", out.generation as i64)
            });
            return Err(msg);
        }
        let written = serde_json::to_string_pretty(&out)
            .map_err(|e| format!("serialize checkpoint: {e}"))
            .and_then(|json| atomic_write(path, format!("{json}\n").as_bytes()));
        match written {
            Ok(()) => {
                op.finish(Outcome::Ok, None, |e| {
                    e.detail_int("generation", out.generation as i64)
                        .detail_text("checksum_status", "verified")
                });
                Ok(())
            }
            Err(msg) => {
                op.fail(Cause::new("CHECKPOINT_SAVE_FILE_IO"), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                });
                Err(msg)
            }
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        Self::load_from_with_monitor(path, &MonitorSink::default())
    }

    /// [`Self::load_from`] with an explicit sink: one
    /// `checkpoint-load` start/finish/fail pair; a checksum failure
    /// is recorded as exactly `CHECKPOINT_CHECKSUM_MISMATCH_INTERNAL`
    /// (or `..._ABSENT_...`), never as a generic load error. The
    /// file path and checkpoint contents are never recorded.
    pub fn load_from_with_monitor(path: &Path, sink: &MonitorSink) -> Result<Self, String> {
        let op = MonitorOp::begin(sink, EventKind::Storage, "checkpoint-load", None, |e| e);
        let text = match read_bounded(path, MAX_CHECKPOINT_FILE_BYTES) {
            Ok(text) => text,
            Err(BoundedReadError::TooLarge(bytes)) => {
                let msg = format!(
                    "checkpoint file too large ({bytes} bytes, cap {MAX_CHECKPOINT_FILE_BYTES}): {}",
                    path.display()
                );
                op.fail(Cause::new("CHECKPOINT_TOO_LARGE_FILE_IO"), Outcome::Failed, |e| {
                    e.detail_int("file_bytes", bytes as i64)
                });
                return Err(msg);
            }
            Err(BoundedReadError::Io(err)) => {
                let code = if err.kind() == std::io::ErrorKind::NotFound {
                    "CHECKPOINT_NOT_FOUND_FILE_IO"
                } else {
                    "CHECKPOINT_READ_FILE_IO"
                };
                let msg = format!("read checkpoint {}: {err}", path.display());
                op.fail(Cause::new(code), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                });
                return Err(msg);
            }
        };
        let cp: Self = match serde_json::from_str(&text) {
            Ok(cp) => cp,
            Err(err) => {
                let msg = format!("parse checkpoint {}: {err}", path.display());
                op.fail(Cause::new("CHECKPOINT_PARSE_MALFORMED"), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                        .detail_int("file_bytes", text.len() as i64)
                });
                return Err(msg);
            }
        };
        match cp.verify_integrity_inner() {
            Ok(report) => {
                op.finish(Outcome::Ok, None, |e| {
                    e.detail_int("version", report.version as i64)
                        .detail_int("generation", report.generation as i64)
                        .detail_int("tasks_count", report.tasks as i64)
                        .detail_int("memory_records_count", report.memory_records as i64)
                        .detail_text("checksum_status", match report.checksum {
                            ChecksumStatus::Verified => "verified",
                            ChecksumStatus::LegacyUnchecked => "legacy_unchecked",
                        })
                });
                Ok(cp)
            }
            Err((code, msg)) => {
                op.fail(Cause::new(code), Outcome::Failed, |e| {
                    e.detail_int("version", cp.version as i64)
                        .detail_int("generation", cp.generation as i64)
                        .detail_int("tasks_count", cp.tasks.len() as i64)
                        .detail_int("memory_records_count", cp.memory.records.len() as i64)
                });
                Err(format!("{msg} ({})", path.display()))
            }
        }
    }
}

/// Save the DAG's current state to `path` as JSON (atomic replace).
pub fn save_checkpoint(dag: &Dag, path: &Path) -> Result<(), String> {
    save_checkpoint_with_monitor(dag, path, &dag.bug_monitor)
}

/// [`save_checkpoint`] with an explicit bug-monitor sink.
pub fn save_checkpoint_with_monitor(
    dag: &Dag,
    path: &Path,
    sink: &MonitorSink,
) -> Result<(), String> {
    Checkpoint::from_dag(dag).save_to_with_monitor(path, sink)
}

/// Load a checkpoint exactly as saved, without resume normalization.
pub fn load_checkpoint(path: &Path) -> Result<Dag, String> {
    load_checkpoint_with_monitor(path, &MonitorSink::default())
}

/// [`load_checkpoint`] with an explicit sink; the restored DAG
/// carries it for its later task events.
pub fn load_checkpoint_with_monitor(path: &Path, sink: &MonitorSink) -> Result<Dag, String> {
    Checkpoint::load_from_with_monitor(path, sink)?.into_dag_with_monitor(sink)
}

/// What resume normalization did, in DAG order.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ResumeReport {
    /// `Done` tasks kept and skipped (never re-run).
    pub skipped_done: Vec<String>,
    /// `Running` tasks requeued as `Pending`.
    pub requeued: Vec<String>,
    /// Tasks already `Pending`.
    pub pending: Vec<String>,
    /// `Failed`/`Blocked` tasks preserved (fail-closed, not retried).
    pub failed_or_blocked: Vec<String>,
    /// `Pending` tasks newly marked `Blocked` by resume because they
    /// (transitively) depend on a `Failed`/`Blocked` task — the crash
    /// may have hit before failure propagation ran. They can never
    /// become ready, so leaving them `Pending` would wedge the DAG.
    #[serde(default)]
    pub newly_blocked: Vec<String>,
    /// True when the primary checkpoint was corrupt and this state was
    /// recovered from the previous-generation backup instead.
    #[serde(default)]
    pub recovered_from_backup: bool,
    /// Generation of the checkpoint this state came from (0 if unknown).
    #[serde(default)]
    pub generation: u64,
}

/// Normalize a loaded DAG for resumption: skip `Done`, requeue
/// `Running` -> `Pending` (clearing any partial result).
pub fn resume_dag(dag: &mut Dag) -> ResumeReport {
    // Normalize `order` first: deduplicate it and append any task it
    // forgot (sorted by id, matching `Checkpoint::from_parts`, which
    // preserves such tasks). Without this a forgotten Running task
    // was never requeued and stayed invisible to `remaining`, and a
    // duplicated id was reported in two buckets at once.
    let mut seen: HashSet<String> = HashSet::new();
    let mut order: Vec<String> = dag
        .order
        .iter()
        .filter(|id| dag.tasks.contains_key(id.as_str()) && seen.insert((*id).clone()))
        .cloned()
        .collect();
    let mut forgotten: Vec<String> = dag
        .tasks
        .keys()
        .filter(|id| !seen.contains(id.as_str()))
        .cloned()
        .collect();
    forgotten.sort();
    order.extend(forgotten);
    dag.order = order;
    let mut report = ResumeReport::default();
    for id in dag.order.clone() {
        let Some(task) = dag.tasks.get_mut(&id) else { continue };
        match task.status {
            TaskStatus::Done => report.skipped_done.push(id),
            TaskStatus::Running => {
                task.status = TaskStatus::Pending;
                task.result = None;
                task.cause_code = None;
                report.requeued.push(id);
            }
            TaskStatus::Pending => report.pending.push(id),
            TaskStatus::Failed | TaskStatus::Blocked => {
                // Backfill the exact cause for legacy checkpoints.
                if task.cause_code.is_none() {
                    task.cause_code = Some(match task.status {
                        TaskStatus::Blocked => dependency_blocked_cause().code,
                        _ => classify_failure_text(task.result.as_deref().unwrap_or_default()).code,
                    });
                }
                report.failed_or_blocked.push(id)
            }
        }
    }
    // Transitive fail-closed propagation: a Pending task depending
    // (directly or through other Pending tasks) on Failed/Blocked can
    // never run. Iterate to a fixed point, in DAG order.
    loop {
        let dead: HashSet<String> = dag
            .tasks
            .values()
            .filter(|t| matches!(t.status, TaskStatus::Failed | TaskStatus::Blocked))
            .map(|t| t.id.clone())
            .collect();
        let mut changed = false;
        for id in dag.order.clone() {
            let Some(task) = dag.tasks.get_mut(&id) else { continue };
            if task.status == TaskStatus::Pending
                && task.depends_on.iter().any(|d| dead.contains(d))
            {
                task.status = TaskStatus::Blocked;
                task.cause_code = Some(dependency_blocked_cause().code);
                report.pending.retain(|p| p != &id);
                report.newly_blocked.push(id);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    report
}

/// A fully resumed state: DAG + report + embedded provenance memory.
#[derive(Debug)]
pub struct ResumedState {
    pub dag: Dag,
    pub report: ResumeReport,
    pub memory: ProvenanceMemory,
    pub integrity: IntegrityReport,
}

/// Record one `checkpoint-resume` point event (counts only).
pub(crate) fn record_resume(sink: &MonitorSink, report: &ResumeReport) {
    point(sink, EventKind::Storage, "checkpoint-resume", Outcome::Observed, None, None, |e| {
        e.detail_int("generation", report.generation as i64)
            .detail_bool("recovered_from_backup", report.recovered_from_backup)
            .detail_int("skipped_done_count", report.skipped_done.len() as i64)
            .detail_int("requeued_count", report.requeued.len() as i64)
            .detail_int("pending_count", report.pending.len() as i64)
            .detail_int("failed_or_blocked_count", report.failed_or_blocked.len() as i64)
            .detail_int("newly_blocked_count", report.newly_blocked.len() as i64)
    });
}

/// Load, verify and resume-normalize a checkpoint, keeping its memory.
pub fn resume_checkpoint_full(path: &Path) -> Result<ResumedState, String> {
    resume_checkpoint_full_with_monitor(path, &MonitorSink::default())
}

/// [`resume_checkpoint_full`] with an explicit sink. The load pair
/// records any checksum/integrity fault exactly; a successful resume
/// adds one counts-only `checkpoint-resume` point event.
pub fn resume_checkpoint_full_with_monitor(
    path: &Path,
    sink: &MonitorSink,
) -> Result<ResumedState, String> {
    let state = resume_checkpoint_full_inner(path, sink)?;
    record_resume(sink, &state.report);
    Ok(state)
}

pub(crate) fn resume_checkpoint_full_inner(
    path: &Path,
    sink: &MonitorSink,
) -> Result<ResumedState, String> {
    let (mut dag, memory, integrity) =
        Checkpoint::load_from_with_monitor(path, sink)?.into_parts_with_monitor(sink)?;
    let mut report = resume_dag(&mut dag);
    report.generation = integrity.generation;
    Ok(ResumedState { dag, report, memory, integrity })
}

/// Load a checkpoint and normalize it for resumption in one step.
pub fn resume_checkpoint(path: &Path) -> Result<(Dag, ResumeReport), String> {
    resume_checkpoint_with_monitor(path, &MonitorSink::default())
}

/// [`resume_checkpoint`] with an explicit bug-monitor sink.
pub fn resume_checkpoint_with_monitor(
    path: &Path,
    sink: &MonitorSink,
) -> Result<(Dag, ResumeReport), String> {
    let state = resume_checkpoint_full_with_monitor(path, sink)?;
    Ok((state.dag, state.report))
}

/// One append-only event-log entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Event {
    pub ts_ms: u64,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub detail: String,
}

impl Event {
    pub fn new(kind: &str, task_id: Option<&str>, detail: &str) -> Self {
        Self {
            ts_ms: unified_core::now_ms() as u64,
            kind: kind.to_string(),
            task_id: task_id.map(str::to_string),
            detail: detail.to_string(),
        }
    }
}

/// Append-only JSONL event log. Existing lines are never modified.
#[derive(Debug, Clone)]
pub struct EventLog {
    pub path: PathBuf,
    /// Bug-monitor sink for storage failures (path/detail never recorded).
    pub bug_monitor: MonitorSink,
}

impl EventLog {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), bug_monitor: MonitorSink::default() }
    }

    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.bug_monitor = sink;
        self
    }

    fn record_failure(&self, operation: &str, msg: &str) {
        point(&self.bug_monitor, EventKind::Storage, operation, Outcome::Failed,
            Some(Cause::new("CHECKPOINT_EVENT_LOG_FILE_IO")), None,
            |e| e.detail_fingerprint("error_fingerprint", msg));
    }

    pub fn append(&self, kind: &str, task_id: Option<&str>, detail: &str) -> Result<(), String> {
        self.append_event(&Event::new(kind, task_id, detail))
    }

    pub fn append_event(&self, event: &Event) -> Result<(), String> {
        let result = self.append_event_inner(event);
        if let Err(msg) = &result {
            self.record_failure("checkpoint-event-log", msg);
        }
        result
    }

    fn append_event_inner(&self, event: &Event) -> Result<(), String> {
        // Serialize appends/compaction of the same log in-process:
        // a compact rewriting the file while an append lands would
        // silently lose the appended event.
        let lock = path_lock(&self.path);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("create event log dir {}: {e}", parent.display()))?;
            }
        }
        let line = serde_json::to_string(event)
            .map_err(|e| format!("serialize event: {e}"))?;
        // Repair phase, on a read+write handle — deliberately NOT
        // append mode. An append handle on Windows carries
        // FILE_APPEND_DATA without GENERIC_WRITE, and set_len
        // (SetEndOfFile) on it is denied, so truncating a torn
        // tail through the append handle works on Unix and fails
        // on Windows. The append itself happens below on a real
        // append handle, after this one is closed, so EOF
        // positioning stays atomic for cross-process appenders;
        // the in-process path lock above is held across both.
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .open(&self.path)
            .map_err(|e| format!("open event log {}: {e}", self.path.display()))?;
        // Repair a non-newline-terminated tail before appending, or
        // the new JSON glues onto it and the whole log reads as
        // corrupt forever. A tail that parses as a complete event
        // (crash between write and newline) is kept and separated; a
        // torn tail was never acknowledged (append fsyncs before
        // returning Ok), so it is truncated away.
        let mut prefix = "";
        let len = f
            .metadata()
            .map_err(|e| format!("stat event log {}: {e}", self.path.display()))?
            .len();
        if len > 0 {
            use std::io::{Read as _, Seek as _, SeekFrom};
            let mut last = [0u8; 1];
            f.seek(SeekFrom::Start(len - 1))
                .and_then(|_| f.read_exact(&mut last))
                .map_err(|e| format!("read event log tail {}: {e}", self.path.display()))?;
            if last[0] != b'\n' {
                // Find the start of the final line, scanning back.
                let mut tail_start = 0u64;
                let mut end = len;
                'scan: while end > 0 {
                    let start = end.saturating_sub(64 * 1024);
                    let mut buf = vec![0u8; (end - start) as usize];
                    f.seek(SeekFrom::Start(start))
                        .and_then(|_| f.read_exact(&mut buf))
                        .map_err(|e| {
                            format!("read event log tail {}: {e}", self.path.display())
                        })?;
                    if let Some(pos) = buf.iter().rposition(|b| *b == b'\n') {
                        tail_start = start + pos as u64 + 1;
                        break 'scan;
                    }
                    end = start;
                }
                if len - tail_start > MAX_EVENT_LOG_FILE_BYTES {
                    // A single line past the read cap can never be
                    // read back; it was never acknowledged either.
                    f.set_len(tail_start).map_err(|e| {
                        format!("truncate torn event log tail {}: {e}", self.path.display())
                    })?;
                } else {
                let mut tail = vec![0u8; (len - tail_start) as usize];
                f.seek(SeekFrom::Start(tail_start))
                    .and_then(|_| f.read_exact(&mut tail))
                    .map_err(|e| format!("read event log tail {}: {e}", self.path.display()))?;
                let tail_is_event = std::str::from_utf8(&tail)
                    .map(|s| serde_json::from_str::<Event>(s.trim()).is_ok())
                    .unwrap_or(false);
                if tail_is_event {
                    prefix = "\n";
                } else {
                    f.set_len(tail_start).map_err(|e| {
                        format!("truncate torn event log tail {}: {e}", self.path.display())
                    })?;
                }
                }
            }
        }
        // Close the repair handle before appending (Windows
        // sharing: our own open handle must not be in the way).
        drop(f);
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .map_err(|e| format!("open event log {}: {e}", self.path.display()))?;
        // One write_all of the whole line, fsynced: an acknowledged
        // event must survive the crash it may be recording. The
        // sync also flushes the torn-tail truncation above.
        f.write_all(format!("{prefix}{line}\n").as_bytes())
            .and_then(|()| f.sync_data())
            .map_err(|e| format!("append event log {}: {e}", self.path.display()))
    }

    /// All events in append order. A missing file reads as empty.
    /// Only a torn *final* line (crash mid-append, no trailing
    /// newline) is tolerated. A malformed line anywhere else is
    /// corruption and an error: silently skipping it would hide
    /// exactly the audit gap the log exists to prevent, and a later
    /// compaction would then delete the evidence for good.
    pub fn read_all(&self) -> Result<Vec<Event>, String> {
        let text = match read_bounded(&self.path, MAX_EVENT_LOG_FILE_BYTES) {
            Ok(text) => text,
            Err(BoundedReadError::Io(e)) if e.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Vec::new())
            }
            Err(BoundedReadError::TooLarge(bytes)) => {
                let msg = format!(
                    "event log file too large ({bytes} bytes, cap {MAX_EVENT_LOG_FILE_BYTES}); compact it: {}",
                    self.path.display()
                );
                self.record_failure("checkpoint-event-log", &msg);
                return Err(msg);
            }
            Err(BoundedReadError::Io(e)) => {
                let msg = format!("read event log {}: {e}", self.path.display());
                self.record_failure("checkpoint-event-log", &msg);
                return Err(msg);
            }
        };
        let ends_with_newline = text.ends_with('\n');
        let lines: Vec<&str> = text.lines().collect();
        let mut events = Vec::new();
        for (idx, line) in lines.iter().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<Event>(line) {
                Ok(event) => events.push(event),
                Err(e) => {
                    let torn_final = idx + 1 == lines.len() && !ends_with_newline;
                    if torn_final {
                        break;
                    }
                    let msg = format!(
                        "corrupt event log {}: line {} is malformed: {e}",
                        self.path.display(),
                        idx + 1
                    );
                    self.record_failure("checkpoint-event-log", &msg);
                    return Err(msg);
                }
            }
        }
        Ok(events)
    }

    /// Streaming tail read for compaction: `(total_events, newest
    /// keep_last events)`. No total-size cap (that is the point), but
    /// each single line is capped at the read cap so a hostile file
    /// cannot force an unbounded allocation. A missing file is empty.
    fn read_tail(&self, keep_last: usize) -> Result<(usize, Vec<Event>), String> {
        use std::io::{BufRead as _, Read as _};
        let file = match std::fs::File::open(&self.path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok((0, Vec::new())),
            Err(e) => return Err(format!("read event log {}: {e}", self.path.display())),
        };
        let mut reader = std::io::BufReader::new(file);
        let mut total = 0usize;
        let mut kept: std::collections::VecDeque<Event> = std::collections::VecDeque::new();
        let mut line_no = 0usize;
        // A malformed line is only forgiven if it turns out to be the
        // torn final line (no trailing newline, nothing after it).
        let mut pending_bad: Option<(usize, String)> = None;
        loop {
            let mut buf: Vec<u8> = Vec::new();
            let n = reader
                .by_ref()
                .take(MAX_EVENT_LOG_FILE_BYTES + 2)
                .read_until(b'\n', &mut buf)
                .map_err(|e| format!("read event log {}: {e}", self.path.display()))?;
            if n == 0 {
                break;
            }
            line_no += 1;
            if buf.len() as u64 > MAX_EVENT_LOG_FILE_BYTES + 1 {
                return Err(format!(
                    "corrupt event log {}: line {line_no} exceeds the {} byte line cap",
                    self.path.display(),
                    MAX_EVENT_LOG_FILE_BYTES
                ));
            }
            if let Some((bad_line, msg)) = pending_bad.take() {
                return Err(format!(
                    "corrupt event log {}: line {bad_line} is malformed: {msg}",
                    self.path.display()
                ));
            }
            let has_newline = buf.last() == Some(&b'\n');
            let text = String::from_utf8_lossy(&buf);
            let line = text.trim();
            if line.is_empty() {
                continue;
            }
            match serde_json::from_str::<Event>(line) {
                Ok(event) => {
                    total += 1;
                    if keep_last > 0 {
                        if kept.len() == keep_last {
                            kept.pop_front();
                        }
                        kept.push_back(event);
                    }
                }
                Err(e) => {
                    if has_newline {
                        return Err(format!(
                            "corrupt event log {}: line {line_no} is malformed: {e}",
                            self.path.display()
                        ));
                    }
                    pending_bad = Some((line_no, e.to_string()));
                }
            }
        }
        // pending_bad at EOF without a newline is the torn final
        // line: tolerated, exactly as in read_all.
        Ok((total, kept.into_iter().collect()))
    }

    /// Explicit compaction: keep only the newest `keep_last` events.
    /// This is the one operation that rewrites the log; it does so
    /// atomically and leaves a `log_compacted` marker as the first line
    /// recording how many events were pruned, so the gap is auditable.
    /// Returns the number pruned (0 = nothing to do, file untouched).
    pub fn compact(&self, keep_last: usize) -> Result<usize, String> {
        let lock = path_lock(&self.path);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        // Stream the log instead of `read_all`: read_all refuses
        // files over MAX_EVENT_LOG_FILE_BYTES and tells the caller
        // to compact, so compacting through it was a dead end for
        // exactly the logs that need it most. Only the newest
        // `keep_last` events are held in memory; corruption rules
        // match read_all (only a torn final line is tolerated).
        let (total, kept) = match self.read_tail(keep_last) {
            Ok(pair) => pair,
            Err(msg) => {
                self.record_failure("checkpoint-event-log", &msg);
                return Err(msg);
            }
        };
        if total <= keep_last {
            return Ok(0);
        }
        let pruned = total - keep_last;
        let marker = Event::new(
            "log_compacted",
            None,
            &format!("pruned {pruned} oldest events, kept {keep_last}"),
        );
        let mut out = String::new();
        for e in std::iter::once(&marker).chain(kept.iter()) {
            out.push_str(&serde_json::to_string(e).map_err(|e| format!("serialize event: {e}"))?);
            out.push('\n');
        }
        if let Err(msg) = atomic_write(&self.path, out.as_bytes()) {
            self.record_failure("checkpoint-event-log", &msg);
            return Err(msg);
        }
        Ok(pruned)
    }

    pub fn events_for(&self, task_id: &str) -> Result<Vec<Event>, String> {
        Ok(self
            .read_all()?
            .into_iter()
            .filter(|e| e.task_id.as_deref() == Some(task_id))
            .collect())
    }
}

/// Convenience pairing of a checkpoint file and its event log in one
/// directory: `<dir>/checkpoint.json` + `<dir>/events.jsonl`, plus
/// `<dir>/checkpoint.prev.json`, the previous valid checkpoint.
/// Saves and resumes are recorded in the log; if logging fails the error
/// is returned even though the checkpoint itself was written/read, so an
/// audit gap is never silent.
///
/// Crash semantics: each save first rotates the current *valid*
/// checkpoint to the backup (a corrupt primary never overwrites a good
/// backup), bumps the generation, and carries embedded memory forward
/// unless new memory is supplied. Resume tries the primary, then the
/// backup, flagging `recovered_from_backup`; if both are corrupt it
/// fails closed with both errors and loads nothing.
#[derive(Debug, Clone)]
pub struct CheckpointStore {
    pub dir: PathBuf,
    pub checkpoint_path: PathBuf,
    pub backup_path: PathBuf,
    pub event_log: EventLog,
    /// Bug-monitor sink for save/load/resume events. Default: the
    /// one shared bug file. Set via [`Self::with_monitor`] so the
    /// event log follows the same sink.
    pub bug_monitor: MonitorSink,
}

impl CheckpointStore {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Self {
            checkpoint_path: dir.join("checkpoint.json"),
            backup_path: dir.join("checkpoint.prev.json"),
            event_log: EventLog::new(dir.join("events.jsonl")),
            dir,
            bug_monitor: MonitorSink::default(),
        }
    }

    pub fn with_monitor(mut self, sink: MonitorSink) -> Self {
        self.event_log.bug_monitor = sink.clone();
        self.bug_monitor = sink;
        self
    }

    /// Probe the current primary once. A missing primary (first save)
    /// is expected and records nothing; a present-but-corrupt primary
    /// records its exact fault (e.g. checksum mismatch) once.
    fn probe_previous(&self) -> Option<Checkpoint> {
        if self.checkpoint_path.exists() {
            Checkpoint::load_from_with_monitor(&self.checkpoint_path, &self.bug_monitor).ok()
        } else {
            None
        }
    }

    /// Save, preserving any memory embedded in the previous checkpoint.
    pub fn save(&self, dag: &Dag) -> Result<(), String> {
        // None = carry the previous checkpoint's embedded memory.
        self.save_with_memory_inner(dag, None)
    }

    pub fn save_with_memory(&self, dag: &Dag, memory: &ProvenanceMemory) -> Result<(), String> {
        self.save_with_memory_inner(dag, Some(memory))
    }

    fn save_with_memory_inner(
        &self,
        dag: &Dag,
        memory: Option<&ProvenanceMemory>,
    ) -> Result<(), String> {
        // Serialize same-store saves: probe/rotate/generation/write
        // is one critical section (see path_lock). Probing before
        // the lock raced: two first-saves both saw no previous,
        // both wrote generation 1, and neither rotated a backup.
        let lock = path_lock(&self.checkpoint_path);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        let previous = self.probe_previous();
        // The backup is part of the recovery state, not a bystander:
        // when the primary is corrupt/missing (or older than the
        // backup after a torn replace), generation and carried
        // memory must come from the newest valid state. Deriving
        // them from the primary alone reset generation to 1 and
        // dropped memory, and the *next* save then rotated that
        // regressed primary over the good backup.
        let backup = if self.backup_path.exists() {
            Checkpoint::load_from_with_monitor(&self.backup_path, &MonitorSink::Disabled).ok()
        } else {
            None
        };
        let newest = match (&previous, &backup) {
            (Some(p), Some(b)) if b.generation > p.generation => Some(b),
            (Some(p), _) => Some(p),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let carried;
        let memory = match memory {
            Some(memory) => memory,
            None => {
                carried = newest
                    .map(|cp| cp.memory.clone())
                    .unwrap_or_default();
                &carried
            }
        };
        if let Err((code, msg)) = memory.verify_inner() {
            point(&self.bug_monitor, EventKind::Storage, "checkpoint-save",
                Outcome::Failed, Some(Cause::new(code)), None,
                |e| e.detail_int("memory_records_count", memory.records.len() as i64));
            return Err(msg);
        }
        if let Some(prev) = &previous {
            // Rotate the last known-good state before replacing it,
            // unless the backup is already newer (rotating an older
            // primary over it would destroy the better recovery).
            // Sub-step of the save below: no separate monitor pair.
            let backup_newer = backup
                .as_ref()
                .map(|b| b.generation > prev.generation)
                .unwrap_or(false);
            if !backup_newer {
                prev.save_to_with_monitor(&self.backup_path, &MonitorSink::Disabled)?;
            }
        }
        let generation = newest.map(|cp| cp.generation.saturating_add(1)).unwrap_or(1);
        let cp = Checkpoint::from_parts(dag, memory.clone(), generation);
        cp.save_to_with_monitor(&self.checkpoint_path, &self.bug_monitor)?;
        let done = dag
            .tasks
            .values()
            .filter(|t| t.status == TaskStatus::Done)
            .count();
        self.event_log.append(
            "checkpoint_saved",
            None,
            &format!(
                "{} tasks, {done} done, generation {generation}, {} memory records",
                dag.tasks.len(),
                memory.records.len()
            ),
        )
    }

    /// Strict load of the primary only (no backup fallback).
    pub fn load(&self) -> Result<Dag, String> {
        load_checkpoint_with_monitor(&self.checkpoint_path, &self.bug_monitor)
    }

    pub fn resume(&self) -> Result<(Dag, ResumeReport), String> {
        let state = self.resume_full()?;
        Ok((state.dag, state.report))
    }

    pub fn resume_full(&self) -> Result<ResumedState, String> {
        // Primary fault (e.g. checksum mismatch) is recorded exactly
        // by its load pair. A missing backup is secondary and records
        // nothing; a present-but-corrupt backup records its own fault.
        let (mut state, recovered) =
            match resume_checkpoint_full_inner(&self.checkpoint_path, &self.bug_monitor) {
                Ok(state) => (state, false),
                Err(primary_err) => {
                    let backup = if self.backup_path.exists() {
                        resume_checkpoint_full_inner(&self.backup_path, &self.bug_monitor)
                    } else {
                        resume_checkpoint_full_inner(&self.backup_path, &MonitorSink::Disabled)
                    };
                    match backup {
                        Ok(state) => (state, true),
                        Err(backup_err) => {
                            return Err(format!(
                                "checkpoint unrecoverable: primary: {primary_err}; backup: {backup_err}"
                            ));
                        }
                    }
                }
            };
        state.report.recovered_from_backup = recovered;
        record_resume(&self.bug_monitor, &state.report);
        let report = &state.report;
        self.event_log.append(
            if recovered { "checkpoint_recovered_from_backup" } else { "checkpoint_resumed" },
            None,
            &format!(
                "generation={} skipped_done={:?} requeued={:?} pending={:?} \
                 failed_or_blocked={:?} newly_blocked={:?}",
                report.generation,
                report.skipped_done,
                report.requeued,
                report.pending,
                report.failed_or_blocked,
                report.newly_blocked
            ),
        )?;
        Ok(state)
    }

    pub fn log(&self, kind: &str, task_id: Option<&str>, detail: &str) -> Result<(), String> {
        self.event_log.append(kind, task_id, detail)
    }
}

/// Ids of tasks that still need to run after a resume (not `Done`,
/// not `Failed`/`Blocked`), in DAG order. Small helper so callers do not
/// have to re-derive it from statuses.
pub fn remaining(dag: &Dag) -> Vec<String> {
    let terminal: HashSet<&str> = dag
        .tasks
        .values()
        .filter(|t| matches!(t.status, TaskStatus::Done | TaskStatus::Failed | TaskStatus::Blocked))
        .map(|t| t.id.as_str())
        .collect();
    let mut seen = HashSet::new();
    let mut out: Vec<String> = dag
        .order
        .iter()
        .filter(|id| seen.insert(id.as_str()) && dag.tasks.contains_key(id.as_str()))
        .filter(|id| !terminal.contains(id.as_str()))
        .cloned()
        .collect();
    // Tasks `order` forgot still need to run; hiding them would let
    // a caller conclude the DAG is finished while work remains.
    let mut forgotten: Vec<String> = dag
        .tasks
        .keys()
        .filter(|id| !seen.contains(id.as_str()) && !terminal.contains(id.as_str()))
        .cloned()
        .collect();
    forgotten.sort();
    out.extend(forgotten);
    out
}

// ---------------------------------------------------------------------------
// Provenance memory: source/time/confidence records, supersede chains,
// hash-chained sequence, compaction/pruning policy.
// ---------------------------------------------------------------------------

/// One remembered fact with full provenance. A record is *current*
/// unless another record supersedes it; superseded records stay as
/// history until compaction prunes them.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MemoryRecord {
    pub id: String,
    pub category: String,
    pub text: String,
    /// Where this came from (task id, user, tool, site, ...). Required:
    /// a fact without a source is not provenance.
    pub source: String,
    pub ts_ms: u64,
    /// 0.0..=1.0. Validated on insert and on load.
    pub confidence: f32,
    /// Id of the record this one replaces, if any. Chains are linear:
    /// a record may be superseded by at most one successor.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
    /// Hash-chain link: SHA-256 over the previous record's hash (or the
    /// store anchor / genesis) and this record's fields. Tampering,
    /// reordering or deleting a middle record breaks verification.
    #[serde(default)]
    pub hash: String,
}

impl MemoryRecord {
    fn compute_hash(&self, prev_hash: &str) -> String {
        // Length-prefixed fields: no ambiguity between field boundaries.
        let mut input = format!("unified-memory-v1\n{prev_hash}\n");
        for field in [
            self.id.as_str(),
            self.category.as_str(),
            self.text.as_str(),
            self.source.as_str(),
            self.supersedes.as_deref().unwrap_or(""),
        ] {
            input.push_str(&format!("{}:{field}\n", field.len()));
        }
        input.push_str(&format!("{}\n{}", self.ts_ms, self.confidence.to_bits()));
        unified_core::bug_monitor::sha256_hex(input.as_bytes())
    }
}

/// Compaction/pruning policy. Invariants regardless of policy values:
/// current (non-superseded) records are pruned only when `max_records`
/// forces it, and then lowest-confidence/oldest first; supersede chains
/// are spliced, never left dangling; the pre-compaction head hash is
/// kept as the new anchor so the pruning itself stays auditable.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CompactionPolicy {
    /// Hard cap on total records after compaction (`None` = no cap).
    pub max_records: Option<usize>,
    /// Superseded records older than this (relative to `now_ms`) prune.
    pub max_superseded_age_ms: Option<u64>,
    /// Keep at least this many newest superseded records as history.
    pub keep_superseded: usize,
    /// Superseded records below this confidence prune regardless of age.
    pub min_confidence: f32,
    pub now_ms: u64,
}

impl Default for CompactionPolicy {
    fn default() -> Self {
        Self {
            max_records: Some(1_000),
            max_superseded_age_ms: Some(90 * 24 * 60 * 60 * 1_000),
            keep_superseded: 50,
            min_confidence: 0.2,
            now_ms: unified_core::now_ms() as u64,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CompactionReport {
    pub kept: usize,
    pub pruned_ids: Vec<String>,
    pub pruned_superseded: usize,
    pub pruned_current: usize,
    /// Hash-chain head before compaction (the new anchor), if any
    /// record was pruned.
    pub anchor: Option<String>,
}

/// Outcome of [`ProvenanceMemory::upsert_current`] (wave 16).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum MemoryUpsert {
    /// First record for this `(category, source)`; carries its id.
    Created(String),
    /// Same text already current; nothing appended. Carries the id.
    Unchanged(String),
    /// Changed text: the old record is history, the new one current.
    Superseded { old_id: String, new_id: String },
}

impl MemoryUpsert {
    /// Id of the now-current record.
    pub fn current_id(&self) -> &str {
        match self {
            MemoryUpsert::Created(id) | MemoryUpsert::Unchanged(id) => id,
            MemoryUpsert::Superseded { new_id, .. } => new_id,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryUpsert::Created(_) => "created",
            MemoryUpsert::Unchanged(_) => "unchanged",
            MemoryUpsert::Superseded { .. } => "superseded",
        }
    }
}

/// Append-ordered provenance memory with a hash chain. Serializable as
/// part of a [`Checkpoint`], or standalone via save/load.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ProvenanceMemory {
    pub records: Vec<MemoryRecord>,
    /// Head hash of the pre-compaction chain; the first kept record
    /// chains from here instead of genesis after a compaction.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
}

/// One ranked provenance-recall hit with its score breakdown.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct RankedMemoryRecord {
    pub record: MemoryRecord,
    pub score: f64,
    pub relevance: f64,
}

const MEMORY_GENESIS: &str = "genesis";

impl ProvenanceMemory {
    pub fn new() -> Self {
        Self::default()
    }

    fn head_hash(&self) -> String {
        self.records
            .last()
            .map(|r| r.hash.clone())
            .unwrap_or_else(|| self.anchor.clone().unwrap_or_else(|| MEMORY_GENESIS.into()))
    }

    fn validate_fields(
        &self,
        id: &str,
        category: &str,
        text: &str,
        source: &str,
        confidence: f32,
        supersedes: Option<&str>,
    ) -> Result<(), String> {
        if id.trim().is_empty()
            || category.trim().is_empty()
            || text.trim().is_empty()
            || source.trim().is_empty()
        {
            return Err("memory record needs non-empty id, category, text and source".into());
        }
        if !confidence.is_finite() || !(0.0..=1.0).contains(&confidence) {
            return Err(format!("memory confidence {confidence} outside 0.0..=1.0"));
        }
        if self.records.iter().any(|r| r.id == id) {
            return Err(format!("duplicate memory record id: {id}"));
        }
        if let Some(old) = supersedes {
            if old == id {
                return Err("memory record cannot supersede itself".into());
            }
            if !self.records.iter().any(|r| r.id == old) {
                return Err(format!("supersedes unknown memory record: {old}"));
            }
            if self.records.iter().any(|r| r.supersedes.as_deref() == Some(old)) {
                return Err(format!(
                    "memory record {old} already superseded; chains are linear, \
                     supersede the current head instead"
                ));
            }
        }
        Ok(())
    }

    /// Append a record with an explicit id/timestamp (deterministic;
    /// used by tests and imports). Returns the record id.
    pub fn record_at(
        &mut self,
        id: &str,
        category: &str,
        text: &str,
        source: &str,
        confidence: f32,
        ts_ms: u64,
        supersedes: Option<&str>,
    ) -> Result<String, String> {
        self.validate_fields(id, category, text, source, confidence, supersedes)?;
        let mut rec = MemoryRecord {
            id: id.into(),
            category: category.into(),
            text: text.into(),
            source: source.into(),
            ts_ms,
            confidence,
            supersedes: supersedes.map(str::to_string),
            hash: String::new(),
        };
        rec.hash = rec.compute_hash(&self.head_hash());
        self.records.push(rec);
        Ok(id.into())
    }

    /// Append a fresh fact now, with an auto id (`mem-0001`, ...).
    pub fn remember(
        &mut self,
        category: &str,
        text: &str,
        source: &str,
        confidence: f32,
    ) -> Result<String, String> {
        let id = self.next_id();
        self.record_at(
            &id,
            category,
            text,
            source,
            confidence,
            unified_core::now_ms() as u64,
            None,
        )
    }

    /// Replace a current fact with a corrected one, keeping the old
    /// record as history. `old_id` must be current (not yet superseded).
    pub fn supersede(
        &mut self,
        old_id: &str,
        text: &str,
        source: &str,
        confidence: f32,
    ) -> Result<String, String> {
        let category = self
            .records
            .iter()
            .find(|r| r.id == old_id)
            .map(|r| r.category.clone())
            .ok_or_else(|| format!("supersedes unknown memory record: {old_id}"))?;
        let id = self.next_id();
        self.record_at(
            &id,
            &category,
            text,
            source,
            confidence,
            unified_core::now_ms() as u64,
            Some(old_id),
        )
    }

    /// Idempotent upsert keyed by `(category, source)` (wave 16):
    /// recording the same fact again is a no-op (`Unchanged`, so a
    /// resumed/repeated mission does not duplicate its memory),
    /// recording a *changed* fact from the same source supersedes
    /// the current record (history kept, chain stays linear), and
    /// a first fact is created. Returns the current record id.
    pub fn upsert_current(
        &mut self,
        category: &str,
        text: &str,
        source: &str,
        confidence: f32,
    ) -> Result<MemoryUpsert, String> {
        let existing = self
            .current()
            .into_iter()
            .find(|r| r.category == category && r.source == source)
            .map(|r| (r.id.clone(), r.text.clone()));
        match existing {
            None => Ok(MemoryUpsert::Created(
                self.remember(category, text, source, confidence)?,
            )),
            Some((id, old_text)) if old_text == text => Ok(MemoryUpsert::Unchanged(id)),
            Some((id, _)) => Ok(MemoryUpsert::Superseded {
                old_id: id.clone(),
                new_id: self.supersede(&id, text, source, confidence)?,
            }),
        }
    }

    fn next_id(&self) -> String {
        let mut n = self.records.len() + 1;
        loop {
            let id = format!("mem-{n:04}");
            if !self.records.iter().any(|r| r.id == id) {
                return id;
            }
            n += 1;
        }
    }

    fn superseded_ids(&self) -> HashSet<&str> {
        self.records
            .iter()
            .filter_map(|r| r.supersedes.as_deref())
            .collect()
    }

    pub fn is_current(&self, id: &str) -> bool {
        self.records.iter().any(|r| r.id == id) && !self.superseded_ids().contains(id)
    }

    /// Current (non-superseded) records, in append order.
    pub fn current(&self) -> Vec<&MemoryRecord> {
        let dead = self.superseded_ids();
        self.records.iter().filter(|r| !dead.contains(r.id.as_str())).collect()
    }

    /// Full supersede chain containing `id`, oldest first.
    pub fn chain(&self, id: &str) -> Vec<&MemoryRecord> {
        let by_id: HashMap<&str, &MemoryRecord> =
            self.records.iter().map(|r| (r.id.as_str(), r)).collect();
        let Some(mut cur) = by_id.get(id).copied() else { return Vec::new() };
        // Walk back to the root, then forward via successors.
        let mut seen = HashSet::new();
        while let Some(prev) = cur.supersedes.as_deref() {
            if !seen.insert(prev) {
                break; // corrupt cycle; verify() reports it
            }
            match by_id.get(prev) {
                Some(r) => cur = r,
                None => break,
            }
        }
        let successor: HashMap<&str, &MemoryRecord> = self
            .records
            .iter()
            .filter_map(|r| r.supersedes.as_deref().map(|old| (old, r)))
            .collect();
        let mut out = vec![cur];
        let mut seen = HashSet::new();
        while let Some(next) = successor.get(out.last().unwrap().id.as_str()) {
            if !seen.insert(next.id.as_str()) {
                break;
            }
            out.push(next);
        }
        out
    }

    /// Provenance query over current records: every supplied filter
    /// must match (category/source exact, case-insensitive; needle
    /// substring over text/category/source; confidence floor).
    /// Superseded records never match. Results in append order.
    pub fn query_current(
        &self,
        category: Option<&str>,
        source: Option<&str>,
        needle: Option<&str>,
        min_confidence: f32,
    ) -> Vec<&MemoryRecord> {
        let needle = needle.map(|n| n.to_lowercase());
        self.current()
            .into_iter()
            .filter(|r| r.confidence >= min_confidence)
            .filter(|r| {
                category
                    .map(|c| r.category.eq_ignore_ascii_case(c))
                    .unwrap_or(true)
            })
            .filter(|r| {
                source.map(|s| r.source.eq_ignore_ascii_case(s)).unwrap_or(true)
            })
            .filter(|r| match &needle {
                None => true,
                Some(n) => {
                    r.text.to_lowercase().contains(n)
                        || r.category.to_lowercase().contains(n)
                        || r.source.to_lowercase().contains(n)
                }
            })
            .collect()
    }

    /// Distinct sources among current records, sorted — "where did
    /// what we currently believe come from?"
    pub fn current_sources(&self) -> Vec<String> {
        let mut sources: Vec<String> =
            self.current().into_iter().map(|r| r.source.clone()).collect();
        sources.sort();
        sources.dedup();
        sources
    }

    /// Case-insensitive substring search over current records only
    /// (superseded facts must not resurface as if still true).
    pub fn search_current(&self, needle: &str) -> Vec<&MemoryRecord> {
        let needle = needle.to_lowercase();
        self.current()
            .into_iter()
            .filter(|r| {
                r.text.to_lowercase().contains(&needle)
                    || r.category.to_lowercase().contains(&needle)
            })
            .collect()
    }

    /// Ranked recall over current records: relevance (query-token
    /// containment in text/category/source) dominates, confidence and
    /// recency (90-day half-life) break ties. Deterministic order;
    /// superseded records never surface. An empty query ranks by
    /// confidence/recency alone.
    pub fn recall_current(
        &self,
        query: &str,
        now_ms: u64,
        limit: usize,
    ) -> Vec<RankedMemoryRecord> {
        let tokens = |text: &str| -> HashSet<String> {
            text.to_lowercase()
                .split(|c: char| !c.is_alphanumeric())
                .filter(|t| t.chars().count() >= 2)
                .map(str::to_string)
                .collect()
        };
        let query_tokens = tokens(query);
        let mut hits: Vec<RankedMemoryRecord> = self
            .current()
            .into_iter()
            .filter_map(|rec| {
                let hay = tokens(&format!("{} {} {}", rec.text, rec.category, rec.source));
                let relevance = if query_tokens.is_empty() {
                    0.0
                } else {
                    query_tokens.intersection(&hay).count() as f64 / query_tokens.len() as f64
                };
                if !query_tokens.is_empty() && relevance == 0.0 {
                    return None;
                }
                let age_days = now_ms.saturating_sub(rec.ts_ms) as f64 / 86_400_000.0;
                let recency = 0.5f64.powf(age_days / 90.0);
                let score = 0.65 * relevance + 0.2 * rec.confidence as f64 + 0.15 * recency;
                Some(RankedMemoryRecord { record: rec.clone(), score, relevance })
            })
            .collect();
        hits.sort_by(|a, b| {
            b.score
                .total_cmp(&a.score)
                .then(b.record.ts_ms.cmp(&a.record.ts_ms))
                .then(a.record.id.cmp(&b.record.id))
        });
        hits.truncate(limit);
        hits
    }

    /// Explicit forgetting: remove records by id (privacy / wrong
    /// fact), splicing supersede chains around them and recomputing
    /// the hash chain from the old head as anchor, so the removal
    /// itself stays auditable while the text is gone. Unknown ids
    /// are an error and nothing is removed (all-or-nothing).
    pub fn forget(&mut self, ids: &[&str]) -> Result<CompactionReport, String> {
        let unknown: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| !self.records.iter().any(|r| r.id == *id))
            .collect();
        if !unknown.is_empty() {
            return Err(format!("forget: unknown memory record id(s): {}", unknown.join(", ")));
        }
        let prune: HashSet<String> = ids.iter().map(|id| id.to_string()).collect();
        if prune.is_empty() {
            return Ok(CompactionReport { kept: self.records.len(), ..Default::default() });
        }
        let dead = self.superseded_ids().into_iter().map(str::to_string).collect();
        Ok(self.apply_prune(prune, &dead))
    }

    /// Structural + hash-chain verification: unique ids, confidence in
    /// range, non-empty source/text, supersede targets exist, chains
    /// linear and acyclic, every hash links to its predecessor.
    pub fn verify(&self) -> Result<(), String> {
        self.verify_inner().map_err(|(_, msg)| msg)
    }

    /// Like [`Self::verify`] with the stable bug-monitor cause code
    /// for the exact fault (hash-chain break, duplicate id, …).
    pub(crate) fn verify_inner(&self) -> Result<(), (&'static str, String)> {
        let mut ids = HashSet::new();
        let mut superseded_by: HashMap<&str, &str> = HashMap::new();
        let mut prev_hash = self.anchor.clone().unwrap_or_else(|| MEMORY_GENESIS.into());
        for rec in &self.records {
            if rec.id.trim().is_empty() || rec.text.trim().is_empty() || rec.source.trim().is_empty()
            {
                return Err((
                    "MEMORY_RECORD_INVALID_CONFIG",
                    format!("corrupt memory: record {} missing id/text/source", rec.id),
                ));
            }
            if !rec.confidence.is_finite() || !(0.0..=1.0).contains(&rec.confidence) {
                return Err((
                    "MEMORY_CONFIDENCE_INVALID_CONFIG",
                    format!(
                        "corrupt memory: record {} confidence {} outside 0.0..=1.0",
                        rec.id, rec.confidence
                    ),
                ));
            }
            if !ids.insert(rec.id.as_str()) {
                return Err((
                    "MEMORY_DUPLICATE_RECORD_ID_CONFIG",
                    format!("corrupt memory: duplicate record id: {}", rec.id),
                ));
            }
            if rec.hash != rec.compute_hash(&prev_hash) {
                return Err((
                    "MEMORY_HASH_CHAIN_BROKEN_INTERNAL",
                    format!(
                        "corrupt memory: hash chain broken at record {} \
                         (tampered, reordered or deleted record)",
                        rec.id
                    ),
                ));
            }
            prev_hash = rec.hash.clone();
            if let Some(old) = rec.supersedes.as_deref() {
                if old == rec.id {
                    return Err((
                        "MEMORY_SUPERSEDE_INVALID_CONFIG",
                        format!("corrupt memory: record {} supersedes itself", rec.id),
                    ));
                }
                // Append order guarantees the target precedes its
                // successor, which also makes cycles impossible here.
                if !ids.contains(old) {
                    return Err((
                        "MEMORY_SUPERSEDE_UNKNOWN_CONFIG",
                        format!(
                            "corrupt memory: record {} supersedes unknown/later record {old}",
                            rec.id
                        ),
                    ));
                }
                if superseded_by.insert(old, rec.id.as_str()).is_some() {
                    return Err((
                        "MEMORY_SUPERSEDE_FORKED_CONFIG",
                        format!(
                            "corrupt memory: record {old} superseded more than once (forked chain)"
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Apply the pruning policy (see [`CompactionPolicy`]). Chains are
    /// spliced around pruned records and the hash chain is recomputed
    /// from the old head as anchor. No-op policies leave `self` intact.
    /// Validating compaction: an out-of-range policy (NaN confidence
    /// floor, zero record cap) is an error, never a silent prune of
    /// the wrong records. [`Self::compact`] keeps the legacy
    /// infallible shape and no-ops on an invalid policy.
    pub fn try_compact(
        &mut self,
        policy: &CompactionPolicy,
    ) -> Result<CompactionReport, String> {
        if !policy.min_confidence.is_finite()
            || !(0.0..=1.0).contains(&policy.min_confidence)
        {
            return Err(format!(
                "compaction min_confidence {} outside 0.0..=1.0",
                policy.min_confidence
            ));
        }
        if policy.max_records == Some(0) {
            return Err(
                "compaction max_records=0 would forget everything; use forget() explicitly"
                    .into(),
            );
        }
        Ok(self.compact_inner(policy))
    }

    pub fn compact(&mut self, policy: &CompactionPolicy) -> CompactionReport {
        self.try_compact(policy).unwrap_or(CompactionReport {
            kept: self.records.len(),
            ..Default::default()
        })
    }

    fn compact_inner(&mut self, policy: &CompactionPolicy) -> CompactionReport {
        let dead = self.superseded_ids();
        let superseded: Vec<&MemoryRecord> = self
            .records
            .iter()
            .filter(|r| dead.contains(r.id.as_str()))
            .collect();
        // Newest `keep_superseded` superseded records are protected
        // from age/confidence pruning (but not from the hard cap).
        let protected: HashSet<&str> = superseded
            .iter()
            .rev()
            .take(policy.keep_superseded)
            .map(|r| r.id.as_str())
            .collect();
        let mut prune: HashSet<String> = HashSet::new();
        for rec in &superseded {
            if protected.contains(rec.id.as_str()) {
                continue;
            }
            let expired = policy
                .max_superseded_age_ms
                .is_some_and(|age| policy.now_ms.saturating_sub(rec.ts_ms) > age);
            if expired || rec.confidence < policy.min_confidence {
                prune.insert(rec.id.clone());
            }
        }
        // Hard cap: oldest superseded first, then lowest-confidence
        // (then oldest) current records.
        if let Some(cap) = policy.max_records {
            let mut excess = self.records.len().saturating_sub(prune.len()).saturating_sub(cap);
            if excess > 0 {
                for rec in &superseded {
                    if excess == 0 {
                        break;
                    }
                    if prune.insert(rec.id.clone()) {
                        excess -= 1;
                    }
                }
            }
            if excess > 0 {
                let mut current: Vec<&MemoryRecord> = self
                    .records
                    .iter()
                    .filter(|r| !dead.contains(r.id.as_str()) && !prune.contains(&r.id))
                    .collect();
                current.sort_by(|a, b| {
                    a.confidence
                        .total_cmp(&b.confidence)
                        .then(a.ts_ms.cmp(&b.ts_ms))
                });
                for rec in current.into_iter().take(excess) {
                    prune.insert(rec.id.clone());
                }
            }
        }
        if prune.is_empty() {
            return CompactionReport { kept: self.records.len(), ..Default::default() };
        }
        let dead_owned: HashSet<String> =
            dead.iter().map(|id| id.to_string()).collect();
        self.apply_prune(prune, &dead_owned)
    }

    /// Remove `prune` ids, splicing supersede chains and recomputing
    /// the hash chain from the old head as the new anchor.
    fn apply_prune(
        &mut self,
        prune: HashSet<String>,
        dead: &HashSet<String>,
    ) -> CompactionReport {
        let old_head = self.head_hash();
        let parent: HashMap<String, Option<String>> = self
            .records
            .iter()
            .map(|r| (r.id.clone(), r.supersedes.clone()))
            .collect();
        // Splice: a kept record whose supersedes target was pruned now
        // points at the nearest kept ancestor (or none).
        let splice = |target: Option<&str>| -> Option<String> {
            let mut cur = target.map(str::to_string);
            let mut seen = HashSet::new();
            while let Some(id) = cur {
                if !prune.contains(&id) {
                    return Some(id);
                }
                if !seen.insert(id.clone()) {
                    return None;
                }
                cur = parent.get(&id).cloned().flatten();
            }
            None
        };
        let mut kept: Vec<MemoryRecord> = Vec::new();
        let mut pruned_superseded = 0;
        let mut pruned_current = 0;
        for rec in &self.records {
            if prune.contains(&rec.id) {
                if dead.contains(rec.id.as_str()) {
                    pruned_superseded += 1;
                } else {
                    pruned_current += 1;
                }
                continue;
            }
            let mut rec = rec.clone();
            rec.supersedes = splice(rec.supersedes.as_deref());
            kept.push(rec);
        }
        self.anchor = Some(old_head.clone());
        let mut prev_hash = old_head.clone();
        for rec in &mut kept {
            rec.hash = rec.compute_hash(&prev_hash);
            prev_hash = rec.hash.clone();
        }
        let report = CompactionReport {
            kept: kept.len(),
            pruned_ids: self
                .records
                .iter()
                .filter(|r| prune.contains(&r.id))
                .map(|r| r.id.clone())
                .collect(),
            pruned_superseded,
            pruned_current,
            anchor: Some(old_head),
        };
        self.records = kept;
        report
    }

    /// Standalone atomic JSON save (same replace semantics as a
    /// checkpoint); refuses to save a memory that fails verification.
    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        self.save_to_with_monitor(path, &MonitorSink::default())
    }

    /// [`Self::save_to`] with an explicit sink; record text and the
    /// file path are never recorded.
    pub fn save_to_with_monitor(&self, path: &Path, sink: &MonitorSink) -> Result<(), String> {
        if let Err((code, msg)) = self.verify_inner() {
            point(sink, EventKind::Storage, "memory-save", Outcome::Failed,
                Some(Cause::new(code)), None,
                |e| e.detail_int("records_count", self.records.len() as i64));
            return Err(msg);
        }
        let written = serde_json::to_string_pretty(self)
            .map_err(|e| format!("serialize memory: {e}"))
            .and_then(|json| atomic_write(path, format!("{json}\n").as_bytes()));
        if let Err(msg) = &written {
            point(sink, EventKind::Storage, "memory-save", Outcome::Failed,
                Some(Cause::new("MEMORY_SAVE_FILE_IO")), None,
                |e| e.detail_fingerprint("error_fingerprint", msg));
        }
        written
    }

    pub fn load_from(path: &Path) -> Result<Self, String> {
        Self::load_from_with_monitor(path, &MonitorSink::default())
    }

    /// [`Self::load_from`] with an explicit sink: one `memory-load`
    /// pair; a hash-chain break is recorded exactly as
    /// `MEMORY_HASH_CHAIN_BROKEN_INTERNAL`.
    pub fn load_from_with_monitor(path: &Path, sink: &MonitorSink) -> Result<Self, String> {
        let op = MonitorOp::begin(sink, EventKind::Storage, "memory-load", None, |e| e);
        let text = match read_bounded(path, MAX_CHECKPOINT_FILE_BYTES) {
            Ok(text) => text,
            Err(BoundedReadError::TooLarge(bytes)) => {
                let msg = format!(
                    "memory file too large ({bytes} bytes, cap {MAX_CHECKPOINT_FILE_BYTES}): {}",
                    path.display()
                );
                op.fail(Cause::new("MEMORY_TOO_LARGE_FILE_IO"), Outcome::Failed, |e| {
                    e.detail_int("file_bytes", bytes as i64)
                });
                return Err(msg);
            }
            Err(BoundedReadError::Io(err)) => {
                let code = if err.kind() == std::io::ErrorKind::NotFound {
                    "MEMORY_NOT_FOUND_FILE_IO"
                } else {
                    "MEMORY_READ_FILE_IO"
                };
                let msg = format!("read memory {}: {err}", path.display());
                op.fail(Cause::new(code), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                });
                return Err(msg);
            }
        };
        let mem: Self = match serde_json::from_str(&text) {
            Ok(mem) => mem,
            Err(err) => {
                let msg = format!("parse memory {}: {err}", path.display());
                op.fail(Cause::new("MEMORY_PARSE_MALFORMED"), Outcome::Failed, |e| {
                    e.detail_fingerprint("error_fingerprint", &msg)
                        .detail_int("file_bytes", text.len() as i64)
                });
                return Err(msg);
            }
        };
        match mem.verify_inner() {
            Ok(()) => {
                op.finish(Outcome::Ok, None, |e| {
                    e.detail_int("records_count", mem.records.len() as i64)
                });
                Ok(mem)
            }
            Err((code, msg)) => {
                op.fail(Cause::new(code), Outcome::Failed, |e| {
                    e.detail_int("records_count", mem.records.len() as i64)
                });
                Err(format!("{msg} ({})", path.display()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// Unique scratch dir under the system temp dir; caller removes it.
    fn temp_dir(tag: &str) -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "unified-orchestration-checkpoint-{tag}-{}-{n}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_dag() -> Dag {
        let mut dag = Dag::default();
        dag.add("a", "first", vec![]).unwrap();
        dag.add("b", "second", vec!["a".into()]).unwrap();
        dag.add("c", "third", vec!["b".into()]).unwrap();
        dag
    }

    #[test]
    fn save_load_roundtrip_preserves_order_status_and_results() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("checkpoint.json");
        let mut dag = sample_dag();
        dag.complete("a", "did a");
        dag.tasks.get_mut("b").unwrap().status = TaskStatus::Running;

        save_checkpoint(&dag, &path).unwrap();
        let loaded = load_checkpoint(&path).unwrap();

        assert_eq!(loaded.order, vec!["a", "b", "c"]);
        assert_eq!(loaded.tasks["a"].status, TaskStatus::Done);
        assert_eq!(loaded.tasks["a"].result.as_deref(), Some("did a"));
        assert_eq!(loaded.tasks["b"].status, TaskStatus::Running);
        assert_eq!(loaded.tasks["b"].depends_on, vec!["a"]);
        assert_eq!(loaded.tasks["c"].status, TaskStatus::Pending);
        // Atomic save leaves no temp file behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_creates_parent_dirs_and_overwrites_previous() {
        let dir = temp_dir("overwrite");
        let path = dir.join("nested/deeper/checkpoint.json");
        let mut dag = sample_dag();
        save_checkpoint(&dag, &path).unwrap();
        dag.complete("a", "did a");
        save_checkpoint(&dag, &path).unwrap();

        let loaded = load_checkpoint(&path).unwrap();
        assert_eq!(loaded.tasks["a"].status, TaskStatus::Done);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_skips_done_and_requeues_running() {
        let dir = temp_dir("resume");
        let path = dir.join("checkpoint.json");
        let mut dag = sample_dag();
        dag.complete("a", "did a");
        // Simulate a crash while b was in flight, with a partial result.
        let b = dag.tasks.get_mut("b").unwrap();
        b.status = TaskStatus::Running;
        b.result = Some("partial".into());
        save_checkpoint(&dag, &path).unwrap();

        let (mut resumed, report) = resume_checkpoint(&path).unwrap();
        assert_eq!(report.skipped_done, vec!["a"]);
        assert_eq!(report.requeued, vec!["b"]);
        assert_eq!(report.pending, vec!["c"]);
        assert!(report.failed_or_blocked.is_empty());
        assert_eq!(resumed.tasks["b"].status, TaskStatus::Pending);
        assert_eq!(resumed.tasks["b"].result, None);
        assert_eq!(remaining(&resumed), vec!["b", "c"]);
        assert_eq!(resumed.ready(), vec!["b"]);

        // Running the resumed DAG must not re-execute the Done task.
        let ran = std::sync::Mutex::new(Vec::new());
        crate::run_dag(&mut resumed, 1, |t| {
            ran.lock().unwrap().push(t.id.clone());
            Ok(format!("did {}", t.id))
        })
        .unwrap();
        assert_eq!(*ran.lock().unwrap(), vec!["b", "c"]);
        assert!(resumed.all_done());
        assert_eq!(resumed.tasks["a"].result.as_deref(), Some("did a"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resume_preserves_failed_and_blocked() {
        let dir = temp_dir("failed");
        let path = dir.join("checkpoint.json");
        let mut dag = sample_dag();
        dag.fail("a", "boom"); // b and (transitively) c become Blocked
        save_checkpoint(&dag, &path).unwrap();

        let (resumed, report) = resume_checkpoint(&path).unwrap();
        assert_eq!(report.failed_or_blocked, vec!["a", "b", "c"]);
        assert_eq!(resumed.tasks["a"].status, TaskStatus::Failed);
        assert_eq!(resumed.tasks["a"].result.as_deref(), Some("boom"));
        assert_eq!(resumed.tasks["b"].status, TaskStatus::Blocked);
        assert!(report.newly_blocked.is_empty());
        assert_eq!(resumed.tasks["c"].status, TaskStatus::Blocked);
        assert!(remaining(&resumed).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_rejects_missing_corrupt_and_wrong_version() {
        let dir = temp_dir("corrupt");
        assert!(load_checkpoint(&dir.join("nope.json")).is_err());

        let path = dir.join("checkpoint.json");
        std::fs::write(&path, "{not json").unwrap();
        assert!(load_checkpoint(&path).is_err());

        std::fs::write(&path, r#"{"version":99,"saved_at_ms":0,"tasks":[]}"#).unwrap();
        let err = load_checkpoint(&path).unwrap_err();
        assert!(err.contains("version"), "unexpected error: {err}");

        // Duplicate task ids are corrupt, not silently merged.
        let dup = r#"{"version":1,"saved_at_ms":0,"tasks":[
            {"id":"a","title":"x","depends_on":[],"status":"Pending","result":null},
            {"id":"a","title":"y","depends_on":[],"status":"Done","result":"r"}]}"#;
        std::fs::write(&path, dup).unwrap();
        assert!(load_checkpoint(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn event_log_is_append_only_and_tolerates_torn_line() {
        let dir = temp_dir("events");
        let log = EventLog::new(dir.join("events.jsonl"));
        assert!(log.read_all().unwrap().is_empty());

        log.append("task_started", Some("a"), "attempt 1").unwrap();
        log.append("task_done", Some("a"), "ok").unwrap();
        let before = std::fs::read_to_string(&log.path).unwrap();
        log.append("task_started", Some("b"), "attempt 1").unwrap();
        let after = std::fs::read_to_string(&log.path).unwrap();
        // Append-only: earlier bytes are an untouched prefix.
        assert!(after.starts_with(&before) && after.len() > before.len());

        // Simulate a crash mid-append: torn final line is skipped.
        {
            let mut f = std::fs::OpenOptions::new().append(true).open(&log.path).unwrap();
            write!(f, "{{\"ts_ms\":1,\"kind\":\"task_do").unwrap();
        }
        let events = log.read_all().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].kind, "task_started");
        assert_eq!(events[1].task_id.as_deref(), Some("a"));
        assert_eq!(log.events_for("a").unwrap().len(), 2);
        assert_eq!(log.events_for("missing").unwrap().len(), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_save_and_resume_are_logged() {
        let dir = temp_dir("store");
        let store = CheckpointStore::new(dir.join("state"));
        let mut dag = sample_dag();
        dag.complete("a", "did a");
        dag.tasks.get_mut("b").unwrap().status = TaskStatus::Running;
        store.save(&dag).unwrap();
        store.log("task_started", Some("b"), "attempt 1").unwrap();

        let (resumed, report) = store.resume().unwrap();
        assert_eq!(report.skipped_done, vec!["a"]);
        assert_eq!(report.requeued, vec!["b"]);
        assert_eq!(resumed.ready(), vec!["b"]);

        let kinds: Vec<String> = store
            .event_log
            .read_all()
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(kinds, vec!["checkpoint_saved", "task_started", "checkpoint_resumed"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn tampered_checkpoint_rejected_by_checksum() {
        let dir = temp_dir("tamper");
        let path = dir.join("checkpoint.json");
        let mut dag = sample_dag();
        dag.complete("a", "did a");
        save_checkpoint(&dag, &path).unwrap();
        // Hand-edit a result: JSON stays valid, checksum must catch it.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("did a", "forged")).unwrap();
        let err = load_checkpoint(&path).unwrap_err();
        assert!(err.contains("checksum"), "unexpected: {err}");
        assert!(resume_checkpoint(&path).is_err());

        // Stripping the checksum from a v2 file is also corrupt.
        save_checkpoint(&dag, &path).unwrap();
        let mut v: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        v.as_object_mut().unwrap().remove("checksum");
        std::fs::write(&path, v.to_string()).unwrap();
        assert!(load_checkpoint(&path).unwrap_err().contains("without checksum"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_v1_loads_and_migrates_to_v2() {
        let dir = temp_dir("legacy");
        let path = dir.join("checkpoint.json");
        std::fs::write(
            &path,
            r#"{"version":1,"saved_at_ms":7,"tasks":[
                {"id":"a","title":"x","depends_on":[],"status":"Done","result":"r"}]}"#,
        )
        .unwrap();
        let cp = Checkpoint::load_from(&path).unwrap();
        assert_eq!(cp.verify_integrity().unwrap().checksum, ChecksumStatus::LegacyUnchecked);
        let mut migrated = cp.clone();
        migrated.migrate().unwrap();
        assert_eq!(migrated.version, 2);
        assert_eq!(migrated.saved_at_ms, 7);
        assert_eq!(migrated.verify_integrity().unwrap().checksum, ChecksumStatus::Verified);
        // Saving a legacy struct upgrades it on disk.
        cp.save_to(&path).unwrap();
        let reloaded = Checkpoint::load_from(&path).unwrap();
        assert_eq!(reloaded.version, 2);
        assert!(reloaded.checksum.is_some());
        // Version 0 is not silently accepted either.
        std::fs::write(&path, r#"{"version":0,"saved_at_ms":0,"tasks":[]}"#).unwrap();
        assert!(load_checkpoint(&path).unwrap_err().contains("version"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn corrupt_cycle_and_self_dependency_rejected() {
        let dir = temp_dir("cycle");
        let path = dir.join("checkpoint.json");
        // Hand-built v1 files (no checksum) still get structural checks.
        std::fs::write(
            &path,
            r#"{"version":1,"saved_at_ms":0,"tasks":[
                {"id":"a","title":"x","depends_on":["b"],"status":"Pending","result":null},
                {"id":"b","title":"y","depends_on":["a"],"status":"Pending","result":null}]}"#,
        )
        .unwrap();
        assert!(load_checkpoint(&path).unwrap_err().contains("cycle"));
        std::fs::write(
            &path,
            r#"{"version":1,"saved_at_ms":0,"tasks":[
                {"id":"a","title":"x","depends_on":["a"],"status":"Pending","result":null}]}"#,
        )
        .unwrap();
        assert!(load_checkpoint(&path).unwrap_err().contains("itself"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_generations_backup_rotation_and_corrupt_primary_recovery() {
        let dir = temp_dir("backup");
        let store = CheckpointStore::new(dir.join("state"));
        let mut dag = sample_dag();
        store.save(&dag).unwrap(); // generation 1, no backup yet
        assert!(!store.backup_path.exists());
        dag.complete("a", "did a");
        store.save(&dag).unwrap(); // generation 2, gen-1 rotated to backup
        let primary = Checkpoint::load_from(&store.checkpoint_path).unwrap();
        let backup = Checkpoint::load_from(&store.backup_path).unwrap();
        assert_eq!((primary.generation, backup.generation), (2, 1));

        // Crash/tamper corrupts the primary: resume recovers generation 1
        // and flags it; strict load still fails closed.
        std::fs::write(&store.checkpoint_path, "{torn").unwrap();
        assert!(store.load().is_err());
        let (resumed, report) = store.resume().unwrap();
        assert!(report.recovered_from_backup);
        assert_eq!(report.generation, 1);
        assert_eq!(resumed.tasks["a"].status, TaskStatus::Pending);
        let kinds: Vec<String> =
            store.event_log.read_all().unwrap().into_iter().map(|e| e.kind).collect();
        assert_eq!(kinds.last().map(String::as_str), Some("checkpoint_recovered_from_backup"));

        // Both corrupt: fail closed, nothing loaded.
        std::fs::write(&store.backup_path, "{torn").unwrap();
        let err = store.resume().unwrap_err();
        assert!(err.contains("unrecoverable"), "unexpected: {err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provenance_supersede_chain_current_and_validation() {
        let mut mem = ProvenanceMemory::new();
        let a = mem.record_at("m1", "price", "gold 100", "task:a", 0.9, 10, None).unwrap();
        mem.record_at("m2", "price", "gold 110", "task:b", 0.8, 20, Some("m1")).unwrap();
        mem.record_at("m3", "price", "gold 105", "user", 1.0, 30, Some("m2")).unwrap();
        assert_eq!(a, "m1");
        assert!(mem.is_current("m3") && !mem.is_current("m1"));
        let chain: Vec<&str> = mem.chain("m2").iter().map(|r| r.id.as_str()).collect();
        assert_eq!(chain, vec!["m1", "m2", "m3"]);
        // Search sees only the current fact, not superseded values.
        assert_eq!(mem.search_current("gold").len(), 1);
        assert_eq!(mem.search_current("gold")[0].text, "gold 105");
        assert!(mem.search_current("100").is_empty());
        mem.verify().unwrap();

        // Validation: fork, dangling target, bad confidence, no source, dup id.
        assert!(mem.record_at("m4", "price", "x", "s", 0.5, 40, Some("m1")).is_err());
        assert!(mem.record_at("m4", "price", "x", "s", 0.5, 40, Some("nope")).is_err());
        assert!(mem.record_at("m4", "price", "x", "s", 1.5, 40, None).is_err());
        assert!(mem.record_at("m4", "price", "x", "s", f32::NAN, 40, None).is_err());
        assert!(mem.record_at("m4", "price", "x", " ", 0.5, 40, None).is_err());
        assert!(mem.record_at("m1", "price", "x", "s", 0.5, 40, None).is_err());
        // Auto-id supersede keeps the category.
        let id = mem.supersede("m3", "gold 108", "task:c", 0.95).unwrap();
        assert_eq!(mem.current()[0].id, id);
        assert_eq!(mem.current()[0].category, "price");
        mem.verify().unwrap();
    }

    #[test]
    fn provenance_hash_chain_detects_tamper_and_deletion() {
        let dir = temp_dir("memhash");
        let path = dir.join("memory.json");
        let mut mem = ProvenanceMemory::new();
        mem.record_at("m1", "c", "one", "s", 0.9, 1, None).unwrap();
        mem.record_at("m2", "c", "two", "s", 0.9, 2, Some("m1")).unwrap();
        mem.record_at("m3", "c", "three", "s", 0.9, 3, None).unwrap();
        mem.save_to(&path).unwrap();
        assert_eq!(ProvenanceMemory::load_from(&path).unwrap(), mem);

        // Edit a text in place: hash chain breaks.
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("two", "TWO")).unwrap();
        assert!(ProvenanceMemory::load_from(&path).unwrap_err().contains("hash chain"));

        // Delete the middle record: successor's link dangles.
        let mut v: serde_json::Value = serde_json::from_str(&text).unwrap();
        v["records"].as_array_mut().unwrap().remove(1);
        std::fs::write(&path, v.to_string()).unwrap();
        assert!(ProvenanceMemory::load_from(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn compaction_prunes_superseded_splices_chain_and_keeps_current() {
        let mut mem = ProvenanceMemory::new();
        // Chain m1 -> m2 -> m3 (current), plus an unrelated current m4.
        mem.record_at("m1", "c", "v1", "s", 0.9, 100, None).unwrap();
        mem.record_at("m2", "c", "v2", "s", 0.9, 200, Some("m1")).unwrap();
        mem.record_at("m3", "c", "v3", "s", 0.9, 300, Some("m2")).unwrap();
        mem.record_at("m4", "c", "other", "s", 0.1, 50, None).unwrap();
        let policy = CompactionPolicy {
            max_records: None,
            max_superseded_age_ms: Some(1_000),
            keep_superseded: 0,
            min_confidence: 0.2,
            now_ms: 10_000,
        };
        let report = mem.compact(&policy);
        // Only expired superseded pruned; low-confidence *current* m4 kept.
        assert_eq!(report.pruned_ids, vec!["m1", "m2"]);
        assert_eq!((report.pruned_superseded, report.pruned_current), (2, 0));
        assert!(report.anchor.is_some() && mem.anchor == report.anchor);
        assert_eq!(mem.records.len(), 2);
        // Chain spliced: m3 no longer points at pruned m2, verify passes.
        assert_eq!(mem.records[0].supersedes, None);
        mem.verify().unwrap();
        assert_eq!(mem.current().len(), 2);
        // New records still chain from the compacted head.
        mem.record_at("m5", "c", "v4", "s", 0.9, 400, Some("m3")).unwrap();
        mem.verify().unwrap();

        // Hard cap: superseded go first, then lowest-confidence current.
        let cap = CompactionPolicy {
            max_records: Some(1),
            max_superseded_age_ms: None,
            keep_superseded: 50,
            min_confidence: 0.0,
            now_ms: 10_000,
        };
        let report = mem.compact(&cap);
        assert_eq!(report.kept, 1);
        assert_eq!(mem.records[0].id, "m5"); // highest-confidence current survives
        mem.verify().unwrap();
        // No-op compaction leaves everything untouched.
        let before = mem.clone();
        assert_eq!(mem.compact(&cap).pruned_ids.len(), 0);
        assert_eq!(mem, before);
    }

    #[test]
    fn checkpoint_embeds_memory_and_store_carries_it_forward() {
        let dir = temp_dir("embedded");
        let store = CheckpointStore::new(dir.join("state"));
        let mut mem = ProvenanceMemory::new();
        mem.record_at("m1", "fact", "sky blue", "task:a", 0.9, 1, None).unwrap();
        let mut dag = sample_dag();
        dag.complete("a", "did a");
        store.save_with_memory(&dag, &mem).unwrap();

        // A later DAG-only save must not drop the embedded memory.
        dag.complete("b", "did b");
        store.save(&dag).unwrap();
        let state = store.resume_full().unwrap();
        assert_eq!(state.report.generation, 2);
        assert_eq!(state.integrity.checksum, ChecksumStatus::Verified);
        assert_eq!(state.memory.records.len(), 1);
        assert_eq!(state.memory.current()[0].text, "sky blue");
        assert_eq!(state.report.skipped_done, vec!["a", "b"]);

        // Tampering with embedded memory breaks the checkpoint checksum.
        let text = std::fs::read_to_string(&store.checkpoint_path).unwrap();
        std::fs::write(&store.checkpoint_path, text.replace("sky blue", "sky green")).unwrap();
        assert!(Checkpoint::load_from(&store.checkpoint_path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn event_log_compaction_keeps_tail_with_marker() {
        let dir = temp_dir("logcompact");
        let log = EventLog::new(dir.join("events.jsonl"));
        for i in 0..5 {
            log.append("tick", None, &format!("n{i}")).unwrap();
        }
        assert_eq!(log.compact(10).unwrap(), 0); // nothing to prune
        assert_eq!(log.compact(2).unwrap(), 3);
        let events = log.read_all().unwrap();
        assert_eq!(events.len(), 3);
        assert_eq!(events[0].kind, "log_compacted");
        assert!(events[0].detail.contains("pruned 3"));
        assert_eq!(events[1].detail, "n3");
        assert_eq!(events[2].detail, "n4");
        // Appends continue normally after compaction.
        log.append("tick", None, "n5").unwrap();
        assert_eq!(log.read_all().unwrap().len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn provenance_query_filters_current_records_only() {
        let mut mem = ProvenanceMemory::new();
        mem.record_at("m1", "price", "gold 100", "tool:market", 0.9, 1, None).unwrap();
        mem.record_at("m2", "price", "gold 105", "tool:market", 0.95, 2, Some("m1")).unwrap();
        mem.record_at("m3", "price", "silver 30", "user", 0.5, 3, None).unwrap();
        mem.record_at("m4", "news", "gold rally", "tool:news", 0.8, 4, None).unwrap();
        // Superseded m1 never matches, even by exact needle.
        assert!(mem.query_current(None, None, Some("gold 100"), 0.0).is_empty());
        let hits = mem.query_current(Some("PRICE"), Some("tool:market"), Some("gold"), 0.9);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "m2");
        assert_eq!(mem.query_current(None, None, None, 0.85).len(), 1);
        assert_eq!(mem.query_current(None, None, None, 0.0).len(), 3);
        assert_eq!(
            mem.current_sources(),
            vec!["tool:market".to_string(), "tool:news".to_string(), "user".to_string()]
        );
    }

    #[test]
    fn deep_chain_checkpoint_verifies_without_stack_overflow() {
        // Adversarial corruption surface: a 20k-deep dependency
        // chain (and the same chain closed into a cycle) must be
        // decided by the iterative DFS, not crash the loader.
        let n = 20_000usize;
        let mut tasks: Vec<Task> = (0..n)
            .map(|i| Task {
                id: format!("t{i}"),
                title: "x".into(),
                depends_on: if i == 0 { vec![] } else { vec![format!("t{}", i - 1)] },
                status: TaskStatus::Pending,
                result: None,
                cause_code: None,
            })
            .collect();
        let mut cp = Checkpoint {
            version: Checkpoint::VERSION,
            saved_at_ms: 0,
            tasks: tasks.clone(),
            generation: 1,
            memory: ProvenanceMemory::default(),
            checksum: None,
        };
        cp.stamp_checksum();
        assert!(cp.verify_integrity().is_ok());
        tasks[0].depends_on = vec![format!("t{}", n - 1)];
        cp.tasks = tasks;
        cp.stamp_checksum();
        let err = cp.verify_integrity().unwrap_err();
        assert!(err.contains("cycle"), "{err}");
    }

    #[test]
    fn concurrent_store_saves_serialize_generations() {
        // Adversarial: parallel saves of one store must not collide
        // on generation or tear the backup rotation.
        let dir = temp_dir("concurrent-save");
        let store = CheckpointStore::new(&dir).with_monitor(MonitorSink::Disabled);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                let store = store.clone();
                scope.spawn(move || {
                    let mut dag = Dag { bug_monitor: MonitorSink::Disabled, ..Dag::default() };
                    dag.add("a", "first", vec![]).unwrap();
                    store.save(&dag).unwrap();
                });
            }
        });
        let primary = Checkpoint::load_from(&store.checkpoint_path).unwrap();
        assert_eq!(primary.generation, 8, "every save got its own generation");
        let backup = Checkpoint::load_from(&store.backup_path).unwrap();
        assert_eq!(backup.generation, 7, "backup is the previous valid generation");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- Wave 11 adversarial tests ----

    #[test]
    fn wave11_event_log_malformed_middle_line_is_error_torn_tail_tolerated() {
        let dir = temp_dir("wave11-eventlog");
        let log = EventLog::new(dir.join("events.jsonl")).with_monitor(MonitorSink::Disabled);
        log.append("started", Some("a"), "one").unwrap();
        log.append("done", Some("a"), "two").unwrap();
        // Torn final line (crash mid-append, no trailing newline).
        {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(dir.join("events.jsonl")).unwrap();
            f.write_all(b"{\"kind\":\"tor").unwrap();
        }
        assert_eq!(log.read_all().unwrap().len(), 2, "torn tail tolerated");
        // Malformed line in the middle is corruption, not a torn tail.
        let good = std::fs::read_to_string(dir.join("events.jsonl")).unwrap();
        let mut lines: Vec<&str> = good.lines().collect();
        lines.insert(1, "not json at all");
        std::fs::write(dir.join("events.jsonl"), lines.join("\n") + "\n").unwrap();
        assert!(log.read_all().is_err(), "malformed middle line must error");
        assert!(log.compact(1).is_err(), "compaction must refuse corrupt log");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave11_store_corrupt_primary_keeps_backup_memory_and_generation() {
        let dir = temp_dir("wave11-store");
        let store = CheckpointStore::new(&dir).with_monitor(MonitorSink::Disabled);
        let dag = sample_dag();
        let mut memory = ProvenanceMemory::new();
        memory.remember("fact", "the depot opens at dawn", "ops", 0.9).unwrap();
        store.save_with_memory(&dag, &memory).unwrap();
        store.save(&dag).unwrap(); // generation 2, backup gen 1 with memory
        // Corrupt the primary; next save must carry memory and
        // generation from the backup, not reset to generation 1.
        std::fs::write(&store.checkpoint_path, "{corrupt").unwrap();
        store.save(&dag).unwrap();
        let primary = Checkpoint::load_from(&store.checkpoint_path).unwrap();
        assert!(primary.generation >= 2, "generation regressed: {}", primary.generation);
        assert_eq!(primary.memory.records.len(), 1, "carried memory lost");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn wave11_forget_splices_chain_and_ranked_recall_excludes_superseded() {
        let mut memory = ProvenanceMemory::new();
        memory.record_at("m1", "fact", "depot opens at dawn", "ops", 0.9, 1_000, None).unwrap();
        memory.record_at("m2", "fact", "depot opens at sunrise", "ops", 0.95, 2_000, Some("m1")).unwrap();
        memory.record_at("m3", "fact", "depot closes at dusk", "ops", 0.8, 3_000, None).unwrap();
        let ranked = memory.recall_current("depot opens", 4_000, 10);
        assert_eq!(ranked[0].record.id, "m2");
        assert!(ranked.iter().all(|r| r.record.id != "m1"), "superseded never recalled");
        // Forget the middle of the chain: m2 becomes root, verify passes.
        let report = memory.forget(&["m1"]).unwrap();
        assert_eq!(report.pruned_ids, vec!["m1".to_string()]);
        memory.verify().unwrap();
        assert!(memory.is_current("m2"));
        // Unknown id: all-or-nothing.
        assert!(memory.forget(&["m2", "nope"]).is_err());
        assert!(memory.is_current("m2"), "failed forget changed nothing");
        // Empty category rejected.
        assert!(memory.record_at("m9", " ", "text", "ops", 0.5, 4_000, None).is_err());
    }

    #[test]
    fn wave11_try_compact_rejects_invalid_policy() {
        let mut memory = ProvenanceMemory::new();
        memory.remember("fact", "keep me", "ops", 0.9).unwrap();
        let nan_policy = CompactionPolicy { min_confidence: f32::NAN, ..Default::default() };
        assert!(memory.try_compact(&nan_policy).is_err());
        let zero_policy = CompactionPolicy { max_records: Some(0), ..Default::default() };
        assert!(memory.try_compact(&zero_policy).is_err());
        assert_eq!(memory.records.len(), 1, "invalid policy pruned nothing");
    }

    #[test]
    fn wave16_upsert_current_idempotent_then_supersedes() {
        let mut memory = ProvenanceMemory::new();
        let first = memory
            .upsert_current("mission", "total 1000 verified", "mission:abc", 0.9)
            .unwrap();
        assert_eq!(first.as_str(), "created");
        // Same fact again (repeated/resumed mission): no duplicate.
        let again = memory
            .upsert_current("mission", "total 1000 verified", "mission:abc", 0.9)
            .unwrap();
        assert_eq!(again, MemoryUpsert::Unchanged(first.current_id().to_string()));
        assert_eq!(memory.records.len(), 1);
        // Changed fact from the same source supersedes, history kept.
        let changed = memory
            .upsert_current("mission", "total 1200 verified", "mission:abc", 0.9)
            .unwrap();
        assert_eq!(changed.as_str(), "superseded");
        assert_eq!(memory.records.len(), 2);
        assert_eq!(memory.current().len(), 1);
        assert_eq!(memory.current()[0].text, "total 1200 verified");
        assert_eq!(memory.chain(changed.current_id()).len(), 2);
        memory.verify().unwrap();
        // A different source is a different fact, not a supersede.
        let other = memory
            .upsert_current("mission", "total 1200 verified", "mission:xyz", 0.9)
            .unwrap();
        assert_eq!(other.as_str(), "created");
        assert_eq!(memory.current().len(), 2);
        memory.verify().unwrap();
    }
}
