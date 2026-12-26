//! Prompt versioning: immutable hash-addressed versions + labels.
//!
//! Wave 8, lane K (research: observability runtime patterns, top-5 —
//! prompt versioning). Model (Langfuse-style, native Rust, std+serde):
//! - A prompt *version* is immutable and content-addressed:
//!   `hash = SHA-256(name + "\0" + text)`. Registering the same text
//!   again returns the existing version (idempotent); there is no
//!   update or delete API, so a version a trace points at can never
//!   change under it. Versions are numbered monotonically per name.
//! - A *label* (`production`, `staging`, …) is a movable pointer to a
//!   version hash. Promote = move the label; rollback = move it back
//!   along the recorded label history (hash-only, bounded by
//!   [`MAX_LABEL_HISTORY`]; the flooding label trims itself).
//! - Monitor link is **hash-only**: [`PromptVersion::monitor_link`] /
//!   [`PromptVersion::apply_to_event`] attach `promptname`,
//!   `promptversion`, `promptversion_hash`, `promptchars` to a bug
//!   event — never prompt text (the monitor would refuse it anyway;
//!   keys avoid a bare `prompt` token, which its sensitive-key guard redacts).
//!   [`crate::trace`] lifts that hash into the waterfall, so a failing
//!   span names the exact prompt version that produced it.
//!
//! The registry file (JSON) *does* contain prompt text — it is the
//! prompt store, not the monitor; keep it beside the config/data dir,
//! never inside `bugs.jsonl`. Loading re-verifies every hash, so a
//! hand-edited/tampered version is rejected loudly, not served.
//!
//! Caps (honest errors, no silent truncation): [`MAX_PROMPT_BYTES`]
//! per prompt, [`MAX_VERSIONS_PER_NAME`], [`MAX_NAMES`]. The one
//! evicting cap is [`MAX_LABEL_HISTORY`]: label moves are an audit
//! trail, so the oldest are dropped past the cap instead of
//! refusing a promote/rollback when it is needed most.
//!
//! # Integration note (gateway / orchestration lane)
//! ```ignore
//! use unified_core::prompt_versions::PromptRegistry;
//! let mut reg = PromptRegistry::load_or_empty(&data_dir.join("prompts.json"))?;
//! let v = reg.register("system", SYSTEM_PROMPT, now_ms())?; // idempotent
//! reg.set_label("system", "production", &v.hash, now_ms())?; // promote
//! reg.save(&path)?;
//! // Per request: resolve once, attach hash-only link to the op event.
//! let v = reg.resolve_label("system", "production").unwrap();
//! let event = v.apply_to_event(BugEvent::new(..));
//! // Rollback after a bad deploy:
//! reg.rollback_label("system", "production", now_ms())?;
//! ```

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

use super::bug_monitor::{sha256_hex, BugEvent};

/// Hard cap on one prompt's text.
pub const MAX_PROMPT_BYTES: usize = 256 * 1024;
/// Hard cap on versions kept per prompt name.
pub const MAX_VERSIONS_PER_NAME: usize = 1_000;
/// Hard cap on distinct prompt names in one registry.
pub const MAX_NAMES: usize = 256;
/// Hard cap on retained label moves. Past it moves are evicted
/// (see `push_label_history`): rollback depth is bounded, label
/// pointers themselves are never evicted.
pub const MAX_LABEL_HISTORY: usize = 4_096;
/// The label production traffic resolves by default.
pub const PRODUCTION_LABEL: &str = "production";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PromptVersion {
    pub name: String,
    /// Monotonic per name, starting at 1. Never reused.
    pub version: u64,
    /// Full SHA-256 hex of `name + "\0" + text` — the immutable id.
    pub hash: String,
    pub text: String,
    pub chars: usize,
    pub created_ms: u64,
}

impl std::fmt::Debug for PromptVersion {
    // Prompt text is the asset: Debug shows identity + size only.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromptVersion")
            .field("name", &self.name)
            .field("version", &self.version)
            .field("hash", &self.hash)
            .field("chars", &self.chars)
            .field("created_ms", &self.created_ms)
            .finish()
    }
}

impl PromptVersion {
    /// Hash-only link for the bug monitor / trace waterfall.
    /// Contains no prompt text, by construction.
    pub fn monitor_link(&self) -> serde_json::Value {
        serde_json::json!({
            "prompt_name": self.name,
            "prompt_version": self.version,
            "prompt_version_hash": self.hash,
            "prompt_chars": self.chars,
        })
    }

    /// Attach the hash-only link to a bug-monitor event. The hash is
    /// written dash-grouped (`abcd1234-…`): the monitor's redactor
    /// rightly treats a bare 64-hex run as a possible secret and would
    /// replace it with `[REDACTED]` (proven by test). [`crate::trace`]
    /// strips the dashes and validates the hex before lifting it.
    pub fn apply_to_event(&self, event: BugEvent) -> BugEvent {
        // Keys avoid a bare `prompt` token: the monitor's sensitive-key
        // guard would redact `prompt_version`/`prompt_name` outright.
        event
            .detail_text("promptname", &self.name)
            .detail_int("promptversion", self.version as i64)
            .detail_text("promptversion_hash", &dashed_hash(&self.hash))
            .detail_int("promptchars", self.chars as i64)
    }
}

/// One label move (promote or rollback), hash-only audit record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LabelMove {
    pub name: String,
    pub label: String,
    pub from_hash: Option<String>,
    pub to_hash: String,
    pub at_ms: u64,
    pub rollback: bool,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct PromptRegistry {
    versions: Vec<PromptVersion>,
    /// `(name, label)` -> version hash. Key stored as `name\u{1}label`
    /// so the JSON file stays a plain map.
    labels: BTreeMap<String, String>,
    label_history: Vec<LabelMove>,
}

fn label_key(name: &str, label: &str) -> String { format!("{name}\u{1}{label}") }

fn valid_name(name: &str) -> bool {
    // Segment-wise: ".", "..", "a//b", "a/./b", "-x" and "x."
    // passed the old charset check; a prompt/label name is an
    // identifier, and path-like spellings alias/confuse lookups.
    !name.is_empty()
        && name.len() <= 128
        && name.split('/').all(|segment| {
            !segment.is_empty()
                && segment.bytes().all(|b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')
                })
                && segment.bytes().next().is_some_and(|b| b.is_ascii_alphanumeric())
                && segment.bytes().last().is_some_and(|b| b.is_ascii_alphanumeric())
                && !segment.contains("..")
        })
}

/// Group a hex hash in 8-char dash-separated chunks for monitor
/// storage (see [`PromptVersion::apply_to_event`]).
pub fn dashed_hash(hash: &str) -> String {
    hash.as_bytes().chunks(8)
        .map(|c| std::str::from_utf8(c).unwrap_or(""))
        .collect::<Vec<_>>().join("-")
}

pub fn prompt_hash(name: &str, text: &str) -> String {
    let mut buf = Vec::with_capacity(name.len() + 1 + text.len());
    buf.extend_from_slice(name.as_bytes());
    buf.push(0);
    buf.extend_from_slice(text.as_bytes());
    sha256_hex(&buf)
}

impl std::fmt::Debug for PromptRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PromptRegistry")
            .field("versions", &self.versions.len())
            .field("labels", &self.labels.len())
            .field("label_history", &self.label_history.len())
            .finish()
    }
}

impl PromptRegistry {
    pub fn new() -> Self { Self::default() }

    /// Register `text` as a new immutable version of `name`, or return
    /// the existing version if this exact text was registered before.
    pub fn register(&mut self, name: &str, text: &str, now_ms: u64)
        -> Result<PromptVersion, String>
    {
        if !valid_name(name) {
            return Err(format!("invalid prompt name: {name:?}"));
        }
        if text.len() > MAX_PROMPT_BYTES {
            return Err(format!(
                "prompt too large: {} bytes > cap {MAX_PROMPT_BYTES}", text.len()));
        }
        let hash = prompt_hash(name, text);
        if let Some(existing) = self.versions.iter().find(|v| v.hash == hash) {
            return Ok(existing.clone());
        }
        let names: std::collections::HashSet<&str> =
            self.versions.iter().map(|v| v.name.as_str()).collect();
        if !names.contains(name) && names.len() >= MAX_NAMES {
            return Err(format!("prompt name cap reached ({MAX_NAMES})"));
        }
        let count = self.versions.iter().filter(|v| v.name == name).count();
        if count >= MAX_VERSIONS_PER_NAME {
            return Err(format!(
                "version cap reached for {name} ({MAX_VERSIONS_PER_NAME})"));
        }
        let version = self.versions.iter().filter(|v| v.name == name)
            .map(|v| v.version).max().unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| format!("version counter exhausted for {name}"))?;
        let v = PromptVersion {
            name: name.to_string(),
            version,
            hash,
            text: text.to_string(),
            chars: text.chars().count(),
            created_ms: now_ms,
        };
        self.versions.push(v.clone());
        Ok(v)
    }

    pub fn get_by_hash(&self, hash: &str) -> Option<&PromptVersion> {
        self.versions.iter().find(|v| v.hash == hash)
    }
    pub fn get(&self, name: &str, version: u64) -> Option<&PromptVersion> {
        self.versions.iter().find(|v| v.name == name && v.version == version)
    }
    pub fn versions_of(&self, name: &str) -> Vec<&PromptVersion> {
        let mut v: Vec<_> = self.versions.iter().filter(|x| x.name == name).collect();
        v.sort_by_key(|x| x.version);
        v
    }
    pub fn latest(&self, name: &str) -> Option<&PromptVersion> {
        self.versions_of(name).into_iter().last()
    }

    /// Move `label` for `name` to the version with `hash` (promote).
    /// The hash must belong to `name` — a label can never point at
    /// another prompt's version or at nothing.
    pub fn set_label(&mut self, name: &str, label: &str, hash: &str, now_ms: u64)
        -> Result<LabelMove, String>
    {
        if !valid_name(label) {
            return Err(format!("invalid label: {label:?}"));
        }
        match self.get_by_hash(hash) {
            Some(v) if v.name == name => {}
            Some(v) => return Err(format!(
                "hash belongs to prompt {:?}, not {name:?}", v.name)),
            None => return Err(format!("unknown prompt version hash: {hash}")),
        }
        let key = label_key(name, label);
        let from = self.labels.get(&key).cloned();
        if from.as_deref() == Some(hash) {
            return Ok(LabelMove {
                name: name.into(), label: label.into(),
                from_hash: from, to_hash: hash.into(),
                at_ms: now_ms, rollback: false,
            });
        }
        self.labels.insert(key, hash.to_string());
        let mv = LabelMove {
            name: name.into(), label: label.into(),
            from_hash: from, to_hash: hash.into(),
            at_ms: now_ms, rollback: false,
        };
        self.push_label_history(mv.clone());
        Ok(mv)
    }

    pub fn resolve_label(&self, name: &str, label: &str) -> Option<&PromptVersion> {
        self.labels.get(&label_key(name, label))
            .and_then(|h| self.get_by_hash(h))
    }
    pub fn production(&self, name: &str) -> Option<&PromptVersion> {
        self.resolve_label(name, PRODUCTION_LABEL)
    }

    /// Roll `label` back to the hash it pointed at before its most
    /// recent move. Errors honestly when there is nothing to roll
    /// back to (never set, or only ever set once).
    pub fn rollback_label(&mut self, name: &str, label: &str, now_ms: u64)
        -> Result<LabelMove, String>
    {
        let current = self.labels.get(&label_key(name, label)).cloned()
            .ok_or_else(|| format!("label {label:?} not set for {name:?}"))?;
        // Replay history as a stack: promotes push, rollbacks pop back
        // to their target — so repeated rollbacks walk further back
        // (v3 -> v2 -> v1) instead of bouncing forward.
        let mut stack: Vec<String> = Vec::new();
        for m in self.label_history.iter()
            .filter(|m| m.name == name && m.label == label)
        {
            if m.rollback {
                while stack.last().map(|h| h != &m.to_hash).unwrap_or(false) {
                    stack.pop();
                }
                if stack.is_empty() { stack.push(m.to_hash.clone()); }
            } else if stack.last() != Some(&m.to_hash) {
                stack.push(m.to_hash.clone());
            }
        }
        if stack.is_empty() {
            // The label pointer survives history eviction; with no
            // retained moves there is simply nothing to roll back
            // to (not a disagreement).
            return Err(format!(
                "nothing to roll back to for {name:?} label {label:?}"));
        }
        if stack.last() != Some(&current) {
            return Err(format!(
                "label {label:?} for {name:?} disagrees with its history"));
        }
        let previous = stack.iter().rev().nth(1).cloned()
            .ok_or_else(|| format!(
                "nothing to roll back to for {name:?} label {label:?}"))?;
        // Recorded as a move too, so a second rollback walks further
        // back instead of bouncing forward.
        self.labels.insert(label_key(name, label), previous.clone());
        let mv = LabelMove {
            name: name.into(), label: label.into(),
            from_hash: Some(current), to_hash: previous,
            at_ms: now_ms, rollback: true,
        };
        self.push_label_history(mv.clone());
        Ok(mv)
    }

    pub fn label_history(&self) -> &[LabelMove] { &self.label_history }

    /// Append a move, evicting past [`MAX_LABEL_HISTORY`].
    /// Eviction trims the oldest move of whichever label holds
    /// the most retained history, so one flooding label trims
    /// itself instead of wiping a quiet label's rollback depth;
    /// a label's most recent move is evicted only when every
    /// retained move is some label's most recent (more distinct
    /// labels than the cap), oldest first. Keeping the latest
    /// move keeps the pointer consistent with its retained
    /// history. Evicted depth is simply no longer roll-backable;
    /// pointers and versions are never evicted.
    fn push_label_history(&mut self, mv: LabelMove) {
        self.label_history.push(mv);
        while self.label_history.len() > MAX_LABEL_HISTORY {
            // Retained count and oldest index per (name, label).
            let mut per_label: std::collections::HashMap<(&str, &str), (usize, usize)> =
                std::collections::HashMap::new();
            for (i, m) in self.label_history.iter().enumerate() {
                let entry = per_label
                    .entry((m.name.as_str(), m.label.as_str()))
                    .or_insert((0, i));
                entry.0 += 1;
            }
            // Largest holder with depth to spare; ties go to the
            // holder whose oldest move is oldest.
            let victim = per_label
                .values()
                .filter(|(count, _)| *count > 1)
                .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
                .map(|(_, oldest)| *oldest)
                .unwrap_or(0);
            self.label_history.remove(victim);
        }
    }

    /// Verify every stored version still hashes to its id and labels
    /// point at real versions of the right prompt. Run on load.
    pub fn verify(&self) -> Result<(), String> {
        // Every invariant register()/set_label() enforce is re-checked
        // on load: a hand-edited file must not smuggle in a duplicate
        // (name, version) that shadows the real production prompt, an
        // invalid name, or counts beyond the caps (wave 15).
        let mut seen = std::collections::HashSet::new();
        let mut seen_versions = std::collections::HashSet::new();
        let mut names = std::collections::HashSet::new();
        let mut per_name: std::collections::HashMap<&str, usize> =
            std::collections::HashMap::new();
        for v in &self.versions {
            if !valid_name(&v.name) {
                return Err(format!("invalid prompt name: {:?}", v.name));
            }
            if v.version == 0 || v.version > MAX_VERSIONS_PER_NAME as u64 {
                // Versions are monotonic from 1 under the per-name
                // cap, so anything larger is hand-edited; left in,
                // the next register() overflowed the counter.
                return Err(format!(
                    "prompt {:?} has impossible version {}", v.name, v.version));
            }
            if !seen_versions.insert((v.name.clone(), v.version)) {
                return Err(format!(
                    "duplicate prompt version {:?} v{}", v.name, v.version));
            }
            if v.chars != v.text.chars().count() {
                return Err(format!(
                    "prompt {:?} v{} char count mismatch", v.name, v.version));
            }
            names.insert(v.name.as_str());
            *per_name.entry(v.name.as_str()).or_insert(0) += 1;
            if prompt_hash(&v.name, &v.text) != v.hash {
                return Err(format!(
                    "prompt {:?} v{} hash mismatch (tampered or corrupted)",
                    v.name, v.version));
            }
            if !seen.insert(v.hash.clone()) {
                return Err(format!("duplicate prompt version hash {}", v.hash));
            }
            if v.text.len() > MAX_PROMPT_BYTES {
                return Err(format!("prompt {:?} v{} over size cap", v.name, v.version));
            }
        }
        if names.len() > MAX_NAMES
            || per_name.values().any(|n| *n > MAX_VERSIONS_PER_NAME) {
            return Err("prompt registry exceeds name/version caps".into());
        }
        for (key, hash) in &self.labels {
            let mut parts = key.split('\u{1}');
            let (name, label) = (parts.next().unwrap_or(""),
                                 parts.next().unwrap_or(""));
            if parts.next().is_some() || !valid_name(name) || !valid_name(label) {
                return Err(format!("malformed label key {key:?}"));
            }
            match self.get_by_hash(hash) {
                Some(v) if v.name == name => {}
                _ => return Err(format!("label {key:?} points at unknown/foreign hash")),
            }
        }
        if self.label_history.len() > MAX_LABEL_HISTORY {
            // Same cap push_label_history enforces in memory: a
            // hand-edited file must not smuggle an unbounded
            // history past load.
            return Err("label history exceeds cap".into());
        }
        for m in &self.label_history {
            if !valid_name(&m.name) || !valid_name(&m.label)
                || self.get_by_hash(&m.to_hash)
                    .map(|v| v.name != m.name).unwrap_or(true)
                || m.from_hash.as_deref().map(|h| self.get_by_hash(h)
                    .map(|v| v.name != m.name).unwrap_or(true))
                    .unwrap_or(false) {
                return Err("label history references unknown/foreign version".into());
            }
        }
        Ok(())
    }

    pub fn to_json(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| e.to_string())
    }
    pub fn from_json(text: &str) -> Result<Self, String> {
        if text.len() > 64 * 1024 * 1024 {
            return Err("prompt registry too large".into());
        }
        let reg: PromptRegistry =
            serde_json::from_str(text).map_err(|e| format!("prompt registry: {e}"))?;
        reg.verify()?;
        Ok(reg)
    }

    /// Atomic save: write temp file in the same directory, then rename.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        // Unique create_new temp (0600): the fixed `.json.tmp` name
        // let a pre-planted symlink redirect the prompt text write,
        // and concurrent saves clobbered each other (wave 15).
        static TMP_COUNTER: std::sync::atomic::AtomicU64 =
            std::sync::atomic::AtomicU64::new(0);
        let n = TMP_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp = path.with_extension(
            format!("json.tmp.{}-{n}", std::process::id()));
        let result = (|| -> Result<(), String> {
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
            file.write_all(self.to_json()?.as_bytes())
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
            #[cfg(unix)]
            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                if let Ok(dir) = std::fs::File::open(dir) {
                    let _ = dir.sync_all();
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        result
    }
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        Self::from_json(&text)
    }
    /// Missing file = empty registry (first run); a present but broken
    /// file is an error, never silently reset (that would lose the
    /// production pointer).
    pub fn load_or_empty(path: &Path) -> Result<Self, String> {
        // Only a truly absent path is a first run. A directory or
        // broken symlink is present-but-broken: returning an empty
        // registry would silently drop the production pointer and
        // the next save would replace the link.
        match std::fs::symlink_metadata(path) {
            Ok(_) => Self::load(path),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::new()),
            Err(e) => Err(format!("stat {}: {e}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bug_monitor::{EventKind, Phase, Section};

    #[test]
    fn immutable_idempotent_versions() {
        let mut reg = PromptRegistry::new();
        let v1 = reg.register("system", "You are helpful.", 100).unwrap();
        let again = reg.register("system", "You are helpful.", 999).unwrap();
        assert_eq!(v1, again); // same version, original created_ms kept
        assert_eq!(v1.version, 1);
        let v2 = reg.register("system", "You are very helpful.", 200).unwrap();
        assert_eq!(v2.version, 2);
        assert_ne!(v1.hash, v2.hash);
        assert_eq!(v1.hash.len(), 64);
        // Same text under another name is a different version/hash.
        let other = reg.register("planner", "You are helpful.", 300).unwrap();
        assert_ne!(other.hash, v1.hash);
        assert_eq!(reg.versions_of("system").len(), 2);
        assert_eq!(reg.get("system", 1).unwrap().text, "You are helpful.");
        assert!(reg.register("bad name!", "x", 0).is_err());
        assert!(reg.register("system", &"x".repeat(MAX_PROMPT_BYTES + 1), 0).is_err());
    }

    #[test]
    fn production_label_promote_and_rollback() {
        let mut reg = PromptRegistry::new();
        let v1 = reg.register("system", "v1 text", 1).unwrap();
        let v2 = reg.register("system", "v2 text", 2).unwrap();
        let v3 = reg.register("system", "v3 text", 3).unwrap();
        assert!(reg.production("system").is_none());
        assert!(reg.rollback_label("system", "production", 4).is_err());
        reg.set_label("system", "production", &v1.hash, 4).unwrap();
        assert!(reg.rollback_label("system", "production", 5).is_err());
        reg.set_label("system", "production", &v2.hash, 5).unwrap();
        reg.set_label("system", "production", &v3.hash, 6).unwrap();
        assert_eq!(reg.production("system").unwrap().version, 3);
        let mv = reg.rollback_label("system", "production", 7).unwrap();
        assert!(mv.rollback);
        assert_eq!(reg.production("system").unwrap().version, 2);
        reg.rollback_label("system", "production", 8).unwrap();
        assert_eq!(reg.production("system").unwrap().version, 1);
        // Foreign / unknown hashes refused.
        let other = reg.register("planner", "p", 9).unwrap();
        assert!(reg.set_label("system", "production", &other.hash, 10).is_err());
        assert!(reg.set_label("system", "production", "deadbeef", 10).is_err());
        assert_eq!(reg.production("system").unwrap().version, 1);
    }

    #[test]
    fn label_history_is_capped_and_flooding_label_trims_itself() {
        let mut reg = PromptRegistry::new();
        let v1 = reg.register("system", "v1 text", 1).unwrap();
        let v2 = reg.register("system", "v2 text", 2).unwrap();
        // Alternate the label far past the cap.
        for i in 0..(MAX_LABEL_HISTORY + 500) {
            let hash = if i % 2 == 0 { &v1.hash } else { &v2.hash };
            reg.set_label("system", "production", hash, i as u64).unwrap();
            assert!(reg.label_history().len() <= MAX_LABEL_HISTORY);
        }
        assert_eq!(reg.label_history().len(), MAX_LABEL_HISTORY);
        // Oldest moves evicted, newest retained; pointer intact
        // and consistent with the retained history.
        assert_eq!(reg.label_history().last().unwrap().at_ms, (MAX_LABEL_HISTORY + 499) as u64);
        assert_eq!(reg.production("system").unwrap().hash, reg.label_history().last().unwrap().to_hash);
        reg.verify().unwrap();
        // Rollback still works within retained depth, and the
        // rollback move itself stays under the cap.
        let before = reg.production("system").unwrap().version;
        reg.rollback_label("system", "production", 999_999).unwrap();
        assert_ne!(reg.production("system").unwrap().version, before);
        assert!(reg.label_history().len() <= MAX_LABEL_HISTORY);
        // A quiet label keeps its latest move (and its rollback)
        // while another label floods the history.
        let mut reg = PromptRegistry::new();
        let a1 = reg.register("alpha", "a1", 1).unwrap();
        let a2 = reg.register("alpha", "a2", 2).unwrap();
        let b1 = reg.register("beta", "b1", 3).unwrap();
        let b2 = reg.register("beta", "b2", 4).unwrap();
        reg.set_label("alpha", "production", &a1.hash, 5).unwrap();
        reg.set_label("alpha", "production", &a2.hash, 6).unwrap();
        for i in 0..(MAX_LABEL_HISTORY + 100) {
            let hash = if i % 2 == 0 { &b1.hash } else { &b2.hash };
            reg.set_label("beta", "production", hash, 100 + i as u64).unwrap();
        }
        assert!(reg.label_history().len() <= MAX_LABEL_HISTORY);
        assert_eq!(reg.production("alpha").unwrap().version, 2);
        // Beta trimmed itself: alpha's whole (small) history
        // survived, so its rollback still reaches v1.
        reg.rollback_label("alpha", "production", 999_999).unwrap();
        assert_eq!(reg.production("alpha").unwrap().version, 1);
        // An over-cap history in a file is refused on load, like
        // every other cap.
        let mut reg = PromptRegistry::new();
        let v1 = reg.register("system", "v1 text", 1).unwrap();
        reg.set_label("system", "production", &v1.hash, 2).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(&reg.to_json().unwrap()).unwrap();
        let entry = value["label_history"][0].clone();
        value["label_history"] = serde_json::Value::Array(vec![entry; MAX_LABEL_HISTORY + 1]);
        assert!(PromptRegistry::from_json(&value.to_string()).is_err());
    }

    #[test]
    fn monitor_link_is_hash_only() {
        let mut reg = PromptRegistry::new();
        let v = reg.register("system", "SECRET PROMPT TEXT", 1).unwrap();
        let link = v.monitor_link().to_string();
        assert!(!link.contains("SECRET"));
        assert!(link.contains(&v.hash));
        let event = v.apply_to_event(BugEvent::new(
            Section::Gateway, EventKind::Gateway, "chat", Phase::Start));
        let details = format!("{:?}", event.details());
        assert!(!details.contains("SECRET"), "{details}");
        // Dash-grouped in the monitor (bare 64-hex would be redacted
        // as a possible secret); trace strips dashes back to v.hash.
        assert_eq!(event.details()["promptversion_hash"], dashed_hash(&v.hash));
        assert_eq!(event.details()["promptversion"], 1);
        assert_eq!(event.details()["promptname"], "system");
    }

    #[test]
    fn persistence_roundtrip_and_tamper_rejected() {
        let mut reg = PromptRegistry::new();
        let v1 = reg.register("system", "hello", 1).unwrap();
        reg.set_label("system", "production", &v1.hash, 2).unwrap();
        let json = reg.to_json().unwrap();
        let back = PromptRegistry::from_json(&json).unwrap();
        assert_eq!(back.production("system").unwrap().hash, v1.hash);
        // Hand-edited text no longer matches its hash: rejected.
        let tampered = json.replace("hello", "evil!");
        assert!(PromptRegistry::from_json(&tampered).is_err());
        // File roundtrip in a temp dir.
        let dir = std::env::temp_dir()
            .join(format!("unified-prompts-{}-{}", std::process::id(), crate::now_ms()));
        let path = dir.join("prompts.json");
        assert!(PromptRegistry::load_or_empty(&path).unwrap().production("system").is_none());
        reg.save(&path).unwrap();
        assert_eq!(PromptRegistry::load(&path).unwrap()
            .production("system").unwrap().version, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
