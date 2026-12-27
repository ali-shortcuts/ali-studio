//! Crash-safe, race-safe file persistence shared by the news store,
//! push registries and reader state (wave 21).
//!
//! Two failure modes this closes:
//! * **Torn writes**: writing a JSON/JSONL file in place means a
//!   crash (or a second writer) can leave a half-written file that
//!   then fails to load, losing every subscription/setting. Writes
//!   here go to a unique sibling temp file, are fsynced, renamed
//!   over the target (atomic on the same filesystem; on Windows
//!   the rename and the lock-file churn retry through transient
//!   sharing violations instead of failing the write), and the
//!   parent directory is fsynced so the rename itself is durable.
//! * **Lost updates**: two processes (or two HTTP handler threads
//!   in separate processes) doing load-modify-save on the same file
//!   silently drop each other's changes. [`FileLock`] is an
//!   inter-process advisory lock (a `create_new` lock file) held
//!   across the whole read-modify-write transaction; a lock older
//!   than [`STALE_LOCK_MS`] is treated as abandoned by a crashed
//!   holder and broken, so a crash cannot wedge the store forever.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

/// A lock file untouched for this long is assumed abandoned.
pub const STALE_LOCK_MS: u128 = 30_000;
/// How long to wait for a live lock holder before giving up.
pub const LOCK_TIMEOUT_MS: u64 = 10_000;
/// Largest persisted file read into memory. Matches the platform
/// backup cap: a store/registry past this is corrupt or hostile,
/// and reading it uncapped would let a planted file exhaust
/// memory on every load. Reads fail closed over the cap.
pub const MAX_PERSIST_BYTES: usize = 256 * 1024 * 1024;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn unique_token() -> String {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}-{}-{}", std::process::id(), unified_core::now_ms(), n)
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(".lock");
    PathBuf::from(name)
}

/// Whether `e` is a transient Windows sharing/access conflict:
/// `ERROR_ACCESS_DENIED` (5), `ERROR_SHARING_VIOLATION` (32) or
/// `ERROR_LOCK_VIOLATION` (33). Windows returns these — not
/// `AlreadyExists` — when a name is delete-pending (the previous
/// holder just removed the lock file), when the destination of a
/// rename is still open in a reader, or while an antivirus/indexer
/// briefly holds a just-written file. All three clear on their own
/// within milliseconds, so callers retry instead of failing. On
/// Unix the same errnos are genuine permission errors and are
/// never retried.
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

/// Remove a file, retrying briefly through transient Windows
/// sharing conflicts (see [`is_transient_windows_conflict`]).
/// `NotFound` is success: the goal state is "gone".
fn remove_file_retrying(path: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        match std::fs::remove_file(path) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) if is_transient_windows_conflict(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Replace `path` with the already-written, already-fsynced temp
/// file `tmp`. `std::fs::rename` on Windows is `MoveFileExW` with
/// `MOVEFILE_REPLACE_EXISTING`, so it does replace an existing
/// destination — but it fails with access-denied/sharing-violation
/// while the destination (or the temp file) is momentarily open
/// elsewhere: an unlocked reader, an antivirus scan of the file we
/// just wrote, a delete-pending name. Those clear quickly, so
/// retry with backoff. The destination is deliberately *not*
/// removed first: that would open a window where the store does
/// not exist at all (and a crash there loses the old contents),
/// which is exactly what the temp+rename dance exists to prevent.
fn replace_file(tmp: &Path, path: &Path) -> std::io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut delay = Duration::from_millis(5);
    loop {
        match std::fs::rename(tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) if is_transient_windows_conflict(&e) && Instant::now() < deadline => {
                std::thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(50));
            }
            Err(e) => return Err(e),
        }
    }
}

fn ensure_parent(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
    }
    Ok(())
}

/// Inter-process advisory lock guarding one data file. Dropping
/// the guard releases the lock (only if it is still ours).
#[derive(Debug)]
pub struct FileLock {
    path: PathBuf,
    token: String,
}

impl FileLock {
    /// Acquire the lock for `path` (the data file, not the lock
    /// file), waiting up to [`LOCK_TIMEOUT_MS`] for a live holder
    /// and breaking locks abandoned for over [`STALE_LOCK_MS`].
    pub fn acquire(path: &Path) -> Result<FileLock, String> {
        ensure_parent(path)?;
        let lock = lock_path(path);
        let token = unique_token();
        let deadline = Instant::now() + Duration::from_millis(LOCK_TIMEOUT_MS);
        // First transient-conflict failure with no lock file
        // present (see the contention arm): only a brief grace is
        // contention; past that it is a real permission error.
        let mut orphan_conflict_since: Option<Instant> = None;
        loop {
            match std::fs::OpenOptions::new().write(true).create_new(true).open(&lock) {
                Ok(mut file) => {
                    if let Err(e) = writeln!(file, "{token}").and_then(|_| file.sync_data()) {
                        drop(file);
                        let _ = remove_file_retrying(&lock);
                        return Err(format!("lock {}: {e}", lock.display()));
                    }
                    return Ok(FileLock { path: lock, token });
                }
                // Contention. On Windows this is not always
                // AlreadyExists: create_new against a lock file
                // whose previous holder just removed it (name
                // delete-pending) or that a scanner momentarily
                // holds fails with access-denied/sharing-violation
                // instead. That is the same "another writer is
                // here" signal, so wait/retry the same way rather
                // than failing the write. A transient error with
                // no lock file present for over two seconds is a
                // genuine permission problem, not contention, and
                // is reported as itself below.
                Err(e)
                    if e.kind() == std::io::ErrorKind::AlreadyExists
                        || is_transient_windows_conflict(&e) =>
                {
                    // Break an abandoned lock (crashed holder). The
                    // mtime check and removal are not atomic, but
                    // create_new still arbitrates the winner, and a
                    // live holder refreshes nothing — it holds for
                    // far less than STALE_LOCK_MS in practice.
                    let lock_meta = std::fs::metadata(&lock);
                    if e.kind() != std::io::ErrorKind::AlreadyExists
                        && lock_meta
                            .as_ref()
                            .is_err_and(|m| m.kind() == std::io::ErrorKind::NotFound)
                    {
                        // Access-denied/sharing-violation but no
                        // lock file to contend with: delete-pending
                        // names clear in milliseconds, so if this
                        // persists it is a genuine permission
                        // failure — surface it, do not mask it as a
                        // lock timeout ten seconds later.
                        let since = *orphan_conflict_since.get_or_insert_with(Instant::now);
                        if since.elapsed() > Duration::from_secs(2) {
                            return Err(format!("lock {}: {e}", lock.display()));
                        }
                    } else {
                        orphan_conflict_since = None;
                    }
                    let stale = lock_meta
                        .and_then(|m| m.modified())
                        .map(|t| {
                            t.elapsed().map(|d| d.as_millis() > STALE_LOCK_MS).unwrap_or(false)
                        })
                        .unwrap_or(false);
                    if stale {
                        let _ = remove_file_retrying(&lock);
                        continue;
                    }
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "timed out waiting for lock {} (another writer is active)",
                            lock.display()
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => {
                    return Err(format!("lock {}: {e}", lock.display()));
                }
            }
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // Only remove the lock if it still carries our token: if it
        // was broken as stale and re-acquired by someone else, their
        // lock must survive our drop.
        // Capped read: the lock file holds one short token; a
        // planted oversize lock must not be slurped whole.
        let contents = std::fs::File::open(&self.path).and_then(|f| {
            let mut buf = String::new();
            f.take(256).read_to_string(&mut buf).map(|_| buf)
        });
        if let Ok(contents) = contents {
            if contents.trim() == self.token {
                // Retry through a momentary Windows sharing
                // conflict: a lock file left behind here wedges
                // every writer until it ages out as stale.
                let _ = remove_file_retrying(&self.path);
            }
        }
    }
}

fn sync_parent_dir(path: &Path) {
    #[cfg(unix)]
    {
        if let Some(parent) = path.parent() {
            let dir = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
            if let Ok(file) = std::fs::File::open(dir) {
                let _ = file.sync_all();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Atomically replace `path` with `bytes` (unique temp + fsync +
/// rename + directory fsync). The caller must already hold
/// [`FileLock`] for `path` when the write is part of a
/// read-modify-write transaction; use [`atomic_write`] otherwise.
pub fn atomic_write_locked(path: &Path, bytes: &[u8]) -> Result<(), String> {
    ensure_parent(path)?;
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "data".into());
    let tmp = path.with_file_name(format!(".{file_name}.tmp-{}", unique_token()));
    let write_result = (|| -> Result<(), String> {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        file.write_all(bytes)
            .map_err(|e| format!("write {}: {e}", tmp.display()))?;
        // Preserve the replaced file's permissions: a 0600 push
        // registry must not widen to the umask default on rewrite.
        #[cfg(unix)]
        if let Ok(meta) = std::fs::metadata(path) {
            let _ = file.set_permissions(meta.permissions());
        }
        file.sync_all().map_err(|e| format!("sync {}: {e}", tmp.display()))?;
        // Close before renaming: on Windows a rename/replace of a
        // file this process still holds open (and a replace of a
        // destination another handle holds) can fail with a
        // sharing violation even though Unix would not notice.
        drop(file);
        replace_file(&tmp, path)
            .map_err(|e| format!("rename to {}: {e}", path.display()))?;
        sync_parent_dir(path);
        Ok(())
    })();
    if write_result.is_err() {
        let _ = remove_file_retrying(&tmp);
    }
    write_result
}

/// [`atomic_write_locked`] under the file lock: safe against
/// concurrent writers in other processes.
pub fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let _lock = FileLock::acquire(path)?;
    atomic_write_locked(path, bytes)
}

/// Read a whole file under its lock; `Ok(None)` when it does not
/// exist yet (first run is not an error).
pub fn read_locked(path: &Path) -> Result<Option<String>, String> {
    let _lock = FileLock::acquire(path)?;
    read_unlocked(path)
}

/// Read without taking the lock (caller already holds it).
pub fn read_unlocked(path: &Path) -> Result<Option<String>, String> {
    read_unlocked_capped(path, MAX_PERSIST_BYTES)
}

/// [`read_unlocked`] with an explicit cap: at most `max_bytes` are
/// read (streamed, so a growing/special file cannot outrun a
/// metadata check); a longer file is an error, never a truncated
/// read that would parse as silently-missing data.
fn read_unlocked_capped(path: &Path, max_bytes: usize) -> Result<Option<String>, String> {
    let file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("read {}: {e}", path.display())),
    };
    let mut raw = Vec::new();
    file.take(max_bytes as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| format!("read {}: {e}", path.display()))?;
    if raw.len() > max_bytes {
        return Err(format!(
            "read {}: file exceeds {max_bytes} byte limit",
            path.display()
        ));
    }
    String::from_utf8(raw)
        .map(Some)
        .map_err(|_| format!("read {}: invalid utf-8", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("unified-news-persist-{}", unique_token()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    #[test]
    fn atomic_write_roundtrip_and_no_temp_left() {
        let path = temp_path("data.json");
        atomic_write(&path, b"{\"a\":1}").unwrap();
        atomic_write(&path, b"{\"a\":2}").unwrap();
        assert_eq!(read_locked(&path).unwrap().as_deref(), Some("{\"a\":2}"));
        let leftovers: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp-") || n.ends_with(".lock"))
            .collect();
        assert!(leftovers.is_empty(), "leftovers: {leftovers:?}");
        assert_eq!(read_locked(&temp_path("missing.json")).unwrap(), None);
    }

    #[test]
    fn lock_serializes_and_stale_lock_is_broken() {
        let path = temp_path("locked.json");
        let guard = FileLock::acquire(&path).unwrap();
        // A second acquirer in another thread must wait, then win
        // after release — never both at once.
        let path2 = path.clone();
        let waiter = std::thread::spawn(move || {
            let _g = FileLock::acquire(&path2).unwrap();
            atomic_write_locked(&path2, b"waiter").unwrap();
        });
        std::thread::sleep(Duration::from_millis(50));
        atomic_write_locked(&path, b"holder").unwrap();
        drop(guard);
        waiter.join().unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "waiter");

        // Abandoned lock (mtime far in the past) is broken, not a wedge.
        let lock = lock_path(&path);
        std::fs::write(&lock, "crashed-holder").unwrap();
        let old = std::time::SystemTime::now() - Duration::from_millis((STALE_LOCK_MS + 5_000) as u64);
        // filetime is not a dependency; use a shell-free mtime poke
        // via reopening with the std API available on unix only.
        #[cfg(unix)]
        {
            let times = [libc_timeval(old), libc_timeval(old)];
            let c_path = std::ffi::CString::new(lock.as_os_str().as_encoded_bytes()).unwrap();
            unsafe { utimes(c_path.as_ptr(), times.as_ptr()) };
            let _g = FileLock::acquire(&path).unwrap();
        }
        #[cfg(not(unix))]
        {
            let _ = old;
            std::fs::remove_file(&lock).unwrap();
        }
    }

    #[cfg(unix)]
    #[repr(C)]
    struct Timeval {
        tv_sec: i64,
        tv_usec: i64,
    }
    #[cfg(unix)]
    extern "C" {
        fn utimes(path: *const std::ffi::c_char, times: *const Timeval) -> i32;
    }
    #[cfg(unix)]
    fn libc_timeval(t: std::time::SystemTime) -> Timeval {
        let secs = t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        Timeval { tv_sec: secs as i64, tv_usec: 0 }
    }

    #[test]
    fn read_is_capped_and_fails_closed() {
        let path = temp_path("oversize.json");
        std::fs::write(&path, "x".repeat(1024)).unwrap();
        // Over the cap: an error, never a truncated/partial read.
        assert!(read_unlocked_capped(&path, 512).is_err());
        assert_eq!(
            read_unlocked_capped(&path, 1024).unwrap().map(|s| s.len()),
            Some(1024)
        );
        // The public read carries the crate-wide cap.
        assert!(MAX_PERSIST_BYTES >= (64 << 20));
        assert_eq!(read_locked(&path).unwrap().map(|s| s.len()), Some(1024));
        // Missing file is still Ok(None), cap or not.
        assert_eq!(read_unlocked_capped(&temp_path("missing2.json"), 1).unwrap(), None);
    }

    #[test]
    fn concurrent_writers_never_tear_the_file() {
        let path = temp_path("race.json");
        let mut handles = Vec::new();
        for i in 0..8 {
            let p = path.clone();
            handles.push(std::thread::spawn(move || {
                for round in 0..20 {
                    atomic_write(&p, format!("{{\"writer\":{i},\"round\":{round}}}").as_bytes())
                        .unwrap();
                }
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
        let raw = std::fs::read_to_string(&path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(value["writer"].as_u64().unwrap() < 8, "{raw}");
    }
}
