use std::fmt;
use std::path::PathBuf;

pub type Result<T> = std::result::Result<T, CodeError>;

#[derive(Debug)]
pub enum CodeError {
    Io { path: PathBuf, msg: String },
    InvalidInput(String),
    /// Patch context did not match the file on disk.
    ContextMismatch { path: String, hunk: usize, detail: String },
    /// Search/replace anchor found 0 or >1 times.
    AnchorCount { path: String, count: usize },
    /// Path escapes the repository root (.., absolute, symlink target).
    PathEscape(String),
    Timeout { secs: u64 },
}

impl fmt::Display for CodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CodeError::Io { path, msg } => write!(f, "io {}: {msg}", path.display()),
            CodeError::InvalidInput(m) => write!(f, "invalid input: {m}"),
            CodeError::ContextMismatch { path, hunk, detail } => {
                write!(f, "patch context mismatch in {path} hunk {hunk}: {detail}")
            }
            CodeError::AnchorCount { path, count } => {
                write!(f, "search anchor in {path} matched {count} times (need exactly 1)")
            }
            CodeError::PathEscape(p) => write!(f, "path escapes repo root: {p}"),
            CodeError::Timeout { secs } => write!(f, "timed out after {secs}s"),
        }
    }
}
impl std::error::Error for CodeError {}

pub(crate) fn io(path: &std::path::Path, e: std::io::Error) -> CodeError {
    CodeError::Io { path: path.to_path_buf(), msg: e.to_string() }
}
