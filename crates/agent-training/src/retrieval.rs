//! Deterministic retrieval over the routing training set.
//! Token overlap with a curated synonym lexicon (part of the trained
//! pack). No embeddings, no model calls: fully offline and testable.

use crate::routing::RoutingExample;
use std::collections::BTreeSet;

const STOP: &[&str] = &["the","a","an","for","of","to","in","on","and","or","with","this","that","my","me","is","are","it","about","from","into","please","show","give","make","check","not","no","do","only","whole","new"];

/// Light plural stemming. Words whose final 's' is not a plural
/// marker must survive intact: "news" (a section name) stemmed to
/// "new" was unrecognisable as the section, and "status" ->
/// "statu" never matched the lexicon's "status" output. The
/// -ss/-us/-is endings (business, status, analysis) are likewise
/// not plurals.
fn stem(tok: &str) -> String {
    if tok == "news" || tok.ends_with("ss") || tok.ends_with("us") || tok.ends_with("is") {
        tok.to_string()
    } else if tok.len() > 3 && tok.ends_with("ies") {
        // retries -> retry, stories -> story (not "retrie").
        format!("{}y", &tok[..tok.len() - 3])
    } else {
        tok.trim_end_matches('s').to_string()
    }
}

pub fn tokens(text: &str) -> BTreeSet<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| t.len() > 2 && !STOP.contains(t))
        .map(stem)
        .collect()
}

/// Curated lexicon: request vocabulary -> canonical training vocabulary.
fn synonyms(tok: &str) -> &[&str] {
    match tok {
        "film" | "clip" | "promo" | "trailer" | "tutorial" | "explainer" | "documentary" | "footage" | "render" | "storyboard" | "localise" | "localize" | "cut" | "title" | "scene" => &["video"],
        "patch" | "parser" | "panic" | "module" | "benchmark" | "regression" | "validation" | "helper" | "port" => &["code", "test"],
        "digest" | "headline" | "wire" | "briefing" | "stale" | "freshness" | "feed" => &["news", "feed"],
        "leaked" | "exposed" | "credential" | "audit" | "finding" | "remediation" | "misconfiguration" | "secret" => &["scanner", "scan"],
        "channel" | "fraud" | "scammer" | "moderation" | "join" | "group" => &["telegram"],
        "cheapest" | "token" | "ceiling" | "summarisation" | "summarization" => &["gateway", "budget", "model"],
        "transcript" | "lecture" | "recording" | "subtitle" | "dubbed" | "dub" | "silence" | "podcast" | "loudness" | "duck" => &["media", "caption"],
        // Key is the stemmed form: tokens("refuses") == "refuse".
        "browser" | "tab" | "snapshot" | "site" | "refuse" | "refusal" => &["website"],
        "migration" | "dependent" | "checkpoint" | "deleting" | "approval" | "retry" | "escalate" | "evidence" => &["orchestration", "verify"],
        "health" | "section" | "monitor" | "diagnose" | "overview" => &["core", "status", "monitor"],
        // Persian request-data lexicon -> canonical training vocabulary.
        // (Data only; product strings stay English-only.)
        #[cfg(feature = "fa-training-data")]
        "ویدیو" | "فیلم" => &["video"],
        #[cfg(feature = "fa-training-data")]
        "برنامه" | "کد" | "خطای" | "خطا" => &["code"],
        #[cfg(feature = "fa-training-data")]
        // "feed", not "feeds": tokens() stems example text to
        // "feed", so a "feeds" synonym could never match.
        "خبر" | "خبرهای" | "منبع" | "منابع" => &["news", "feed"],
        #[cfg(feature = "fa-training-data")]
        "رمز" | "کلید" | "افشاشده" | "امنیتی" => &["scanner", "scan"],
        #[cfg(feature = "fa-training-data")]
        "تلگرام" | "کانال" | "ربات" | "گروه" => &["telegram"],
        #[cfg(feature = "fa-training-data")]
        "مدل" | "توکن" | "هزینه" => &["gateway", "model", "budget"],
        #[cfg(feature = "fa-training-data")]
        "زیرنویس" | "صدا" | "صدای" | "صوتی" => &["media", "caption"],
        #[cfg(feature = "fa-training-data")]
        "سایت" | "مرورگر" | "برگه" => &["website"],
        #[cfg(feature = "fa-training-data")]
        "مرحله" | "تأیید" | "ذخیره" => &["orchestration", "verify"],
        #[cfg(feature = "fa-training-data")]
        "سیستم" | "وضعیت" | "ابزار" | "ابزارها" => &["core", "status"],
        _ => &[],
    }
}

pub fn expanded_tokens(text: &str) -> BTreeSet<String> {
    let mut out = tokens(text);
    for t in tokens(text) {
        for s in synonyms(&t) { out.insert(s.to_string()); }
    }
    out
}

fn score(query: &BTreeSet<String>, negated: &BTreeSet<&str>, e: &RoutingExample) -> i64 {
    let req = tokens(&e.request);
    let plan = tokens(&e.plan.join(" "));
    let mut s: i64 = 0;
    // Exact request-token match dominates. Plan/skill/section-name
    // bonuses are capped (wave 12): uncapped, every example of a
    // section whose name a synonym produced scored alike, and three
    // uniform rival rows outvoted one exact boundary match.
    let mut plan_bonus = 0;
    let mut skill_bonus = 0;
    for q in query {
        if req.contains(q) { s += 3; }
        if *q == e.section { s += 2; }
        if plan.contains(q) && plan_bonus < 3 { s += 1; plan_bonus += 1; }
        if e.skills.iter().any(|sk| sk.contains(q.as_str())) && skill_bonus < 2 {
            s += 1; skill_bonus += 1;
        }
    }
    // Wave-12 mode weight: hard / error-driven exemplars are the
    // boundary teachers, so they win ties against plain positives.
    if s > 0 {
        // Clamp to the validated weight range (routing::
        // validate_examples): an unvalidated +inf weight overflowed
        // the i64 score, and NaN must stay neutral, not propagate.
        let weight = if e.weight.is_nan() { 1.0 } else { e.weight.clamp(0.1, 3.0) };
        s += ((weight - 1.0) * 3.0).round() as i64;
    }
    // Negated rival section: strong penalty, never route there on
    // vocabulary alone.
    if negated.contains(e.section.as_str()) {
        s -= 12;
    }
    s
}

/// Top-k examples with scores, deterministic tie-break by id.
pub fn retrieve_scored<'a>(request: &str, examples: &'a [RoutingExample], k: usize)
    -> Vec<(i64, &'a RoutingExample)>
{
    let q = expanded_tokens(request);
    let negated = negated_sections(request);
    let mut scored: Vec<(i64, &RoutingExample)> = examples.iter()
        .map(|e| (score(&q, &negated, e), e))
        .filter(|(s, _)| *s > 0)
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.id.cmp(&b.1.id)));
    scored.into_iter().take(k).collect()
}

/// Top-k examples for a request, deterministic tie-break by id.
pub fn retrieve<'a>(request: &str, examples: &'a [RoutingExample], k: usize) -> Vec<&'a RoutingExample> {
    retrieve_scored(request, examples, k).into_iter().map(|(_, e)| e).collect()
}

/// Sections explicitly negated in the request ("not a telegram post",
/// "do not write code", fa negation words). Hard-negative training
/// rows name a rival section this way; retrieval must not route to
/// the negated rival just because its vocabulary appears.
fn is_negation_word(tok: &str) -> bool {
    if ["not", "no", "without"].contains(&tok) {
        return true;
    }
    #[cfg(feature = "fa-training-data")]
    if ["نه", "بدون"].contains(&tok) {
        return true;
    }
    false
}

pub fn negated_sections(request: &str) -> BTreeSet<&'static str> {
    fn keyword_section(tok: &str) -> Option<&'static str> {
        Some(match tok {
            // Plural rival names negate too ("no videos, ..."):
            // raw tokens reach here unstemmed.
            "video" | "videos" | "film" | "films" | "movie" | "movies"
            | "clip" | "clips" => "video",
            "code" | "program" | "programs" | "application" | "applications" => "code",
            "news" | "reporting" | "stories" => "news",
            "scanner" | "scanners" | "security" | "scan" | "scans" => "scanner",
            "telegram" | "channel" | "channels" => "telegram",
            "gateway" | "gateways" | "provider" | "providers" => "gateway",
            "media" | "caption" | "captions" | "audio" => "media",
            "website" | "websites" | "site" | "sites" | "browser" | "browsers" => "website",
            "orchestration" | "workflow" | "workflows" => "orchestration",
            "status" | "core" | "monitor" | "monitors" => "core",
            // Persian rival keywords (request DATA only), matching
            // the fa negation words in is_negation_word; without
            // these a fa hard negative negated nothing.
            #[cfg(feature = "fa-training-data")]
            "ویدیو" | "فیلم" => "video",
            #[cfg(feature = "fa-training-data")]
            "کد" | "برنامه" => "code",
            #[cfg(feature = "fa-training-data")]
            "خبر" | "خبرها" | "خبرهای" => "news",
            #[cfg(feature = "fa-training-data")]
            "رمز" | "کلید" => "scanner",
            #[cfg(feature = "fa-training-data")]
            "تلگرام" | "کانال" => "telegram",
            #[cfg(feature = "fa-training-data")]
            "مدل" => "gateway",
            #[cfg(feature = "fa-training-data")]
            "زیرنویس" | "صدا" => "media",
            #[cfg(feature = "fa-training-data")]
            "سایت" | "مرورگر" => "website",
            #[cfg(feature = "fa-training-data")]
            "وضعیت" | "سیستم" => "core",
            _ => return None,
        })
    }
    // Clause punctuation stays as a sentinel token: "no scanner,
    // telegram analytics" negates only the scanner, and "not a
    // problem, show telegram" negates nothing -- dropping the
    // comma made the positive clause look like part of the
    // negated noun phrase.
    const BOUNDARY: &str = "\u{0}";
    let mut toks: Vec<String> = Vec::new();
    let mut current = String::new();
    for c in request.to_lowercase().chars() {
        if c.is_alphanumeric() {
            current.push(c);
        } else {
            if !current.is_empty() {
                toks.push(std::mem::take(&mut current));
            }
            if matches!(c, ',' | ';' | ':' | '.' | '!' | '?' | '(' | ')' | '\n') {
                toks.push(BOUNDARY.to_string());
            }
        }
    }
    if !current.is_empty() {
        toks.push(current);
    }
    let mut out = BTreeSet::new();
    for (i, tok) in toks.iter().enumerate() {
        // "do not <verb> ..." is an imperative about the true task,
        // not a negated rival section, so it is excluded. "never"
        // is excluded too: "never a second browser" states the
        // website rule itself. A rival is negated only in the
        // "not a/an/the/one <rival>" or "not/no <rival>" shapes.
        let imperative = i > 0 && toks[i - 1] == "do";
        let article_shape = toks.get(i + 1)
            .map(|t| ["a", "an", "the", "one"].contains(&t.as_str()))
            .unwrap_or(false);
        let immediate = toks.get(i + 1)
            .map(|t| keyword_section(t).is_some())
            .unwrap_or(false);
        if !imperative
            && is_negation_word(tok)
            && (article_shape || immediate)
        {
            // Only the negated noun phrase: the first rival
            // keyword, plus rivals conjoined with or/and ("not
            // video or audio"). A second unconjoined keyword, or
            // anything past a clause boundary, is the positive
            // task that follows ("no scanner, telegram analytics"
            // negated both before).
            let mut found = false;
            let mut conjoined = false;
            for next in toks.iter().skip(i + 1).take(4) {
                if next == BOUNDARY {
                    break;
                }
                match keyword_section(next) {
                    Some(section) if !found || conjoined => {
                        out.insert(section);
                        found = true;
                        conjoined = false;
                    }
                    Some(_) => break,
                    None if found && ["or", "and"].contains(&next.as_str()) => {
                        conjoined = true;
                    }
                    None if found => break,
                    None => {}
                }
            }
        }
    }
    out
}
