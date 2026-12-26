//! Natural-request studio planner (wave 14).
//!
//! Turns one plain-English request ("make a 20 second vertical
//! workout video with karaoke captions and bright music; script:
//! ...") into a ready-to-render plan: template, preset, caption
//! style, music bed, project with scenes, and render options --
//! with a recorded reason for every decision, alternatives, and
//! warnings instead of silent guesses.
//!
//! Honesty: this is a deterministic native rule/scoring planner,
//! not a language model. It never invents a script silently: with
//! no explicit/quoted script it derives narration from the topic
//! — or, for a plain request with neither script nor topic clause
//! ("make a 20 second vertical workout video with captions"),
//! from the request itself — and flags that in `warnings` +
//! `script_source` so the caller edits it before publishing. A
//! plain-language request is never rejected for lacking `script:`.
//! Explicit overrides always win over inference and are validated.

use crate::studio_project::StudioProject;
use crate::studio_render::{
    all_templates, apply_template_by_id, preset_by_id, template_by_id, RenderOptions,
};
use crate::studio_subtitle::caption_style_by_id;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestOverrides {
    pub title: Option<String>,
    pub script: Option<String>,
    pub language: Option<String>,
    pub template_id: Option<String>,
    pub preset_id: Option<String>,
    pub caption_style_id: Option<String>,
    /// `Some(None)` in JSON cannot be expressed here; use
    /// `music_bed_id: "none"` to force no music.
    pub music_bed_id: Option<String>,
    pub burn_captions: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanDecision {
    pub field: String,
    pub value: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TemplateAlternative {
    pub template_id: String,
    pub score: i32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestPlan {
    pub version: u32,
    pub request: String,
    pub project_name: String,
    pub template_id: String,
    pub template_name: String,
    pub preset_id: String,
    pub caption_style_id: String,
    pub music_bed_id: Option<String>,
    pub burn_captions: bool,
    pub target_duration_secs: Option<f64>,
    pub estimated_duration_secs: f64,
    pub script: String,
    /// explicit | marker | quoted | derived-from-topic | derived-from-request
    pub script_source: String,
    /// high | medium | low (template-match confidence)
    pub confidence: String,
    pub decisions: Vec<PlanDecision>,
    pub warnings: Vec<String>,
    pub alternatives: Vec<TemplateAlternative>,
    pub project: StudioProject,
    pub render_options: RenderOptions,
    pub planner_note: String,
}

fn norm(s: &str) -> String {
    s.to_lowercase()
}

/// Byte index of an ASCII `needle` in `hay`, case-insensitively.
/// Markers are ASCII, so this is exact and the index is always a
/// char boundary in the original string.
fn find_ascii_ci(hay: &str, needle: &str) -> Option<usize> {
    let (h, n) = (hay.as_bytes(), needle.as_bytes());
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

/// Whole-phrase match on word-ish boundaries (so "news" does not
/// fire inside "newsletter" and "ad" not inside "already").
fn has(hay: &str, phrase: &str) -> bool {
    let mut from = 0;
    while let Some(pos) = hay[from..].find(phrase) {
        let start = from + pos;
        let end = start + phrase.len();
        let before_ok = start == 0
            || !hay.as_bytes()[start - 1].is_ascii_alphanumeric();
        let after_ok = end >= hay.len()
            || !hay.as_bytes()[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        from = start + 1;
    }
    false
}

fn any<'a>(hay: &str, phrases: &[&'a str]) -> Option<&'a str> {
    phrases.iter().copied().find(|p| has(hay, p))
}

/// Extra vocabulary per template beyond its tags/name/category.
fn synonyms(id: &str) -> &'static [&'static str] {
    match id {
        "news" => &["breaking", "headline", "report", "bulletin", "today in"],
        "tutorial" => &["how to", "teach", "lesson steps", "guide me", "walkthrough steps"],
        "promo" => &["promote", "advertise", "advertisement", "opening", "sale", "offer", "shop", "bakery", "store", "business opening", "discount"],
        "explainer" => &["explain", "what is", "why does", "concept"],
        "product-demo" => &["demo", "demonstrate", "showcase", "unboxing", "features"],
        "social-short" => &["viral", "hook", "tiktok", "reel", "short clip"],
        "quote" => &["quotation", "saying", "inspirational quote", "proverb"],
        "listicle" => &["top 5", "top 10", "top five", "top ten", "ranking", "countdown list", "best ways"],
        "announcement" => &["announce", "announcing", "notice", "invitation", "invite"],
        "interview" => &["q and a", "questions and answers", "guest", "podcast clip"],
        "documentary" => &["story of", "history of", "long form", "film about"],
        "sports-highlight" => &["match", "goal", "football", "soccer", "cricket", "score", "game highlights"],
        "cooking-recipe" => &["recipe", "cook", "cooking", "ingredients", "bake", "dish", "kitchen"],
        "travel-guide" => &["travel", "visit", "tour guide", "places to see", "trip to", "destination"],
        "business-pitch" => &["pitch", "investor", "startup", "funding", "business plan"],
        "lyric-video" => &["lyrics", "song", "sing", "chorus"],
        "real-estate" => &["house for sale", "apartment", "property", "rent", "rooms", "real estate"],
        "fitness-workout" => &["workout", "exercise", "fitness", "squats", "training", "gym", "warm up"],
        "kids-lesson" => &["kids", "children", "child", "school lesson", "for kids", "kindergarten"],
        "weather-update" => &["weather", "forecast", "temperature", "rain tomorrow", "sunny"],
        "review-testimonial" => &["review", "testimonial", "customer", "verdict", "what people say"],
        "event-countdown" => &["countdown", "days to go", "coming soon", "event", "festival", "conference"],
        _ => &[],
    }
}

fn score_templates(lower: &str) -> Vec<TemplateAlternative> {
    let mut scored: Vec<(usize, TemplateAlternative)> = all_templates()
        .into_iter()
        .enumerate()
        .map(|(i, t)| {
            let mut score = 0i32;
            if has(lower, t.id) || has(lower, &t.name.to_lowercase()) {
                score += 10;
            }
            for tag in t.tags {
                // Format tags describe shape, not topic; counting
                // them lets e.g. "vertical + music" fake a lyric video.
                if matches!(*tag, "vertical" | "music" | "text") {
                    continue;
                }
                if has(lower, tag) {
                    score += 4;
                }
            }
            for syn in synonyms(t.id) {
                if has(lower, syn) {
                    score += 5;
                }
            }
            if has(lower, t.category) {
                score += 2;
            }
            (i, TemplateAlternative { template_id: t.id.to_string(), score })
        })
        .collect();
    scored.sort_by(|a, b| b.1.score.cmp(&a.1.score).then(a.0.cmp(&b.0)));
    scored.into_iter().map(|(_, a)| a).collect()
}

fn parse_duration(lower: &str) -> Option<f64> {
    // "half a minute", "one minute", digit forms: 30 seconds / 90s / 2 minutes.
    if has(lower, "half a minute") || has(lower, "half minute") {
        return Some(30.0);
    }
    let words = [
        ("one", 1.0), ("two", 2.0), ("three", 3.0), ("five", 5.0),
        ("ten", 10.0), ("fifteen", 15.0), ("twenty", 20.0),
        ("thirty", 30.0), ("forty", 40.0), ("sixty", 60.0),
    ];
    for (w, n) in words {
        if has(lower, &format!("{w} seconds")) || has(lower, &format!("{w} second")) {
            return Some(n);
        }
        if has(lower, &format!("{w} minutes")) || has(lower, &format!("{w} minute")) {
            return Some(n * 60.0);
        }
    }
    let bytes = lower.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            if let Ok(n) = lower[start..i].parse::<f64>() {
                let rest = lower[i..].trim_start();
                if rest.starts_with("seconds") || rest.starts_with("second")
                    || rest.starts_with("secs") || rest.starts_with("sec ")
                    || rest.starts_with("s ") || rest == "s"
                {
                    return Some(n);
                }
                if rest.starts_with("minutes") || rest.starts_with("minute")
                    || rest.starts_with("mins") || rest.starts_with("min ")
                {
                    return Some(n * 60.0);
                }
            }
        } else {
            i += 1;
        }
    }
    None
}

/// Script after a marker like `script:` / `say:` (rest of request).
fn script_after_marker(request: &str) -> Option<String> {
    for marker in ["script:", "narration:", "voiceover:", "voice over:", "say:"] {
        if let Some(pos) = find_ascii_ci(request, marker) {
            let rest = request[pos + marker.len()..].trim().trim_matches('"').trim();
            if rest.chars().count() >= 8 {
                return Some(rest.to_string());
            }
        }
    }
    None
}

fn longest_quoted(request: &str) -> Option<String> {
    let mut best: Option<String> = None;
    let mut cur: Option<String> = None;
    for ch in request.chars() {
        match (ch, &mut cur) {
            ('"', None) => cur = Some(String::new()),
            ('"', Some(_)) => {
                let done = cur.take().unwrap();
                if done.chars().count() >= 12
                    && best.as_ref().map(|b| done.len() > b.len()).unwrap_or(true)
                {
                    best = Some(done);
                }
            }
            (_, Some(buf)) => buf.push(ch),
            _ => {}
        }
    }
    best
}

/// Topic clause after "about"/"on" up to a style clause or sentence end.
fn topic_clause(request: &str) -> Option<String> {
    for marker in [" about ", " on the topic of "] {
        if let Some(pos) = find_ascii_ci(request, marker) {
            let rest = &request[pos + marker.len()..];
            let mut end = rest.len();
            for stop in [", with ", " with ", ", script", ". ", "; ", " for youtube",
                         " for shorts", " for reels", " for instagram", " for tiktok"] {
                if let Some(p) = find_ascii_ci(rest, stop) {
                    end = end.min(p);
                }
            }
            let topic = rest[..end].trim().trim_end_matches(['.', ',']);
            if topic.chars().count() >= 8 {
                return Some(topic.to_string());
            }
        }
    }
    None
}

/// Explicit/topic title only; `None` lets the caller fall back
/// (script words, or the template name for a derived script —
/// "Make a 20 second vertical..." is not a title).
fn title_from_request(request: &str) -> Option<String> {
    for marker in ["titled ", "called ", "named ", "title: "] {
        if let Some(pos) = find_ascii_ci(request, marker) {
            let rest = request[pos + marker.len()..].trim_start_matches(['"', '\'']);
            let title: String = rest
                .chars()
                .take_while(|c| !matches!(c, '"' | '\'' | ',' | '.' | ';' | '\n'))
                .collect();
            let title = title.trim();
            if title.chars().count() >= 3 {
                return Some(title.chars().take(60).collect());
            }
        }
    }
    if let Some(topic) = topic_clause(request) {
        let mut t = topic.chars().take(60).collect::<String>();
        if let Some(first) = t.get_mut(0..1) {
            first.make_ascii_uppercase();
        }
        return Some(t);
    }
    None
}

/// Narration derived from a plain request that carries neither a
/// script nor a topic clause. The request text itself, as one
/// sentence — flagged `derived-from-request` with a warning, so
/// it is an editable placeholder, never a silent invention.
fn derived_script(request: &str) -> String {
    let mut s = request.trim().trim_end_matches(['.', '!', '?']).trim().to_string();
    if let Some(first) = s.get_mut(0..1) {
        first.make_ascii_uppercase();
    }
    s.push('.');
    s
}

fn decide(decisions: &mut Vec<PlanDecision>, field: &str, value: &str, reason: String) {
    decisions.push(PlanDecision {
        field: field.into(),
        value: value.into(),
        reason,
    });
}

/// Plan a render from one natural request. Pure/native; renders
/// nothing. Feed `plan.project` + `plan.render_options` +
/// `plan.preset_id` to the renderer or the queue.
pub fn plan_from_request(
    request: &str,
    overrides: &RequestOverrides,
) -> Result<RequestPlan, String> {
    let request = request.trim();
    if request.chars().count() < 8 {
        return Err("request is too short; describe the video you want".into());
    }
    // Bounded planning: template scoring scans the request once
    // per keyword, and the script becomes scenes verbatim.
    if request.len() > 100_000 {
        return Err("request is too long (max 100000 bytes); shorten it or pass the script separately".into());
    }
    if let Some(script) = &overrides.script {
        if script.len() > 100_000 {
            return Err("script override is too long (max 100000 bytes)".into());
        }
    }
    if let Some(title) = &overrides.title {
        if title.chars().count() > 200 {
            return Err("title override is too long (max 200 characters)".into());
        }
    }
    if let Some(language) = &overrides.language {
        let l = language.trim();
        if l.is_empty() || l.len() > 16
            || !l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err(format!("invalid language override: {language:?}"));
        }
    }
    let lower = norm(request);
    let mut decisions = Vec::new();
    let mut warnings = Vec::new();

    // ---- script (explicit > marker > quoted > derived topic)
    let (script, script_source) =
        if let Some(s) = overrides.script.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            (s.to_string(), "explicit")
        } else if let Some(s) = script_after_marker(request) {
            (s, "marker")
        } else if let Some(s) = longest_quoted(request) {
            (s, "quoted")
        } else if let Some(topic) = topic_clause(request) {
            warnings.push(
                "no script supplied; narration was derived from the topic -- \
                 edit the script before publishing"
                    .into(),
            );
            let mut s = topic.clone();
            if let Some(first) = s.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            if !s.ends_with(['.', '!', '?']) {
                s.push('.');
            }
            (s, "derived-from-topic")
        } else {
            // Plain-language request (wave 21 UI #9): "Make a 20
            // second vertical workout video with captions" must
            // plan, not bounce off a `script:` requirement the UI
            // never stated. Derive an editable placeholder from
            // the request and say so loudly.
            warnings.push(
                "no script supplied; narration was derived from your request -- \
                 edit the script before publishing (or add `script: ...`)"
                    .into(),
            );
            (derived_script(request), "derived-from-request")
        };
    decide(&mut decisions, "script", script_source,
           format!("{} words of narration", script.split_whitespace().count()));

    // ---- template (score the instruction, not the script body:
    // narration mentioning a workout must not hijack a promo)
    let instruction = ["script:", "narration:", "voiceover:", "voice over:", "say:"]
        .iter()
        .filter_map(|m| lower.find(m))
        .min()
        .map(|pos| &lower[..pos])
        .unwrap_or(&lower);
    let ranked = score_templates(instruction);
    let alternatives: Vec<TemplateAlternative> =
        ranked.iter().filter(|a| a.score > 0).take(3).cloned().collect();
    let (template_id, confidence) = if let Some(id) = &overrides.template_id {
        let t = template_by_id(id).ok_or_else(|| format!("unknown template: {id}"))?;
        decide(&mut decisions, "template", t.id, "explicit override".into());
        (t.id.to_string(), "high")
    } else if ranked[0].score > 0 {
        let top = &ranked[0];
        let margin = top.score - ranked.get(1).map(|a| a.score).unwrap_or(0);
        let confidence = if top.score >= 9 && margin >= 4 {
            "high"
        } else if margin >= 2 {
            "medium"
        } else {
            "low"
        };
        if confidence == "low" {
            warnings.push(format!(
                "template match is close ({} vs {}); check alternatives",
                top.template_id,
                ranked.get(1).map(|a| a.template_id.as_str()).unwrap_or("-"),
            ));
        }
        decide(&mut decisions, "template", &top.template_id,
               format!("keyword score {} (margin {margin})", top.score));
        (top.template_id.clone(), confidence)
    } else {
        let fallback = if any(&lower, &["vertical", "shorts", "reels", "tiktok"]).is_some() {
            "social-short"
        } else {
            "explainer"
        };
        warnings.push(format!(
            "no template keywords matched; defaulted to {fallback} -- \
             name a kind (news, workout, recipe, promo...) for a better match"
        ));
        decide(&mut decisions, "template", fallback, "no keyword match; default".into());
        (fallback.to_string(), "low")
    };
    let template = template_by_id(&template_id).unwrap();

    // ---- preset
    let draft = any(&lower, &["draft", "fast preview", "preview render", "small file",
                              "low bandwidth", "quick draft"]).is_some();
    let preset_id = if let Some(id) = &overrides.preset_id {
        let p = preset_by_id(id).ok_or_else(|| format!("unknown preset: {id}"))?;
        decide(&mut decisions, "preset", &p.id, "explicit override".into());
        p.id
    } else {
        let (id, why): (&str, String) =
            if let Some(k) = any(&lower, &["shorts", "youtube short"]) {
                (if draft { "shorts-540" } else { "shorts-1080" }, format!("mentioned {k}"))
            } else if has(&lower, "story") || has(&lower, "stories") {
                ("story-720", "mentioned story format".into())
            } else if let Some(k) = any(&lower, &["reels", "instagram", "tiktok", "vertical", "portrait video"]) {
                (if draft { "shorts-540" } else { "reels-1080" }, format!("mentioned {k}"))
            } else if has(&lower, "square") {
                (if draft { "square-540" } else { "square-1080" }, "mentioned square".into())
            } else if has(&lower, "4:5") || has(&lower, "portrait 4") {
                ("portrait-4x5", "mentioned 4:5".into())
            } else if let Some(k) = any(&lower, &["youtube", "landscape", "wide", "16:9", "horizontal"]) {
                let id = if has(&lower, "1080") || has(&lower, "full hd") {
                    "youtube-1080"
                } else if draft {
                    "wide-854"
                } else {
                    "youtube-720"
                };
                (id, format!("mentioned {k}"))
            } else if draft {
                // Draft variant of the template's own orientation.
                let d = template.default_preset_id;
                let id = if d.starts_with("shorts") || d.starts_with("reels") {
                    "shorts-540"
                } else if d.starts_with("square") {
                    "square-540"
                } else {
                    "wide-854"
                };
                (id, "draft requested; template orientation kept".into())
            } else {
                (template.default_preset_id, "template default".into())
            };
        decide(&mut decisions, "preset", id, why);
        id.to_string()
    };

    // ---- captions (negation first)
    let no_captions = any(&lower, &["no captions", "without captions", "captions off",
                                    "no subtitles", "without subtitles", "subtitles off"]).is_some();
    let burn_captions = overrides.burn_captions.unwrap_or(!no_captions);
    let caption_style_id = if let Some(id) = &overrides.caption_style_id {
        let s = caption_style_by_id(id)
            .ok_or_else(|| format!("unknown caption style: {id}"))?;
        decide(&mut decisions, "caption_style", &s.id, "explicit override".into());
        s.id
    } else {
        let (id, why): (&str, String) =
            if let Some(k) = any(&lower, &["karaoke", "word by word", "word-by-word"]) {
                ("karaoke-pop", format!("mentioned {k}"))
            } else if let Some(k) = any(&lower, &["yellow captions", "big yellow", "bold yellow"]) {
                ("bold-yellow", format!("mentioned {k}"))
            } else if let Some(k) = any(&lower, &["large captions", "big captions",
                "easy to read", "accessible captions", "large text"]) {
                ("large-accessible", format!("mentioned {k}"))
            } else if let Some(k) = any(&lower, &["boxed captions", "news captions", "lower third"]) {
                ("boxed-news", format!("mentioned {k}"))
            } else if has(&lower, "top captions") || has(&lower, "captions at the top") {
                ("top-banner", "captions at the top".into())
            } else if let Some(k) = any(&lower, &["centred captions", "centered captions", "centre captions"]) {
                ("center-quote", format!("mentioned {k}"))
            } else if let Some(k) = any(&lower, &["neon", "gaming captions"]) {
                ("neon-glow", format!("mentioned {k}"))
            } else if let Some(k) = any(&lower, &["serif", "elegant captions", "wedding"]) {
                ("serif-elegant", format!("mentioned {k}"))
            } else if let Some(k) = any(&lower, &["minimal captions", "small captions", "subtle captions"]) {
                ("minimal", format!("mentioned {k}"))
            } else {
                (template.caption_style_id, "template suggestion".into())
            };
        decide(&mut decisions, "caption_style", id, why);
        id.to_string()
    };
    decide(&mut decisions, "burn_captions", &burn_captions.to_string(),
           if no_captions && overrides.burn_captions.is_none() {
               "request asked for no burned captions (soft track kept)".into()
           } else {
               "burned captions on; soft subtitle track also kept".into()
           });

    // ---- music (negation first; only when asked -- never surprise audio)
    let music_bed_id: Option<String> = if let Some(id) = &overrides.music_bed_id {
        if id.trim().eq_ignore_ascii_case("none") {
            decide(&mut decisions, "music_bed", "none", "explicit override".into());
            None
        } else {
            let bed = crate::studio_native::MusicBed::from_id(id)
                .ok_or_else(|| format!("unknown music bed: {id}"))?;
            decide(&mut decisions, "music_bed", bed.id(), "explicit override".into());
            Some(bed.id().to_string())
        }
    } else if any(&lower, &["no music", "without music", "music off", "no background music"]).is_some() {
        decide(&mut decisions, "music_bed", "none", "request asked for no music".into());
        None
    } else if let Some(k) = any(&lower, &["calm music", "relaxing music", "soft music", "gentle music"]) {
        decide(&mut decisions, "music_bed", "calm-pad", format!("mentioned {k}"));
        Some("calm-pad".into())
    } else if let Some(k) = any(&lower, &["bright music", "upbeat music", "happy music", "energetic music"]) {
        decide(&mut decisions, "music_bed", "bright-pad", format!("mentioned {k}"));
        Some("bright-pad".into())
    } else if let Some(k) = any(&lower, &["deep music", "dark music", "cinematic music", "serious music"]) {
        decide(&mut decisions, "music_bed", "deep-pad", format!("mentioned {k}"));
        Some("deep-pad".into())
    } else if has(&lower, "music") || has(&lower, "background music") {
        let id = match template.category {
            "sports" | "marketing" | "social" | "entertainment" => "bright-pad",
            "news" | "film" | "business" => "deep-pad",
            _ => "calm-pad",
        };
        decide(&mut decisions, "music_bed", id,
               "music requested without a mood; matched to template category".into());
        Some(id.into())
    } else {
        decide(&mut decisions, "music_bed", "none",
               "no music requested; none added".into());
        None
    };

    // ---- project + duration check
    let project_name = overrides.title.clone()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .or_else(|| title_from_request(request))
        .unwrap_or_else(|| {
            if script_source == "derived-from-request" {
                format!("{} video", template.name)
            } else {
                let words: Vec<&str> = script.split_whitespace().take(6).collect();
                if words.is_empty() { "Studio video".into() } else { words.join(" ") }
            }
        });
    let language = overrides.language.clone()
        .map(|l| l.trim().to_string())
        .filter(|l| !l.is_empty())
        .unwrap_or_else(|| "en".into());
    let mut project = apply_template_by_id(&template_id, &project_name, &language, &script)?;
    project.validate().map_err(|e| e.join("; "))?;
    // Duration comes from the instruction, never the script body
    // (narration mentioning "15 seconds" is content, not a target).
    let target = parse_duration(instruction).filter(|t| t.is_finite() && *t <= 86_400.0);
    let mut estimated = project.total_duration_secs();
    let mut fitted_target: Option<f64> = None;
    if let Some(t) = target {
        let ratio = t / estimated;
        if (0.5..=2.5).contains(&ratio) {
            // Honour the requested duration (wave 21): scene timing
            // is fitted to exactly the target; narration text is
            // never truncated -- the renderer time-compresses or
            // pads speech to the fitted scenes.
            if let Some(scale) =
                crate::studio_project::fit_project_to_duration(&mut project, t)
            {
                fitted_target = Some(t);
                decide(&mut decisions, "target_duration_secs", &format!("{t:.0}"),
                       format!("parsed from request; scene timing fitted from \
                                {estimated:.1}s to exactly {t:.0}s (scale {scale:.2})"));
                if scale < 0.85 {
                    warnings.push(format!(
                        "narration is time-compressed to honour the {t:.0}s target \
                         (script naturally runs about {estimated:.0}s); \
                         cut words for a more natural pace"));
                } else if scale > 1.4 {
                    warnings.push(format!(
                        "scenes are padded to honour the {t:.0}s target \
                         (script naturally runs about {estimated:.0}s)"));
                }
                estimated = project.total_duration_secs();
            }
        }
        if fitted_target.is_none() {
            decide(&mut decisions, "target_duration_secs", &format!("{t:.0}"),
                   "parsed from request; too far from the script length to fit \
                    honestly, narration is never truncated".into());
            if estimated > t {
                let cut_words = ((estimated - t) * 2.5).ceil() as usize;
                warnings.push(format!(
                    "script runs about {estimated:.0}s but the target is {t:.0}s; \
                     cut roughly {cut_words} words or accept a longer video"
                ));
            } else {
                warnings.push(format!(
                    "script runs about {estimated:.0}s, well under the {t:.0}s target; \
                     add narration or accept a shorter video"
                ));
            }
        }
    }
    project.validate().map_err(|e| e.join("; "))?;

    Ok(RequestPlan {
        version: 1,
        request: request.to_string(),
        project_name,
        template_name: template.name.to_string(),
        template_id,
        preset_id,
        caption_style_id: caption_style_id.clone(),
        music_bed_id: music_bed_id.clone(),
        burn_captions,
        target_duration_secs: target,
        estimated_duration_secs: (estimated * 10.0).round() / 10.0,
        script,
        script_source: script_source.to_string(),
        confidence: confidence.to_string(),
        decisions,
        warnings,
        alternatives,
        project,
        render_options: RenderOptions {
            burn_captions,
            caption_style_id,
            music_bed_id,
            target_duration_secs: fitted_target,
            ..RenderOptions::default()
        },
        planner_note: "deterministic native keyword planner (not a language model); \
                       every choice carries a reason and explicit overrides win"
            .into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(req: &str) -> RequestPlan {
        plan_from_request(req, &RequestOverrides::default()).unwrap()
    }

    #[test]
    fn workout_request_plans_end_to_end() {
        let p = plan("Make a 20 second vertical workout video with karaoke captions \
                      and bright music. Script: Warm up gently and breathe in. \
                      Now ten slow squats, back straight.");
        assert_eq!(p.template_id, "fitness-workout");
        assert_eq!(p.preset_id, "reels-1080");
        assert_eq!(p.caption_style_id, "karaoke-pop");
        assert_eq!(p.music_bed_id.as_deref(), Some("bright-pad"));
        assert_eq!(p.script_source, "marker");
        assert_eq!(p.target_duration_secs, Some(20.0));
        assert!(p.project.scenes.len() >= 3); // intro + script + outro
        assert!(p.project.validate().is_ok());
        assert_eq!(p.render_options.music_bed_id, p.music_bed_id);
        assert!(p.decisions.iter().all(|d| !d.reason.is_empty()));
        assert!(!p.alternatives.is_empty());
    }

    #[test]
    fn negations_and_platforms_win() {
        let p = plan("A YouTube news report about the city market reopening, \
                      no music and no captions. Script: The market reopened today. \
                      Traders welcomed the first customers.");
        assert_eq!(p.template_id, "news");
        assert_eq!(p.preset_id, "youtube-720");
        assert_eq!(p.music_bed_id, None);
        assert!(!p.burn_captions);
        assert!(p.render_options.keep_soft_subtitles);
        let d = plan("Quick draft shorts promo for our bakery opening with big yellow \
                      captions and calm music. Script: Fresh bread every morning. \
                      Come and taste it today.");
        assert_eq!(d.preset_id, "shorts-540");
        assert_eq!(d.caption_style_id, "bold-yellow");
        assert_eq!(d.music_bed_id.as_deref(), Some("calm-pad"));
    }

    #[test]
    fn quoted_and_derived_scripts_are_honest() {
        let q = plan("Make a square quote video, no music: \
                      \"Small steps every day beat one big leap.\"");
        assert_eq!(q.template_id, "quote");
        assert_eq!(q.preset_id, "square-1080");
        assert_eq!(q.script_source, "quoted");
        let t = plan("Make a travel guide video about visiting the old city walls and markets");
        assert_eq!(t.script_source, "derived-from-topic");
        assert!(t.warnings.iter().any(|w| w.contains("derived")));
        assert!(t.script.contains("old city"));
    }

    #[test]
    fn overrides_win_and_unknowns_refuse() {
        let o = RequestOverrides {
            template_id: Some("news".into()),
            preset_id: Some("wide-854".into()),
            caption_style_id: Some("minimal".into()),
            music_bed_id: Some("none".into()),
            script: Some("Explicit narration wins here. Second line follows.".into()),
            ..Default::default()
        };
        let p = plan_from_request("vertical workout with karaoke and bright music", &o).unwrap();
        assert_eq!(p.template_id, "news");
        assert_eq!(p.preset_id, "wide-854");
        assert_eq!(p.caption_style_id, "minimal");
        assert_eq!(p.music_bed_id, None);
        assert_eq!(p.script_source, "explicit");
        for bad in [
            RequestOverrides { template_id: Some("nope".into()), ..Default::default() },
            RequestOverrides { preset_id: Some("nope".into()), ..Default::default() },
            RequestOverrides { caption_style_id: Some("nope".into()), ..Default::default() },
            RequestOverrides { music_bed_id: Some("orchestra".into()), ..Default::default() },
        ] {
            assert!(plan_from_request("a video about something nice today", &bad).is_err());
        }
        assert!(plan_from_request("hi", &RequestOverrides::default()).is_err());
        // A plain request with no script/topic still plans, with
        // the derivation flagged (wave 21 UI #9).
        let plain = plan_from_request("make a video please now", &RequestOverrides::default()).unwrap();
        assert_eq!(plain.script_source, "derived-from-request");
        assert!(plain.warnings.iter().any(|w| w.contains("derived from your request")));
    }

    #[test]
    fn duration_mismatch_warns_without_truncating() {
        let long = "word ".repeat(120);
        let p = plan(&format!("Make a 10 second explainer video. Script: {long}"));
        assert_eq!(p.target_duration_secs, Some(10.0));
        assert!(p.warnings.iter().any(|w| w.contains("cut roughly")));
        assert_eq!(p.script.split_whitespace().count(), 120);
        assert_eq!(parse_duration("about half a minute long"), Some(30.0));
        assert_eq!(parse_duration("a 2 minutes video"), Some(120.0));
        assert_eq!(parse_duration("no length mentioned"), None);
        // Script body must not hijack the template choice.
        let hijack = plan("Make a promo video for our shop opening. Script: \
                           Our workout news recipe travel show starts today.");
        assert_eq!(hijack.template_id, "promo");
        // Word-boundary matching: no false template hits inside words.
        assert!(!has("the newsletter arrived", "news"));
        assert!(has("the news arrived", "news"));
    }

    #[test]
    fn requested_duration_is_fitted_not_just_warned() {
        // Wave 21 cycle 2: "15 second" must produce a 15.0s plan
        // with the specific title on the intro card, not a generic
        // "Promo" narration/subtitle at whatever length the
        // word-count estimate produced.
        let p = plan("Make a 15 second vertical promo titled Kabul Bakery Opening, \
                      with bright music. Script: What makes a kabul bakery opening \
                      worth a closer look? Here is a kabul bakery opening up close. \
                      That is a kabul bakery opening. Follow for the next one.");
        assert_eq!(p.target_duration_secs, Some(15.0));
        assert_eq!(p.estimated_duration_secs, 15.0);
        assert!((p.project.total_duration_secs() - 15.0).abs() < 1e-9);
        assert_eq!(p.render_options.target_duration_secs, Some(15.0));
        assert_eq!(p.music_bed_id.as_deref(), Some("bright-pad"));
        let intro = &p.project.scenes[0];
        assert_eq!(intro.title, "Kabul Bakery Opening");
        assert_eq!(intro.narration, "Kabul Bakery Opening");
        assert!(p.project.scenes.iter().all(|s| s.narration != "Promo"
            && s.narration != "Get started"));
        // A duration mentioned only inside the script is content,
        // not a target.
        let content = plan("Make a promo video for our shop. Script: \
                            Our ovens bake for 15 seconds exactly, every time.");
        assert_eq!(content.target_duration_secs, None);
    }

    #[test]
    fn plain_language_request_without_script_plans() {
        // Exact wave 21 UI repro: no `script:`, no "about" clause.
        let p = plan("Make a 20 second vertical workout video with captions");
        assert_eq!(p.template_id, "fitness-workout");
        assert_eq!(p.preset_id, "reels-1080");
        assert!(p.burn_captions);
        assert_eq!(p.target_duration_secs, Some(20.0));
        assert_eq!(p.script_source, "derived-from-request");
        assert!(p.warnings.iter().any(|w| w.contains("derived from your request")),
            "{:?}", p.warnings);
        assert!(!p.script.is_empty());
        assert!(p.project.validate().is_ok());
        assert!(p.project.scenes.len() >= 3);
        // Title is the template, not the instruction sentence.
        assert_eq!(p.project_name, "Fitness workout video");
    }

    #[test]
    fn unicode_before_marker_does_not_panic() {
        // 'İ' lowercases to two chars / more bytes; indices taken
        // from a lowercased copy used to slice the original at a
        // non-boundary and panic.
        let p = plan("\u{130}stanbul workout video, titled Morning Moves. Script: Warm up gently today. Then stretch slowly.");
        assert_eq!(p.script_source, "marker");
        assert!(p.script.starts_with("Warm up"), "{}", p.script);
        let q = plan("Make a video about \u{130}stanbul markets and old streets");
        assert_eq!(q.script_source, "derived-from-topic");
        assert!(q.script.contains("\u{130}stanbul"), "{}", q.script);
    }

    #[test]
    fn oversized_request_and_overrides_refuse() {
        let huge = format!("Make a workout video. Script: {}", "word ".repeat(30_000));
        assert!(plan_from_request(&huge, &RequestOverrides::default()).is_err());
        let bad_lang = RequestOverrides {
            language: Some("en\r\nInjected".into()), ..Default::default()
        };
        assert!(plan_from_request("a video about something nice today", &bad_lang).is_err());
    }
}
