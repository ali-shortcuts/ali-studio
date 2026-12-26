//! Citation ledger: every fetched source gets a stable numbered entry with
//! canonical URL, title, access timestamp (caller-supplied, so the crate
//! stays clock-free/deterministic), content hash and snippet. Re-adding the
//! same canonical URL with identical content returns the existing entry;
//! changed content at the same URL is recorded as a new revision so a
//! report can prove exactly what was seen.
use serde::{Deserialize, Serialize};
use crate::dedupe::{content_hash, simhash};
use crate::urlnorm::canonicalize;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Citation {
    /// 1-based stable number used as `[n]` in reports.
    pub id: usize,
    pub url: String,
    pub title: Option<String>,
    pub author: Option<String>,
    pub published: Option<String>,
    /// Caller-supplied access time, e.g. RFC 3339.
    pub accessed_at: String,
    pub content_hash: String,
    pub simhash: u64,
    pub word_count: usize,
    pub snippet: String,
    /// >1 when the same URL was re-fetched with different content.
    pub revision: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CitationLedger {
    pub entries: Vec<Citation>,
}

fn make_snippet(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max_chars { return flat; }
    let cut: String = flat.chars().take(max_chars).collect();
    match cut.rfind(' ') {
        Some(i) => format!("{}\u{2026}", &cut[..i]),
        None => format!("{}\u{2026}", cut),
    }
}

impl CitationLedger {
    pub fn new() -> Self { Self::default() }

    /// Record a source. Returns the citation id (existing id when the same
    /// canonical URL + identical content was already recorded).
    pub fn record(&mut self, url: &str, title: Option<&str>, author: Option<&str>,
                  published: Option<&str>, accessed_at: &str, text: &str) -> Option<usize> {
        let canonical = canonicalize(url)?;
        let hash = content_hash(text);
        if let Some(existing) = self.entries.iter()
            .find(|e| e.url == canonical && e.content_hash == hash)
        {
            return Some(existing.id);
        }
        let revision = self.entries.iter().filter(|e| e.url == canonical).count() + 1;
        // Next id after the largest existing one, not `len() + 1`: a
        // ledger loaded from JSON may have gaps ([1, 3]), and reusing
        // an id would make `get` return the older entry.
        let id = match self.entries.iter().map(|e| e.id).max() {
            Some(max) => max.checked_add(1)?,
            None => 1,
        };
        self.entries.push(Citation {
            id,
            url: canonical,
            title: title.map(|s| s.to_string()),
            author: author.map(|s| s.to_string()),
            published: published.map(|s| s.to_string()),
            accessed_at: accessed_at.to_string(),
            content_hash: hash,
            simhash: simhash(text),
            word_count: text.split_whitespace().count(),
            snippet: make_snippet(text, 280),
            revision,
        });
        Some(id)
    }

    pub fn get(&self, id: usize) -> Option<&Citation> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// True when `text` still hashes to what was recorded for `id`
    /// (tamper/change check for quoted sources).
    pub fn verify(&self, id: usize, text: &str) -> bool {
        self.get(id).map(|e| e.content_hash == content_hash(text)).unwrap_or(false)
    }

    /// Markdown bibliography: `[1] Title — url (accessed …, sha256:…)`.
    pub fn bibliography_markdown(&self) -> String {
        // Title/url/accessed/hash are page- or file-controlled data:
        // a newline in any of them forged extra bibliography lines
        // (a fake `[2] …` source), and `[text](url)` / `<url>` in a
        // title rendered as a live link. Flatten to one line and
        // escape Markdown/HTML metacharacters.
        fn flat_md(s: &str) -> String {
            let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
            let mut out = String::with_capacity(flat.len());
            for c in flat.chars() {
                if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '#'
                               | '<' | '>' | '|' | '(' | ')') {
                    out.push('\\');
                }
                out.push(c);
            }
            out
        }
        let mut out = String::from("## Sources\n\n");
        for e in &self.entries {
            let title = flat_md(e.title.as_deref().unwrap_or("(untitled)"));
            let rev = if e.revision > 1 { format!(", revision {}", e.revision) } else { String::new() };
            // A ledger loaded via `from_json` can carry a short or
            // non-ASCII hash; `[..12]` panicked on it. Take chars.
            let hash_prefix: String = e.content_hash.chars().take(12).collect();
            out.push_str(&format!(
                "[{}] {} — {} (accessed {}{}, sha256:{}…)\n",
                e.id, title, flat_md(&e.url), flat_md(&e.accessed_at),
                rev, flat_md(&hash_prefix)));
        }
        out
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    pub fn from_json(s: &str) -> Option<Self> {
        let ledger: Self = serde_json::from_str(s).ok()?;
        // Refuse a corrupt/hand-edited ledger instead of letting
        // duplicate or zero ids make `get` return the wrong entry,
        // or a non-canonical URL break revision identity.
        let mut ids = std::collections::HashSet::new();
        for e in &ledger.entries {
            if e.id == 0 || e.revision == 0 || !ids.insert(e.id) {
                return None;
            }
            if canonicalize(&e.url).as_deref() != Some(e.url.as_str()) {
                return None;
            }
        }
        Some(ledger)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ledger_dedupes_and_revisions() {
        let mut ledger = CitationLedger::new();
        let a = ledger.record("https://ex.com/a?utm_source=x", Some("A"), None, None,
                              "2026-12-25T00:00:00Z", "hello world from page a").unwrap();
        let again = ledger.record("https://ex.com/a", Some("A"), None, None,
                                  "2026-12-25T01:00:00Z", "hello world from page a").unwrap();
        assert_eq!(a, again);
        assert_eq!(ledger.entries.len(), 1);
        let changed = ledger.record("https://ex.com/a", Some("A"), None, None,
                                    "2026-12-26T00:00:00Z", "completely new content here").unwrap();
        assert_ne!(changed, a);
        assert_eq!(ledger.get(changed).unwrap().revision, 2);
        assert!(ledger.verify(a, "hello world from page a"));
        assert!(!ledger.verify(a, "tampered"));
        let bib = ledger.bibliography_markdown();
        assert!(bib.contains("[1] A — https://ex.com/a"), "{}", bib);
        assert!(bib.contains("revision 2"), "{}", bib);
        let round = CitationLedger::from_json(&ledger.to_json()).unwrap();
        assert_eq!(round.entries.len(), 2);
    }
    #[test]
    fn bibliography_survives_short_or_non_ascii_hash_from_json() {
        // Regression: a hand-edited/corrupt ledger hash shorter than
        // 12 bytes (or multibyte) panicked `[..12]` in the biblio.
        let ledger = CitationLedger::from_json(
            r#"{"entries":[{"id":1,"url":"https://ex.com/a","title":"A",
            "author":null,"published":null,"accessed_at":"t",
            "content_hash":"خخ","simhash":0,"word_count":1,
            "snippet":"s","revision":1}]}"#).unwrap();
        let bib = ledger.bibliography_markdown();
        assert!(bib.contains("sha256:خخ…"), "{}", bib);
    }
    #[test]
    fn record_after_loaded_ledger_does_not_reuse_id() {
        // Regression: the next id was `entries.len() + 1`, so a ledger
        // loaded from JSON whose ids are not 1..=len (e.g. [1, 3] after
        // an entry was removed) handed the next citation an id that
        // already existed; `get` then returned the older entry.
        let mut ledger = CitationLedger::new();
        ledger.record("https://ex.com/a", Some("A"), None, None, "t", "alpha text");
        ledger.record("https://ex.com/b", Some("B"), None, None, "t", "beta text");
        ledger.entries[1].id = 3; // as loaded from a saved ledger
        let id = ledger.record("https://ex.com/c", Some("C"), None, None, "t", "gamma text")
            .unwrap();
        assert_eq!(id, 4);
        assert_eq!(ledger.get(id).unwrap().url, "https://ex.com/c");
        let mut ids: Vec<usize> = ledger.entries.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ledger.entries.len());
    }
    #[test]
    fn bibliography_title_cannot_forge_entries_or_links() {
        // Regression: a page title with a newline forged a second
        // bibliography line, and `[text](url)` rendered as a link.
        let mut ledger = CitationLedger::new();
        ledger.record("https://ex.com/a",
                      Some("Real\n[2] Forged — https://evil.example [click](https://evil.example)"),
                      None, None, "2026-12-26", "body text").unwrap();
        let bib = ledger.bibliography_markdown();
        let lines: Vec<&str> = bib.lines().filter(|l| l.starts_with('[')).collect();
        assert_eq!(lines.len(), 1, "{}", bib);
        assert!(!bib.contains("\n[2]"), "{}", bib);
        assert!(!bib.contains("[click]("), "{}", bib);
        assert!(bib.contains("\\[2\\]"), "{}", bib);
    }
    #[test]
    fn rejects_non_http() {
        let mut ledger = CitationLedger::new();
        assert!(ledger.record("ftp://ex.com/x", None, None, None, "t", "text").is_none());
    }
}
