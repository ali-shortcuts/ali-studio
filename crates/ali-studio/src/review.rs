//! Project review comments (plugin/MCP round, 2026-12-15).
//!
//! Timecoded review notes stored inside the `.aliproject`
//! (`AliProject.comments`, serde-default so older files load):
//! each comment pins a frame (and optionally a frame range), an
//! author, text, a status (`open`/`resolved`) and replies.
//! The review sheet export is one self-contained HTML file
//! (inline CSS, no scripts, all user text HTML-escaped) that can
//! be sent to a client/reviewer as-is.

use crate::project_file::AliProject;
use crate::VideoError;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewReply {
    pub author: String,
    pub text: String,
    /// Caller-supplied timestamp label (ISO date/time text); the
    /// core never invents wall-clock values in project data.
    #[serde(default)]
    pub at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewComment {
    /// Stable id, unique within the project ("c1", "c2", ...).
    pub id: String,
    /// Timeline frame the note is pinned to (>= 0).
    pub frame: i64,
    /// Optional range end frame (> frame) for span notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_frame: Option<i64>,
    pub author: String,
    pub text: String,
    /// "open" | "resolved".
    #[serde(default = "default_status")]
    pub status: String,
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub replies: Vec<ReviewReply>,
}

fn default_status() -> String {
    "open".to_string()
}

/// `HH:MM:SS:FF` timecode at the project fps (fps <= 0 -> 30,
/// labelled by callers via the project itself).
pub fn timecode(frame: i64, fps: i32) -> String {
    let fps = if fps > 0 { fps as i64 } else { 30 };
    let frame = frame.max(0);
    let total_s = frame / fps;
    let ff = frame % fps;
    // Frame field is as wide as the fps needs (120fps -> 3 digits),
    // at least the classic two.
    let width = ((fps - 1).to_string().len()).max(2);
    format!(
        "{:02}:{:02}:{:02}:{:0width$}",
        total_s / 3600,
        (total_s / 60) % 60,
        total_s % 60,
        ff,
        width = width
    )
}

pub const MAX_COMMENTS: usize = 100_000;
pub const MAX_REPLIES_PER_COMMENT: usize = 10_000;

fn text_field_ok(s: &str, cap: usize, allow_newlines: bool) -> bool {
    s.chars().count() <= cap
        && !s.chars().any(|c| {
            c.is_control() && !(allow_newlines && matches!(c, '\n' | '\t'))
        })
}

fn check_author_text_at(author: &str, text: &str, at: &str) -> Result<(), VideoError> {
    if author.trim().is_empty() || text.trim().is_empty() {
        return Err(VideoError::InvalidInput(
            "comment author and text must be non-empty".into(),
        ));
    }
    if !text_field_ok(author, 200, false)
        || !text_field_ok(text, 10_000, true)
        || !text_field_ok(at, 100, false)
    {
        return Err(VideoError::InvalidInput(
            "comment author (cap 200), text (cap 10000) or timestamp (cap 100)              is over cap or carries control characters"
                .into(),
        ));
    }
    Ok(())
}

/// Validate comments as loaded from a project file: ids unique and
/// clean, frames sane, status known, every text field bounded.
/// Without this a crafted `.aliproject` smuggled duplicate ids
/// (edit-one/delete-all), negative frames and unbounded text past
/// the loader even though the add paths refuse them.
pub fn validate_comments(comments: &[ReviewComment]) -> Result<(), VideoError> {
    if comments.len() > MAX_COMMENTS {
        return Err(VideoError::InvalidInput(format!(
            "{} review comments, cap is {MAX_COMMENTS}", comments.len())));
    }
    let mut seen = std::collections::BTreeSet::new();
    for c in comments {
        if c.id.trim().is_empty()
            || c.id != c.id.trim()
            || !text_field_ok(&c.id, 100, false)
            || !seen.insert(c.id.as_str())
        {
            return Err(VideoError::InvalidInput(format!(
                "review comment id {:?} is empty, padded, over cap, or duplicated", c.id)));
        }
        if c.frame < 0 {
            return Err(VideoError::InvalidInput(format!(
                "review comment {:?} frame {} must be >= 0", c.id, c.frame)));
        }
        if let Some(end) = c.end_frame {
            if end <= c.frame {
                return Err(VideoError::InvalidInput(format!(
                    "review comment {:?} end_frame {end} must be after frame {}",
                    c.id, c.frame)));
            }
        }
        if !matches!(c.status.as_str(), "open" | "resolved") {
            return Err(VideoError::InvalidInput(format!(
                "review comment {:?} status {:?} (open|resolved)", c.id, c.status)));
        }
        check_author_text_at(&c.author, &c.text, &c.at)?;
        if c.replies.len() > MAX_REPLIES_PER_COMMENT {
            return Err(VideoError::InvalidInput(format!(
                "review comment {:?} has {} replies, cap is {MAX_REPLIES_PER_COMMENT}",
                c.id, c.replies.len())));
        }
        for r in &c.replies {
            check_author_text_at(&r.author, &r.text, &r.at)?;
        }
    }
    Ok(())
}

/// Numeric-aware id order so c2 sorts before c10 at the same frame.
fn id_sort_key(id: &str) -> (u64, String) {
    let digits: String = id.chars().skip_while(|c| !c.is_ascii_digit()).collect();
    (digits.parse::<u64>().unwrap_or(u64::MAX), id.to_string())
}

fn sort_comments(comments: &mut [ReviewComment]) {
    comments.sort_by(|a, b| {
        (a.frame, id_sort_key(&a.id)).cmp(&(b.frame, id_sort_key(&b.id)))
    });
}

fn next_id(comments: &[ReviewComment]) -> String {
    let mut n = comments.len() as u64 + 1;
    loop {
        let id = format!("c{n}");
        if !comments.iter().any(|c| c.id == id) {
            return id;
        }
        n += 1;
    }
}

/// Add a comment; returns its id. Empty text/author and negative
/// frames refuse `input`.
pub fn add_comment(
    project: &mut AliProject,
    frame: i64,
    end_frame: Option<i64>,
    author: &str,
    text: &str,
    at: &str,
) -> Result<String, VideoError> {
    if frame < 0 {
        return Err(VideoError::InvalidInput(format!(
            "comment frame {frame} must be >= 0"
        )));
    }
    if let Some(end) = end_frame {
        if end <= frame {
            return Err(VideoError::InvalidInput(format!(
                "comment end_frame {end} must be after frame {frame}"
            )));
        }
    }
    check_author_text_at(author, text, at)?;
    if project.comments.len() >= MAX_COMMENTS {
        return Err(VideoError::InvalidInput(format!(
            "project already holds {MAX_COMMENTS} review comments (cap)")));
    }
    let id = next_id(&project.comments);
    project.comments.push(ReviewComment {
        id: id.clone(),
        frame,
        end_frame,
        author: author.trim().to_string(),
        text: text.trim().to_string(),
        status: "open".to_string(),
        at: at.to_string(),
        replies: Vec::new(),
    });
    sort_comments(&mut project.comments);
    Ok(id)
}

fn find_mut<'a>(
    project: &'a mut AliProject,
    id: &str,
) -> Result<&'a mut ReviewComment, VideoError> {
    let id = id.trim();
    project
        .comments
        .iter_mut()
        .find(|c| c.id == id)
        .ok_or_else(|| VideoError::InvalidInput(format!("no review comment {id:?}")))
}

pub fn set_status(project: &mut AliProject, id: &str, status: &str) -> Result<(), VideoError> {
    let status = status.trim().to_ascii_lowercase();
    if !matches!(status.as_str(), "open" | "resolved") {
        return Err(VideoError::InvalidInput(format!(
            "comment status {status:?} (open|resolved)"
        )));
    }
    find_mut(project, id)?.status = status;
    Ok(())
}

pub fn add_reply(
    project: &mut AliProject,
    id: &str,
    author: &str,
    text: &str,
    at: &str,
) -> Result<(), VideoError> {
    check_author_text_at(author, text, at)?;
    let comment = find_mut(project, id)?;
    if comment.replies.len() >= MAX_REPLIES_PER_COMMENT {
        return Err(VideoError::InvalidInput(format!(
            "comment already holds {MAX_REPLIES_PER_COMMENT} replies (cap)")));
    }
    comment.replies.push(ReviewReply {
        author: author.trim().to_string(),
        text: text.trim().to_string(),
        at: at.to_string(),
    });
    Ok(())
}

pub fn delete_comment(project: &mut AliProject, id: &str) -> Result<(), VideoError> {
    let id = id.trim();
    let before = project.comments.len();
    project.comments.retain(|c| c.id != id);
    if project.comments.len() == before {
        return Err(VideoError::InvalidInput(format!(
            "no review comment {id:?}"
        )));
    }
    Ok(())
}

pub fn open_count(project: &AliProject) -> usize {
    project
        .comments
        .iter()
        .filter(|c| c.status == "open")
        .count()
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// One self-contained review-sheet HTML document (no scripts,
/// inline CSS, escaped user text, fa/en labels).
pub fn review_sheet_html(project: &AliProject) -> String {
    let fps = project.project.timeline.fps;
    let mut rows = String::new();
    let mut sorted: Vec<&ReviewComment> = project.comments.iter().collect();
    sorted.sort_by(|a, b| {
        (a.frame, id_sort_key(&a.id)).cmp(&(b.frame, id_sort_key(&b.id)))
    });
    for c in sorted {
        let tc = match c.end_frame {
            Some(end) => format!("{} – {}", timecode(c.frame, fps), timecode(end, fps)),
            None => timecode(c.frame, fps),
        };
        let mut replies = String::new();
        for r in &c.replies {
            replies.push_str(&format!(
                "<div class=\"reply\"><b>{}</b> <span class=\"at\">{}</span><br>{}</div>",
                escape_html(&r.author),
                escape_html(&r.at),
                escape_html(&r.text),
            ));
        }
        rows.push_str(&format!(
            "<tr class=\"{status}\"><td class=\"tc\">{tc}</td>\
             <td><b>{author}</b> <span class=\"at\">{at}</span>\
             <div class=\"comment-text\" dir=\"auto\">{text}</div>{replies}</td>\
             <td><span class=\"badge {status}\">{status_label}</span></td></tr>\n",
            status = if matches!(c.status.as_str(), "open" | "resolved") {
                c.status.as_str()
            } else {
                "open"
            },
            tc = tc,
            author = escape_html(&c.author),
            at = escape_html(&c.at),
            text = escape_html(&c.text),
            status_label = escape_html(&c.status),
            replies = replies,
        ));
    }
    if rows.is_empty() {
        rows = "<tr><td colspan=\"3\">No review comments</td></tr>\n"
            .to_string();
    }
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\" dir=\"ltr\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <meta name=\"color-scheme\" content=\"dark light\">\
         <title>Review — {name}</title><style>\
         :root{{--bg:#0b0e17;--surface:#141a2e;--surface-2:#1b233c;--border:#3d4a78;--text:#edf0fa;--muted:#9aa6c7;--tc:#ffb454}}\
         @media (prefers-color-scheme:light){{:root{{--bg:#eef1f9;--surface:#fff;--surface-2:#f0f3fb;--border:#a8b4d4;--text:#18203a;--muted:#46537c;--tc:#8a5208}}}}\
         *{{box-sizing:border-box}}body{{font-family:Inter,'Segoe UI',system-ui,-apple-system,Roboto,Arial,sans-serif;margin:0;padding:28px;background:var(--bg);color:var(--text);line-height:1.6;font-variant-numeric:tabular-nums}}\
         h1{{letter-spacing:-.02em}}.sub{{color:var(--muted)}}         .table-wrap{{overflow-x:auto;border:1px solid var(--border);border-radius:14px;background:var(--surface)}}         table{{border-collapse:collapse;width:100%;min-width:560px}}         td,th{{border-bottom:1px solid var(--border);padding:.7rem .8rem;vertical-align:top;text-align:left;overflow-wrap:anywhere}}         th{{background:var(--surface-2);font-size:11px;text-transform:uppercase;letter-spacing:.06em;color:var(--muted)}}         tr:last-child td{{border-bottom:0}}         .tc{{font-family:ui-monospace,'Cascadia Code',Consolas,monospace;white-space:nowrap;color:var(--tc);font-weight:700}}         .at{{color:var(--muted);font-size:.85em}}         .badge{{border-radius:999px;padding:.15em .75em;font-size:.85em;font-weight:700;white-space:nowrap}}         .badge.open{{background:#7a4a00;color:#ffd9a0}}         .badge.resolved{{background:#14532d;color:#bbf7d0}}         .reply{{margin:.4rem 0 .4rem 1rem;padding-left:.6rem;border-left:2px solid var(--border);white-space:pre-wrap;overflow-wrap:anywhere}}.comment-text{{white-space:pre-wrap;overflow-wrap:anywhere}}         @media (prefers-reduced-motion:reduce){{*{{transition:none!important;animation:none!important}}}}         </style></head><body>\
         <h1>Review sheet — {name}</h1>\
         <p class=\"sub\">{total} comment(s), {open} open · fps {fps}</p>\
         <div class=\"table-wrap\" tabindex=\"0\" role=\"region\" aria-label=\"Review comments\"><table><thead><tr><th scope=\"col\">Timecode</th><th scope=\"col\">Comment</th><th scope=\"col\">Status</th></tr></thead><tbody>\n{rows}</tbody></table></div>\
         <p class=\"at\">Generated by Ali Studio — comments stored in the .aliproject file.</p>\
         </body></html>\n",
        name = escape_html(&project.name),
        total = project.comments.len(),
        open = open_count(project),
        fps = fps,
        rows = rows,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Project, Timeline};

    fn project() -> AliProject {
        AliProject::new(Project {
            name: "Demo <b>".into(),
            timeline: Timeline {
                fps: 30,
                tracks: Vec::new(),
                markers: Vec::new(),
            },
         ..Default::default() })
    }

    #[test]
    fn comments_lifecycle_and_html_escaping() {
        let mut p = project();
        let id = add_comment(&mut p, 90, Some(150), "Ali", "Fix <script>alert(1)</script> here", "2026-12-15")
            .unwrap();
        assert_eq!(id, "c1");
        let id2 = add_comment(&mut p, 30, None, "Sara", "Intro too long", "").unwrap();
        // Sorted by frame.
        assert_eq!(p.comments[0].id, id2);
        assert_eq!(open_count(&p), 2);
        add_reply(&mut p, &id, "Editor", "Done in v2", "").unwrap();
        set_status(&mut p, &id, "resolved").unwrap();
        assert_eq!(open_count(&p), 1);
        assert!(set_status(&mut p, &id, "maybe").is_err());
        assert!(add_comment(&mut p, -1, None, "A", "x", "").is_err());
        assert!(add_comment(&mut p, 10, Some(10), "A", "x", "").is_err());
        assert!(add_comment(&mut p, 10, None, "", "x", "").is_err());

        let html = review_sheet_html(&p);
        assert!(html.contains("00:00:03:00 – 00:00:05:00"), "{html}");
        assert!(html.contains("&lt;script&gt;"), "escaped: {html}");
        assert!(!html.contains("<script>alert"), "{html}");
        assert!(html.contains("Demo &lt;b&gt;"), "{html}");
        assert!(html.contains("Done in v2"));

        delete_comment(&mut p, &id2).unwrap();
        assert!(delete_comment(&mut p, &id2).is_err());
        // Round-trip through .aliproject JSON keeps comments.
        let back = AliProject::from_json(&p.to_json().unwrap()).unwrap();
        assert_eq!(back.comments.len(), 1);
        assert_eq!(back.comments[0].replies.len(), 1);
    }

    #[test]
    fn timecode_math() {
        assert_eq!(timecode(0, 30), "00:00:00:00");
        assert_eq!(timecode(30 * 3661 + 15, 30), "01:01:01:15");
        assert_eq!(timecode(-5, 30), "00:00:00:00");
    }
}
