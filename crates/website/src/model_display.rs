//! Clean human display names for website models.
//!
//! Internal model identity codes from MaxRouter's
//! `model-identity.mjs` — scoped `ui2-<32 hex>`, legacy
//! `ui-<32 hex>`, catalogue `scope2-<32 hex>` — are identity
//! plumbing, never UI text. This layer is the only thing a UI /
//! model list should render: it derives a clean label from the
//! site plus the *visible* picker label, strips bidi/control/
//! zero-width spoofing characters, and falls back to a clean
//! generic label (`"Arena model"`) whenever the visible label is
//! missing, a placeholder, or itself an internal code. The
//! internal id is accepted only so callers can pass the whole row;
//! it is never copied into the output, not even partially.
//!
//! COORDINATOR NOTE (wave 3, lane 2): this file is temporarily
//! wired through `drivers.rs`
//! (`#[path = "model_display.rs"] pub mod model_display;`) because
//! lane 2 must not edit `lib.rs`. Hoisting it to
//! `pub mod model_display;` in `lib.rs` and deleting the
//! `#[path]` include in `drivers.rs` is a mechanical follow-up;
//! until then it is reachable as `crate::drivers::model_display`.

/// Longest display label rendered; longer visible labels are
/// truncated on a char boundary with an ellipsis rather than
/// leaking an unbounded page string into the UI.
pub const MAX_DISPLAY_CHARS: usize = 120;

/// Site id -> clean site label, MaxRouter's eight sites. Unknown
/// sites get the generic fallback, never the raw id if it looks
/// like an internal code.
pub fn site_display_label(site_id: &str) -> &'static str {
    match site_id.trim().to_ascii_lowercase().as_str() {
        "duckai" => "Duck.ai",
        "gemma" => "Gemma AI",
        "deepseek" => "DeepSeek Chat",
        "g4f" => "G4F Chat",
        "askai" => "AskAI.free",
        "t3-chat" => "T3 Chat",
        "infinall" => "Infinall",
        "arena" => "Arena",
        _ => "Website",
    }
}

/// True for MaxRouter internal identity codes (`ui2-…`, legacy
/// `ui-…`, `scope2-…` with a 32-hex digest) and for bare
/// 32/64-hex digests. Such strings must never reach the UI.
pub fn is_internal_model_code(raw: &str) -> bool {
    let s = raw.trim();
    let lower = s.to_ascii_lowercase();
    // Separator variants are the same plumbing (wave 15):
    // `ui2.<hex>`, `ui2: <hex>`, `scope2/<hex>` must not render
    // just because the picker glued the code with other glue.
    for base in ["scope2", "ui2", "ui"] {
        if let Some(rest) = lower.strip_prefix(base) {
            let rest = rest.trim_start_matches(['-', '_', '.', ':', '/', ' ']);
            if rest.len() >= 32 && rest.bytes().all(|b| b.is_ascii_hexdigit()) {
                return true;
            }
        }
    }
    (s.len() == 32 || s.len() == 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// DeepSeek's four reviewed toggle-combination values
/// (`deepseek-driver.mjs` `DEEPSEEK_MODES`) mapped to their human
/// names. The raw value is an internal code and must not render;
/// the name is the visible identity. Returns `None` for any other
/// value — a forged fifth combination gets no invented name.
pub fn deepseek_mode_display_name(value: &str) -> Option<&'static str> {
    match value.trim() {
        "deepseek-chat:search-on+deepthink-off" => Some("DeepSeek Chat (Search on)"),
        "deepseek-chat:search-on+deepthink-on" => Some("DeepSeek Chat (DeepThink + Search)"),
        "deepseek-chat:search-off+deepthink-on" => Some("DeepSeek Chat (DeepThink)"),
        "deepseek-chat:search-off+deepthink-off" => Some("DeepSeek Chat (Search off)"),
        _ => None,
    }
}

fn is_spoofing_char(c: char) -> bool {
    matches!(c,
        '\u{0000}'..='\u{001f}'   // C0 controls
        | '\u{007f}'..='\u{009f}' // DEL + C1 controls
        | '\u{061c}'              // Arabic letter mark
        | '\u{200b}'..='\u{200f}' // zero-width + bidi marks
        | '\u{202a}'..='\u{202e}' // bidi embedding/override
        | '\u{2060}'..='\u{2069}' // word joiner + bidi isolates
        | '\u{feff}'              // BOM / zero-width no-break space
        | '\u{00ad}'              // soft hyphen
        | '\u{034f}'              // combining grapheme joiner
        | '\u{115f}' | '\u{1160}' // Hangul fillers
        | '\u{17b4}' | '\u{17b5}' // Khmer inherent aq/aa
        | '\u{180e}'              // Mongolian vowel separator
        | '\u{3164}'              // Hangul filler (visible blank)
        | '\u{ffa0}'              // halfwidth Hangul filler
        | '\u{fff0}'..='\u{fff8}' // specials / interlinear annotation
        | '\u{e0001}'             // language tag
        | '\u{e0020}'..='\u{e007f}' // tag characters
        | '\u{fe00}'..='\u{fe0f}'   // variation selectors
        | '\u{e0100}'..='\u{e01ef}' // variation selectors supplement
    )
}

/// Placeholder trigger text is the absence of a selection, never a
/// model name (MaxRouter `isPlaceholderModelLabel`, core set).
fn is_placeholder_label(cleaned: &str) -> bool {
    // Hyphen/underscore spellings are the same placeholder
    // (wave 15): "select-a-model" is chrome, not a model name.
    let key = cleaned
        .trim_end_matches(['.', '…', ':', ';', '!'])
        .trim()
        .to_ascii_lowercase()
        .replace(['-', '_'], " ");
    let key = key.split_whitespace().collect::<Vec<_>>().join(" ");
    if !key.chars().any(|c| c.is_alphanumeric()) {
        return true;
    }
    matches!(
        key.as_str(),
        "model"
            | "models"
            | "select model"
            | "select a model"
            | "choose model"
            | "choose a model"
            | "pick model"
            | "pick a model"
            | "no model"
            | "no model selected"
            | "model not selected"
            | "unknown"
            | "unknown model"
            | "model unknown"
            | "loading"
            | "loading model"
            | "loading models"
            | "none"
            | "n/a"
            | "current"
    )
}

/// Clean one visible picker label for display. Returns `None`
/// when nothing honest remains: empty, placeholder, or an internal
/// identity code. Bidi/control/zero-width characters are stripped
/// (display layer only — identity validation upstream rejects
/// such labels outright; here we merely refuse to render spoofing
/// controls), whitespace is collapsed, and over-long labels are
/// truncated with an ellipsis.
/// Remove internal identity codes embedded inside an otherwise
/// visible label (`"Claude ui2-<32hex>"` -> `"Claude"`): a code must
/// not leak just because the picker glued it to a real name.
fn strip_embedded_internal_codes(text: &str) -> String {
    let mut out = text.to_string();
    for base in ["scope2", "ui2", "ui"] {
        // Keep searching past a short lookalike ("ui-short ..."):
        // a real code later in the label must still be stripped,
        // even glued to punctuation ("Claude:ui2-<32hex>") or with
        // separator variants ("Claude ui2.<hex>", "GPT-5 ui2 <hex>"
        // — wave 15: the bare-hex pass alone left a stray "ui2"
        // token rendering as part of the name).
        let mut from = 0usize;
        loop {
            // Case-insensitive search; ASCII base, so byte
            // indices in the lowercased copy match the original.
            let lower = out.to_ascii_lowercase();
            let Some(rel) = lower[from..].find(base) else { break };
            let start = from + rel;
            // Word boundary before the base: "xui2-…" is a name
            // fragment, not the plumbing prefix (its hex run is
            // still removed by the bare-hex pass below).
            let boundary = start == 0
                || !out[..start].chars().last().is_some_and(|c| c.is_alphanumeric());
            let rest = &out[start + base.len()..];
            let sep_len = rest
                .bytes()
                .take_while(|b| matches!(b, b'-' | b'_' | b'.' | b':' | b'/' | b' '))
                .count();
            let hex_len = rest[sep_len..]
                .bytes()
                .take_while(|b| b.is_ascii_hexdigit())
                .count();
            if boundary && sep_len >= 1 && hex_len >= 32 {
                out.replace_range(start..start + base.len() + sep_len + hex_len, " ");
                from = start;
            } else {
                from = start + base.len();
            }
            if from >= out.len() {
                break;
            }
        }
    }
    // Bare hex digests glued to a real name by punctuation
    // ("Claude:<32hex>") are plumbing too (wave 11): remove any
    // run of 32+ hex chars, keeping the honest name around it.
    {
        let mut cleaned = String::with_capacity(out.len());
        let chars: Vec<char> = out.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            if chars[i].is_ascii_hexdigit() {
                let start = i;
                while i < chars.len() && chars[i].is_ascii_hexdigit() {
                    i += 1;
                }
                if i - start >= 32 {
                    cleaned.push(' ');
                } else {
                    cleaned.extend(&chars[start..i]);
                }
            } else {
                cleaned.push(chars[i]);
                i += 1;
            }
        }
        out = cleaned;
    }
    // Bare plumbing tokens glued to a real name ("Claude <32hex>",
    // "GPT-5 550e8400-…", "Model https://…", "Model a@b.co") are
    // removed token-wise; the honest name around them survives.
    out.split_whitespace()
        .filter(|token| {
            let t = token.trim_matches([
                '(', ')', '[', ']', ',', ';', '|', '·', ':', '.', '<', '>', '"', '\'', '{', '}',
            ]);
            !is_internal_model_code(t) && !looks_like_plumbing(t)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// UUIDs, URLs, e-mails and secret-shaped tokens are
/// plumbing/identity, never model names (wave 16: an API key or
/// bearer token glued into a picker label must not render in a
/// model list or monitor).
fn looks_like_plumbing(cleaned: &str) -> bool {
    let lower = cleaned.to_ascii_lowercase();
    // Known credential prefixes (OpenAI/Anthropic-style sk-,
    // GitHub, AWS, Slack, Google API, Stripe-style live keys).
    for prefix in [
        "sk-", "sk_live_", "rk_live_", "ghp_", "gho_", "ghu_", "ghs_", "ghr_",
        "github_pat_", "akia", "xoxb-", "xoxp-", "xoxa-", "aiza", "bearer ",
        "-----begin",
    ] {
        if lower.starts_with(prefix) {
            return true;
        }
    }
    // JWT shape: three base64url segments, header starts eyJ.
    if lower.starts_with("eyj") && cleaned.matches('.').count() == 2 {
        return true;
    }
    // Long opaque token: 40+ chars of token alphabet with both
    // letters and digits and no spaces is a credential/digest,
    // not a human model name.
    if cleaned.len() >= 40
        && !cleaned.contains(' ')
        && cleaned
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && cleaned.bytes().any(|b| b.is_ascii_alphabetic())
        && cleaned.bytes().any(|b| b.is_ascii_digit())
    {
        return true;
    }
    if lower.contains("://") || lower.starts_with("www.") {
        return true;
    }
    if cleaned.contains('@') && cleaned.contains('.') && !cleaned.contains(' ') {
        return true;
    }
    let parts: Vec<&str> = cleaned.split('-').collect();
    parts.len() == 5
        && [8usize, 4, 4, 4, 12]
            .iter()
            .zip(&parts)
            .all(|(len, part)| part.len() == *len && part.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn clean_visible_label(raw: &str) -> Option<String> {
    // Bounded input (wave 16): a picker label is a name, not a
    // document. Processing is capped to the first screenful so
    // a hostile page cannot make cleaning quadratic; the
    // rendered label is capped at MAX_DISPLAY_CHARS anyway.
    let raw_owned: String;
    let raw = if raw.chars().count() > 2048 {
        raw_owned = raw.chars().take(2048).collect();
        &raw_owned
    } else {
        raw
    };
    if is_internal_model_code(raw) {
        return None;
    }
    if let Some(name) = deepseek_mode_display_name(raw) {
        return Some(name.to_string());
    }
    // Picker rows often render "Name\n<description or badge>" as one
    // innerText. The name is the first line; a following line that
    // starts with a version digit is part of a wrapped name and is
    // kept, anything else is description/badge, not name.
    let mut lines = raw.lines().map(str::trim).filter(|l| !l.is_empty());
    let first_line = lines.next().unwrap_or("");
    let second_line = lines.next().unwrap_or("");
    let effective: String = if is_placeholder_label(first_line) && !second_line.is_empty() {
        // "Select a model\nGPT-5": the placeholder is chrome, the
        // following line is the name.
        second_line.to_string()
    } else if second_line.chars().next().is_some_and(|c| c.is_ascii_digit())
        && !is_placeholder_label(first_line)
    {
        // Wrapped name ("GPT\n5.4 Turbo\n<description>"): the name
        // is two lines; a third line is description, not name.
        format!("{first_line} {second_line}")
    } else if !is_placeholder_label(first_line) {
        first_line.to_string()
    } else {
        raw.to_string()
    };
    // Label prefixes ("Model: GPT-5", "Current model — GPT-5")
    // are chrome around the name, not part of it.
    let mut effective = effective.trim().to_string();
    loop {
        let lower = effective.to_ascii_lowercase();
        let mut stripped_prefix = false;
        for prefix in [
            "current model", "selected model", "model",
        ] {
            if let Some(rest) = lower.strip_prefix(prefix) {
                // Chrome separators are "Model: X" / "Model - X";
                // a directly attached hyphen is part of a name
                // ("Model-5" is a model, not "5").
                let spaced = rest.starts_with(char::is_whitespace);
                let rest = rest.trim_start();
                let separator = if spaced {
                    rest.strip_prefix([':', '：', '-', '—', '|'])
                } else {
                    rest.strip_prefix([':', '：', '|'])
                };
                if let Some(name) = separator {
                    let name = name.trim();
                    if !name.is_empty() {
                        // Byte offset of `name` in the original:
                        // prefix/separators are ASCII, and `name`
                        // is a suffix of `rest`.
                        let offset = effective.len() - name.len();
                        effective = effective[offset..].to_string();
                        stripped_prefix = true;
                    }
                }
            }
            if stripped_prefix {
                break;
            }
        }
        if !stripped_prefix {
            break;
        }
    }
    // Spoofing characters come out FIRST (wave 11): a code split
    // by a zero-width joiner ("ui2-<ZWSP><hex>") must not
    // reassemble into a renderable internal code when the joiner
    // is stripped after code removal. Fullwidth ASCII folds to
    // ASCII for the same reason ("ｕｉ2-…" is the same plumbing).
    let despoofed: String = effective
        .chars()
        .filter(|c| !is_spoofing_char(*c))
        .map(|c| match c {
            '\u{ff01}'..='\u{ff5e}' => {
                char::from_u32(c as u32 - 0xfee0).unwrap_or(c)
            }
            '\u{3000}' => ' ',
            other => other,
        })
        .collect();
    let without_codes = strip_embedded_internal_codes(&despoofed);
    let stripped: String = without_codes
        .chars()
        .filter(|c| !is_spoofing_char(*c))
        // Lock/star/badge glyphs are availability decoration, not name.
        .filter(|c| !matches!(c, '🔒' | '🔓' | '⭐' | '★' | '✨' | '👑' | '💎'))
        .collect();
    let mut cleaned = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    // Trailing gate phrases are availability, not name
    // ("Model X (sign in required)" -> "Model X").
    loop {
        // Hyphen spellings ("sign-in required") are the same gate
        // phrase (wave 15); '-'/'_' -> ' ' keeps byte lengths, so
        // the cut offset still indexes `cleaned` exactly.
        let lower = cleaned.to_ascii_lowercase().replace(['-', '_'], " ");
        let trimmed = lower.trim_end_matches([')', ']', '.', ',', ';', ':']);
        let mut cut = None;
        for phrase in [
            "sign in required", "login required", "log in required",
            "quota exceeded", "guest quota exceeded",
            "requires sign in", "requires login", "requires log in",
        ] {
            if let Some(head) = trimmed.strip_suffix(phrase) {
                if !head.trim().is_empty() {
                    cut = Some(head.trim_end_matches([' ', '(', '[', '-', '·', '|']).len());
                }
            }
        }
        match cut {
            Some(len) => cleaned.truncate(len),
            None => break,
        }
    }
    // Trailing availability badge words are not part of the name
    // ("Model X (locked)" / "Model X Upgrade" -> "Model X"); the
    // availability itself is judged by classify_availability.
    loop {
        let trimmed = cleaned.trim_end_matches([')', ']', '.', ',', ';', ':']).trim_end();
        let last = trimmed.rsplit([' ', '(', '[']).next().unwrap_or("");
        if ["locked", "upgrade", "disabled"]
            .iter()
            .any(|badge| last.eq_ignore_ascii_case(badge))
            && trimmed.len() > last.len()
        {
            cleaned = trimmed[..trimmed.len() - last.len()]
                .trim_end_matches([' ', '(', '[', '-', '·', '|'])
                .to_string();
        } else {
            break;
        }
    }
    if looks_like_plumbing(&cleaned) {
        return None;
    }
    if cleaned.is_empty() || is_placeholder_label(&cleaned) || is_internal_model_code(&cleaned) {
        return None;
    }
    if cleaned.chars().count() > MAX_DISPLAY_CHARS {
        let mut out: String = cleaned.chars().take(MAX_DISPLAY_CHARS - 1).collect();
        out = out.trim_end().to_string();
        out.push('…');
        return Some(out);
    }
    Some(cleaned)
}

/// Arena router labels (MaxRouter `classifyModelLabel` Arena
/// rules): the word "router", a camel-case `…Router` suffix, an
/// Arena `-max` tier suffix, or the exact `Auto` label. These are
/// orchestrator-chosen and must be presented as such, never as a
/// named backend model.
pub fn is_router_display_label(site_id: &str, cleaned_label: &str) -> bool {
    let label = cleaned_label.trim();
    let lower = label.to_ascii_lowercase();
    let router_word = lower
        .split(|c: char| !c.is_alphanumeric())
        .any(|token| token == "router" || token == "routers" || token == "maxrouter");
    let camel_router = label
        .split(|c: char| !c.is_alphanumeric())
        .any(|token| token.len() > "Router".len() && token.ends_with("Router"));
    if router_word || camel_router {
        return true;
    }
    if site_id.trim().eq_ignore_ascii_case("arena") {
        if lower == "auto" {
            return true;
        }
        // `-max` / `_max` / ` max` tier suffix, optional trailing
        // punctuation, with an alphanumeric before the separator.
        let trimmed = lower.trim_end_matches([')', ']', '.', ',', ';', ':']);
        if let Some(head) = trimmed.strip_suffix("max") {
            let mut chars = head.chars().rev();
            if let (Some(sep), Some(before)) = (chars.next(), chars.next()) {
                if matches!(sep, '-' | '_' | ' ') && before.is_alphanumeric() {
                    return true;
                }
            }
        }
    }
    false
}

/// The one display name a UI/model list may render for a row.
///
/// - `visible_label`: the site's own picker label, if observed.
/// - `internal_id`: scoped identity (`ui2-…` etc.) — accepted for
///   caller convenience, **never** rendered, even when it is the
///   only thing supplied.
///
/// Result shape: `"<Site> · <visible label>"`, except when the
/// label already starts with the site label (DeepSeek mode names,
/// "Arena …" rows), where it stands alone. Router labels gain a
/// `"(site-chosen router)"` honesty suffix. Missing/placeholder/
/// internal-only labels fall back to `"<Site> model"`.
pub fn display_name(
    site_id: &str,
    visible_label: Option<&str>,
    internal_id: Option<&str>,
) -> String {
    let site = site_display_label(site_id);
    // The internal id is deliberately unused beyond this guard:
    // if a caller accidentally passes it as the visible label,
    // clean_visible_label rejects it and we fall back cleanly.
    let _ = internal_id;
    let Some(label) = visible_label.and_then(clean_visible_label) else {
        return format!("{site} model");
    };
    let router_suffix = if is_router_display_label(site_id, &label) {
        " (site-chosen router)"
    } else {
        ""
    };
    // The label stands alone only when it really carries the
    // site name (boundary after it), not merely its first letters
    // ("Arenaxyz" is not an "Arena ..." row).
    let lower_label = label.to_ascii_lowercase();
    let lower_site = site.to_ascii_lowercase();
    let carries_site = lower_label.strip_prefix(&lower_site).is_some_and(|rest| {
        rest.chars().next().is_none_or(|c| !c.is_alphanumeric())
    });
    if carries_site {
        format!("{label}{router_suffix}")
    } else {
        format!("{site} · {label}{router_suffix}")
    }
}

/// Display names for a whole catalogue, in order, with exact
/// duplicates removed (two rows a human cannot tell apart render
/// once; identity-level ambiguity is the catalogue layer's job,
/// not the display layer's). Internal codes never appear.
///
/// Input is capped like the discovery pass: only the first
/// [`MAX_DISCOVERY_ROWS`] rows are processed (the iterator is
/// not consumed past them), so a picker flood cannot make
/// cleaning/dedup unbounded or quadratic. Rows past the cap are
/// dropped, matching `discover_display_models` truncation
/// semantics (rows processed, not names returned).
pub fn display_names<'a>(
    site_id: &str,
    rows: impl IntoIterator<Item = (Option<&'a str>, Option<&'a str>)>,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    for (label, internal) in rows.into_iter().take(MAX_DISCOVERY_ROWS) {
        let name = display_name(site_id, label, internal);
        let key = display_dedup_key(&name);
        if !keys.contains(&key) {
            keys.push(key);
            out.push(name);
        }
    }
    out
}

/// Human-identity key for display dedup: case, punctuation and
/// spacing differences (`"Claude Sonnet 4.5"` vs `"claude-sonnet-4.5"`,
/// `"GPT-5"` vs `"GPT 5"`) are one row to a human. Digits/letters are
/// kept, so `GPT-5` and `GPT-5.4` never merge.
pub fn display_dedup_key(display: &str) -> String {
    display
        .to_ascii_lowercase()
        .chars()
        .map(|c| match c {
            '\u{64a}' => '\u{6cc}',
            '\u{643}' => '\u{6a9}',
            '\u{629}' => '\u{647}',
            other => other,
        })
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Whether a discovered row may be offered for selection. Locked /
/// upgrade / disabled rows are filtered out of the selectable list
/// (never silently substituted with another model); they are still
/// reported, with a clean name and English reason, in the discovery
/// report so the UI can explain instead of hiding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelAvailability {
    Selectable,
    Locked,
    UpgradeRequired,
    Disabled,
    /// Row needs a manual sign-in in the same tab (wave 9).
    LoginRequired,
    /// Guest/usage quota for this row is exhausted (wave 9).
    QuotaExhausted,
}

impl ModelAvailability {
    pub fn is_selectable(&self) -> bool {
        matches!(self, ModelAvailability::Selectable)
    }
    /// Legacy name kept for API compatibility; the shipped product
    /// is English-only, so this returns the English reason.
    pub fn reason_fa(&self) -> &'static str {
        self.reason_en()
    }
    pub fn reason_en(&self) -> &'static str {
        match self {
            ModelAvailability::Selectable => "Selectable.",
            ModelAvailability::Locked => "This model is locked and is not selectable; no substitute is offered.",
            ModelAvailability::UpgradeRequired => "This model requires an upgrade/subscription and is not selectable.",
            ModelAvailability::Disabled => "This model is disabled/unavailable and is not selectable.",
            ModelAvailability::LoginRequired => "This model requires manual sign-in in the same tab and is not selectable until then.",
            ModelAvailability::QuotaExhausted => "This model's quota is exhausted and it is not selectable; no substitute is offered.",
        }
    }
}

fn tokens_of(text: &str) -> Vec<String> {
    text.to_ascii_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(str::to_string)
        .collect()
}

/// Judge availability from the visible label plus an optional badge /
/// hint text from the picker row. Conservative whole-token rules: a
/// model merely *named* "… Pro" / "… Plus" / "Upgraded …" stays
/// selectable; only explicit lock/upgrade/disabled signals filter it.
pub fn classify_availability(label: &str, badge: Option<&str>) -> ModelAvailability {
    let combined = match badge {
        Some(b) => format!("{label} {b}"),
        None => label.to_string(),
    };
    let lower: String = combined
        .to_ascii_lowercase()
        .chars()
        .map(|c| match c {
            '\u{64a}' => '\u{6cc}',
            '\u{643}' => '\u{6a9}',
            '\u{629}' => '\u{647}',
            '\u{200c}' => ' ',
            // Hyphen spellings match the same gate phrases
            // (wave 15): "sign-in required" is LoginRequired.
            '-' | '_' => ' ',
            other => other,
        })
        .collect();
    let tokens = tokens_of(&lower);
    let has = |word: &str| tokens.iter().any(|t| t == word);
    if has("locked") || combined.contains('🔒') {
        return ModelAvailability::Locked;
    }
    if has("disabled") || has("unavailable") || lower.contains("coming soon") {
        return ModelAvailability::Disabled;
    }
    if [
        "sign in required", "login required", "log in required",
        "requires sign in", "requires login", "requires log in",
        "sign in to use", "log in to use",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
    {
        return ModelAvailability::LoginRequired;
    }
    if [
        "quota exceeded", "quota exhausted", "guest quota",
        "out of messages", "out of credits", "limit reached",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase))
    {
        return ModelAvailability::QuotaExhausted;
    }
    let upgrade_phrase = [
        "upgrade to", "requires pro", "requires premium", "requires plus",
        "requires subscription", "requires upgrade", "pro only", "premium only",
        "plus only", "paid plan", "subscription required",
    ]
    .iter()
    .any(|phrase| lower.contains(phrase));
    // A bare trailing "Upgrade" badge token (or one in the badge
    // text) filters; "Upgrade" as a leading name word ("Upgrade
    // Assistant") and "Upgraded" do not.
    let badge_tokens = badge.map(tokens_of).unwrap_or_default();
    let trailing_upgrade = tokens.last().is_some_and(|t| t == "upgrade")
        || badge_tokens.iter().any(|t| t == "upgrade");
    if upgrade_phrase || trailing_upgrade {
        return ModelAvailability::UpgradeRequired;
    }
    ModelAvailability::Selectable
}

pub fn is_selectable_label(label: &str, badge: Option<&str>) -> bool {
    classify_availability(label, badge).is_selectable()
}

/// One raw discovered picker row. `internal_id` is identity plumbing
/// and is never rendered; `badge` is row decoration (lock/upgrade…).
#[derive(Debug, Clone, Copy, Default)]
pub struct DiscoveredRow<'a> {
    pub visible_label: Option<&'a str>,
    pub internal_id: Option<&'a str>,
    pub badge: Option<&'a str>,
}

/// Clean outcome for one site's model discovery.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    /// Clean display names Ali may actually pick, discovery order.
    pub selectable: Vec<String>,
    /// Locked/upgrade/disabled rows: clean name + why, never offered.
    pub excluded: Vec<(String, ModelAvailability)>,
    pub duplicates_removed: usize,
    /// Rows with no honest visible name (placeholder/internal-only):
    /// counted, never rendered as a fake generic model more than once
    /// and never with an internal code.
    pub unnamed_rows: usize,
    /// Rows beyond the catalogue bound that were not processed
    /// (wave 11): a picker flood is reported, never processed
    /// quadratically or rendered.
    pub rows_truncated: usize,
}

/// Picker rows processed per discovery pass; mirrors the driver
/// catalogue bound (`MAX_MODEL_ENTRIES`).
pub const MAX_DISCOVERY_ROWS: usize = 512;

/// Full discovery cleanliness pass: strip internal codes, drop
/// placeholders, dedupe by human identity, filter locked/upgrade/
/// disabled rows out of the selectable list (reporting them), and
/// keep at most one generic `"<Site> model"` fallback row.
pub fn discover_display_models<'a>(
    site_id: &str,
    rows: impl IntoIterator<Item = DiscoveredRow<'a>>,
) -> DiscoveryReport {
    let mut report = DiscoveryReport::default();
    let mut seen_keys: Vec<String> = Vec::new();
    let mut fallback_used = false;
    for (index, row) in rows.into_iter().enumerate() {
        if index >= MAX_DISCOVERY_ROWS {
            report.rows_truncated += 1;
            continue;
        }
        let label = row.visible_label.unwrap_or("");
        let availability = classify_availability(label, row.badge);
        let cleaned = row.visible_label.and_then(clean_visible_label);
        if cleaned.is_none() {
            report.unnamed_rows += 1;
            if availability.is_selectable() && !fallback_used {
                fallback_used = true;
                let name = display_name(site_id, None, row.internal_id);
                seen_keys.push(display_dedup_key(&name));
                report.selectable.push(name);
            } else if !availability.is_selectable() {
                // One generic excluded row per availability kind,
                // not one per unnamed row.
                let name = display_name(site_id, None, row.internal_id);
                if !report
                    .excluded
                    .iter()
                    .any(|(n, a)| *n == name && *a == availability)
                {
                    report.excluded.push((name, availability));
                } else {
                    report.duplicates_removed += 1;
                }
            }
            continue;
        }
        let name = display_name(site_id, row.visible_label, row.internal_id);
        let key = display_dedup_key(&name);
        if seen_keys.contains(&key) {
            // A selectable row must not stay hidden behind an
            // earlier locked/upgrade duplicate of the same human
            // name: promote it, drop the excluded entry.
            if availability.is_selectable() {
                if let Some(at) = report
                    .excluded
                    .iter()
                    .position(|(n, _)| display_dedup_key(n) == key)
                {
                    report.excluded.remove(at);
                    report.selectable.push(name);
                    continue;
                }
            }
            report.duplicates_removed += 1;
            continue;
        }
        seen_keys.push(key);
        if availability.is_selectable() {
            report.selectable.push(name);
        } else {
            report.excluded.push((name, availability));
        }
    }
    report
}

/// Natural ordering for display lists (`GPT-5` before `GPT-10`,
/// `4.5` before `4.10` is NOT assumed — dotted versions compare
/// segment-wise numerically, which is what pickers show).
pub fn sort_display_names(names: &mut [String]) {
    names.sort_by(|a, b| natural_cmp(&a.to_ascii_lowercase(), &b.to_ascii_lowercase()));
}

fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek(), bi.peek()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                // Digit runs compare by trimmed length, then
                // lexically: exact at any magnitude, no saturation.
                let run = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut digits = String::new();
                    while let Some(c) = it.peek() {
                        if c.is_ascii_digit() {
                            digits.push(*c);
                            it.next();
                        } else {
                            break;
                        }
                    }
                    digits.trim_start_matches('0').to_string()
                };
                let (na, nb) = (run(&mut ai), run(&mut bi));
                match na.len().cmp(&nb.len()).then_with(|| na.cmp(&nb)) {
                    std::cmp::Ordering::Equal => continue,
                    other => return other,
                }
            }
            (Some(x), Some(y)) => match x.cmp(y) {
                std::cmp::Ordering::Equal => {
                    ai.next();
                    bi.next();
                }
                other => return other,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UI2: &str = "ui2-0123456789abcdef0123456789abcdef";
    const UI1: &str = "ui-0123456789abcdef0123456789abcdef";
    const SCOPE2: &str = "scope2-0123456789abcdef0123456789abcdef";

    #[test]
    fn internal_codes_are_recognised() {
        assert!(is_internal_model_code(UI2));
        assert!(is_internal_model_code(UI1));
        assert!(is_internal_model_code(SCOPE2));
        assert!(is_internal_model_code("0123456789abcdef0123456789abcdef"));
        assert!(!is_internal_model_code("ui2-not-a-hash"));
        assert!(!is_internal_model_code("claude-sonnet-4.5"));
        assert!(!is_internal_model_code("GPT-5.4 Mini"));
    }

    #[test]
    fn ui2_never_leaks_to_display() {
        // Internal id only: clean generic fallback, no hash fragment.
        let name = display_name("arena", None, Some(UI2));
        assert_eq!(name, "Arena model");
        assert!(!name.contains("ui2-"));
        assert!(!name.contains("0123456789abcdef"));
        // Internal code passed as the visible label by mistake.
        assert_eq!(display_name("arena", Some(UI2), Some(UI2)), "Arena model");
        assert_eq!(display_name("g4f", Some(UI1), None), "G4F Chat model");
        assert_eq!(display_name("t3-chat", Some(SCOPE2), None), "T3 Chat model");
        assert_eq!(clean_visible_label(UI2), None);
    }

    #[test]
    fn visible_label_is_prefixed_with_site() {
        assert_eq!(
            display_name("arena", Some("claude-sonnet-4.5"), Some(UI2)),
            "Arena · claude-sonnet-4.5"
        );
        assert_eq!(display_name("duckai", Some("GPT-5"), None), "Duck.ai · GPT-5");
        // Label already carrying the site name stands alone.
        assert_eq!(
            display_name("deepseek", Some("DeepSeek Chat (Search on)"), Some(UI2)),
            "DeepSeek Chat (Search on)"
        );
        assert_eq!(display_name("unknown-site", Some("Model X"), None), "Website · Model X");
        assert_eq!(display_name("unknown-site", None, Some(UI2)), "Website model");
    }

    #[test]
    fn deepseek_internal_values_render_as_mode_names() {
        assert_eq!(
            display_name("deepseek", Some("deepseek-chat:search-on+deepthink-on"), Some(UI2)),
            "DeepSeek Chat (DeepThink + Search)"
        );
        // A forged fifth combination gets no invented name.
        assert_eq!(
            deepseek_mode_display_name("deepseek-chat:search-on+deepthink-maybe"),
            None
        );
    }

    #[test]
    fn bidi_and_control_chars_are_stripped() {
        let spoofed = "claude\u{202e}evil\u{2066}-sonnet\u{200b}\u{0007} 4.5";
        let cleaned = clean_visible_label(spoofed).unwrap();
        assert_eq!(cleaned, "claudeevil-sonnet 4.5");
        assert!(!cleaned.chars().any(is_spoofing_char));
        let name = display_name("arena", Some("\u{202a}GPT-5\u{202c}"), None);
        assert_eq!(name, "Arena · GPT-5");
        // A label that is only spoofing controls falls back cleanly.
        assert_eq!(display_name("arena", Some("\u{202e}\u{2069}"), None), "Arena model");
    }

    #[test]
    fn placeholder_and_empty_labels_fall_back() {
        for raw in ["", "   ", "Model", "Select a model", "unknown", "loading…", "current"] {
            assert_eq!(
                display_name("gemma", Some(raw), Some(UI2)),
                "Gemma AI model",
                "{raw:?}"
            );
        }
    }

    #[test]
    fn router_labels_are_presented_as_site_chosen() {
        assert_eq!(
            display_name("arena", Some("Max Router"), Some(UI2)),
            "Arena · Max Router (site-chosen router)"
        );
        assert_eq!(
            display_name("arena", Some("kimi-k2-max"), None),
            "Arena · kimi-k2-max (site-chosen router)"
        );
        assert_eq!(
            display_name("arena", Some("Auto"), None),
            "Arena · Auto (site-chosen router)"
        );
        // The -max/Auto conventions are Arena's only.
        assert_eq!(display_name("g4f", Some("kimi-k2-max"), None), "G4F Chat · kimi-k2-max");
        assert!(!is_router_display_label("arena", "claude-sonnet-4.5"));
    }

    #[test]
    fn long_labels_truncate_without_leaking() {
        let long = "x".repeat(500);
        let cleaned = clean_visible_label(&long).unwrap();
        assert_eq!(cleaned.chars().count(), MAX_DISPLAY_CHARS);
        assert!(cleaned.ends_with('…'));
    }

    #[test]
    fn catalogue_display_names_dedupe_and_hide_codes() {
        let names = display_names(
            "arena",
            [
                (Some("claude-sonnet-4.5"), Some(UI2)),
                (Some("claude-sonnet-4.5"), Some(UI1)),
                (None, Some(UI2)),
                (Some("Max Router"), Some(SCOPE2)),
            ],
        );
        assert_eq!(
            names,
            ["Arena · claude-sonnet-4.5", "Arena model", "Arena · Max Router (site-chosen router)"]
        );
        assert!(names.iter().all(|n| !n.contains("ui2-") && !n.contains("scope2-")));
    }

    #[test]
    fn embedded_codes_uuids_and_urls_never_render() {
        assert_eq!(
            clean_visible_label("Claude Sonnet ui2-0123456789abcdef0123456789abcdef").as_deref(),
            Some("Claude Sonnet")
        );
        assert_eq!(clean_visible_label("550e8400-e29b-41d4-a716-446655440000"), None);
        assert_eq!(clean_visible_label("https://arena.ai/model/x"), None);
        assert_eq!(clean_visible_label("someone@example.com"), None);
        // Badge decoration stripped from the name itself.
        assert_eq!(clean_visible_label("Model X 🔒").as_deref(), Some("Model X"));
        assert_eq!(clean_visible_label("Model X (locked)").as_deref(), Some("Model X"));
        assert_eq!(clean_visible_label("Model X Upgrade").as_deref(), Some("Model X"));
        // Placeholders fall back, never render as a model.
        assert_eq!(display_name("arena", Some("Select model"), Some(UI2)), "Arena model");
        assert_eq!(display_name("arena", Some("Loading…"), None), "Arena model");
    }

    #[test]
    fn locked_upgrade_disabled_rows_are_filtered_not_substituted() {
        assert_eq!(classify_availability("Model X", Some("🔒")), ModelAvailability::Locked);
        assert_eq!(classify_availability("Model X (locked)", None), ModelAvailability::Locked);
        assert_eq!(classify_availability("Model X", Some("Upgrade")), ModelAvailability::UpgradeRequired);
        assert_eq!(classify_availability("Model X", Some("Pro only")), ModelAvailability::UpgradeRequired);
        assert_eq!(classify_availability("Model X", Some("Subscription required")), ModelAvailability::UpgradeRequired);
        assert_eq!(classify_availability("Model X disabled", None), ModelAvailability::Disabled);
        // Names merely containing Pro/Plus/Upgraded stay selectable.
        assert!(is_selectable_label("GPT-5 Pro", None));
        assert!(is_selectable_label("Command R+", None));
        assert!(is_selectable_label("Upgraded Model", None));
        assert!(is_selectable_label("claude-sonnet-4.5", None));
    }

    #[test]
    fn discovery_dedupes_by_human_identity_and_reports_excluded() {
        let report = discover_display_models(
            "arena",
            [
                DiscoveredRow { visible_label: Some("Claude Sonnet 4.5"), internal_id: Some(UI2), badge: None },
                DiscoveredRow { visible_label: Some("claude-sonnet-4.5"), internal_id: Some(UI1), badge: None },
                DiscoveredRow { visible_label: Some("GPT-5"), internal_id: None, badge: None },
                DiscoveredRow { visible_label: Some("GPT 5"), internal_id: None, badge: None },
                DiscoveredRow { visible_label: Some("GPT-5.4"), internal_id: None, badge: None },
                DiscoveredRow { visible_label: Some("Secret Model"), internal_id: Some(SCOPE2), badge: Some("🔒 Locked") },
                DiscoveredRow { visible_label: Some("Fancy Model Upgrade"), internal_id: None, badge: None },
                DiscoveredRow { visible_label: Some("Select a model"), internal_id: Some(UI2), badge: None },
                DiscoveredRow { visible_label: None, internal_id: Some(UI2), badge: None },
            ],
        );
        assert_eq!(
            report.selectable,
            ["Arena · Claude Sonnet 4.5", "Arena · GPT-5", "Arena · GPT-5.4", "Arena model"]
        );
        assert_eq!(report.duplicates_removed, 2);
        assert_eq!(report.unnamed_rows, 2);
        assert_eq!(
            report.excluded,
            [
                ("Arena · Secret Model".to_string(), ModelAvailability::Locked),
                ("Arena · Fancy Model".to_string(), ModelAvailability::UpgradeRequired),
            ]
        );
        let all = format!("{:?}", report);
        assert!(!all.contains("ui2-") && !all.contains("scope2-") && !all.contains("0123456789abcdef"));
        assert!(ModelAvailability::Locked.reason_fa().contains("locked"));
    }

    #[test]
    fn wave9_embedded_plumbing_prefixes_and_picker_rows() {
        // Uppercase / underscore internal codes glued to a name.
        assert_eq!(
            clean_visible_label("Claude UI2_0123456789ABCDEF0123456789ABCDEF").as_deref(),
            Some("Claude")
        );
        assert!(is_internal_model_code("UI2-0123456789abcdef0123456789abcdef"));
        // Bare digest / UUID / URL / e-mail tokens glued to a name.
        assert_eq!(
            clean_visible_label("GPT-5 0123456789abcdef0123456789abcdef").as_deref(),
            Some("GPT-5")
        );
        assert_eq!(
            clean_visible_label("GPT-5 550e8400-e29b-41d4-a716-446655440000").as_deref(),
            Some("GPT-5")
        );
        assert_eq!(
            clean_visible_label("GPT-5 https://example.com/model").as_deref(),
            Some("GPT-5")
        );
        // Label chrome prefixes and picker description lines.
        assert_eq!(clean_visible_label("Model: GPT-5").as_deref(), Some("GPT-5"));
        assert_eq!(
            clean_visible_label("Current model — Claude Sonnet 4.5").as_deref(),
            Some("Claude Sonnet 4.5")
        );
        assert_eq!(
            clean_visible_label("GPT-5\nFastest for everyday tasks").as_deref(),
            Some("GPT-5")
        );
        assert_eq!(
            clean_visible_label("Claude Sonnet\n4.5").as_deref(),
            Some("Claude Sonnet 4.5"),
            "wrapped version line is part of the name"
        );
        assert_eq!(
            clean_visible_label("Select a model\nGPT-5").as_deref(),
            Some("GPT-5")
        );
        // Gate phrases are availability, not name; and classify so.
        assert_eq!(
            clean_visible_label("Model X (sign in required)").as_deref(),
            Some("Model X")
        );
        assert_eq!(
            classify_availability("Model X", Some("Sign in required")),
            ModelAvailability::LoginRequired
        );
        assert_eq!(
            classify_availability("Model X", Some("Guest quota exceeded")),
            ModelAvailability::QuotaExhausted
        );
        assert!(!is_selectable_label("Model X", Some("login required")));
        assert!(ModelAvailability::QuotaExhausted.reason_fa().contains("quota"));
    }

    #[test]
    fn display_names_dedupe_punctuation_variants_and_sort_naturally() {
        let names = display_names(
            "duckai",
            [(Some("GPT-5"), None), (Some("gpt 5"), None), (Some("GPT-5.4"), None)],
        );
        assert_eq!(names, ["Duck.ai · GPT-5", "Duck.ai · GPT-5.4"]);
        let mut list = vec!["GPT-10".to_string(), "GPT-5".to_string(), "GPT-5.4".to_string()];
        sort_display_names(&mut list);
        assert_eq!(list, ["GPT-5", "GPT-5.4", "GPT-10"]);
    }
}

#[cfg(test)]
mod wave10_tests {
    use super::*;

    #[test]
    fn wave10_clean_label_glued_code_and_wrapped_name() {
        let hex = "a".repeat(32);
        // Short lookalike first, real code glued with punctuation.
        let label = format!("ui-short Claude:ui2-{hex}");
        let cleaned = clean_visible_label(&label).unwrap();
        assert!(cleaned.contains("Claude"), "{cleaned}");
        assert!(!cleaned.contains(&hex), "{cleaned}");
        // Wrapped name: third line is description, not name.
        assert_eq!(
            clean_visible_label("GPT\n5.4 Turbo\nFastest model ever").as_deref(),
            Some("GPT 5.4 Turbo")
        );
        // Fa/ar variants are one human identity for dedup.
        assert_eq!(display_dedup_key("\u{645}\u{62f}\u{644} \u{62c}\u{62f}\u{64a}\u{62f}"), display_dedup_key("\u{645}\u{62f}\u{644} \u{62c}\u{62f}\u{6cc}\u{62f}"));
    }

    #[test]
    fn wave10_availability_name_vs_badge() {
        assert_eq!(
            classify_availability("Upgrade Assistant", None),
            ModelAvailability::Selectable
        );
        assert_eq!(
            classify_availability("GPT-5 Upgrade", None),
            ModelAvailability::UpgradeRequired
        );
        assert_eq!(
            classify_availability("GPT-5", Some("Upgrade")),
            ModelAvailability::UpgradeRequired
        );
        assert_eq!(
            classify_availability("Model sign in required", None),
            ModelAvailability::LoginRequired
        );
        assert_eq!(
            classify_availability("GPT-5", Some("Upgrade")),
            ModelAvailability::UpgradeRequired
        );
    }

    #[test]
    fn wave10_discovery_promotes_selectable_and_dedupes_unnamed() {
        let report = discover_display_models(
            "gemma",
            [
                DiscoveredRow {
                    visible_label: Some("Claude Sonnet"),
                    internal_id: None,
                    badge: Some("Locked"),
                },
                DiscoveredRow {
                    visible_label: Some("claude-sonnet"),
                    internal_id: None,
                    badge: None,
                },
                DiscoveredRow {
                    visible_label: None,
                    internal_id: Some("ui2-aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
                    badge: Some("Locked"),
                },
                DiscoveredRow {
                    visible_label: Some("Select a model"),
                    internal_id: None,
                    badge: Some("Locked"),
                },
            ],
        );
        assert_eq!(report.selectable.len(), 1, "{report:?}");
        assert!(report.selectable[0].contains("Claude") || report.selectable[0].contains("claude"));
        // One generic excluded row, not one per unnamed row.
        assert_eq!(report.excluded.len(), 1, "{report:?}");
        assert_eq!(report.unnamed_rows, 2);
    }

    #[test]
    fn wave10_natural_sort_huge_numbers() {
        let mut names = vec![
            "GPT-10000000000000000000000".to_string(),
            "GPT-9999999999999999999999".to_string(),
            "GPT-5".to_string(),
        ];
        sort_display_names(&mut names);
        assert_eq!(names[0], "GPT-5");
        assert_eq!(names[1], "GPT-9999999999999999999999");
        assert_eq!(names[2], "GPT-10000000000000000000000");
    }
}

#[cfg(test)]
mod wave11_tests {
    use super::*;

    #[test]
    fn wave11_spoof_split_internal_code_never_reassembles() {
        let hex = "b".repeat(32);
        for label in [
            format!("Claude ui2-\u{200b}{hex}"),
            format!("Claude ui\u{200b}2-{hex}"),
            format!("Claude \u{ff55}\u{ff49}2-{hex}"),
            format!("Claude:{hex}"),
            format!("Claude ({hex})."),
            format!("Claude ui2-{hex}\u{e0041}"),
        ] {
            let cleaned = clean_visible_label(&label).unwrap_or_default();
            assert!(!cleaned.contains(&hex), "{label:?} -> {cleaned:?}");
            assert!(!cleaned.to_ascii_lowercase().contains("ui2-"), "{cleaned:?}");
        }
        // A real name around the plumbing survives.
        assert_eq!(
            clean_visible_label(&format!("Claude ui2-\u{200b}{hex}")).as_deref(),
            Some("Claude")
        );
    }

    #[test]
    fn wave11_discovery_flood_is_bounded_and_reported() {
        let rows: Vec<DiscoveredRow> = (0..5000)
            .map(|i| DiscoveredRow {
                visible_label: Some(Box::leak(format!("Model {i}").into_boxed_str()) as &str),
                internal_id: None,
                badge: None,
            })
            .collect();
        let report = discover_display_models("gemma", rows);
        assert_eq!(report.selectable.len(), MAX_DISCOVERY_ROWS);
        assert_eq!(report.rows_truncated, 5000 - MAX_DISCOVERY_ROWS);
    }

    #[test]
    fn display_names_input_is_capped_like_discovery() {
        // A picker flood must not be processed unboundedly (the
        // dedup scan is quadratic in rows kept): only the first
        // MAX_DISCOVERY_ROWS rows are consumed, in order.
        let labels: Vec<String> = (0..5000).map(|i| format!("Model {i}")).collect();
        let consumed = std::cell::Cell::new(0usize);
        let names = display_names(
            "gemma",
            labels.iter().inspect(|_| consumed.set(consumed.get() + 1)).map(|label| {
                (Some(label.as_str()), None)
            }),
        );
        assert_eq!(names.len(), MAX_DISCOVERY_ROWS);
        assert_eq!(consumed.get(), MAX_DISCOVERY_ROWS);
        assert!(names[0].contains("Model 0"), "{}", names[0]);
        assert!(
            names[MAX_DISCOVERY_ROWS - 1].contains(&format!("Model {}", MAX_DISCOVERY_ROWS - 1)),
            "{}",
            names[MAX_DISCOVERY_ROWS - 1]
        );
        assert!(!names.iter().any(|n| n.contains(&format!("Model {MAX_DISCOVERY_ROWS}"))));
        // Under the cap, behaviour is unchanged.
        let names = display_names("gemma", [(Some("Model A"), None), (Some("Model A"), None)]);
        assert_eq!(names.len(), 1);
    }
}

#[cfg(test)]
mod wave15_tests {
    use super::*;

    #[test]
    fn wave15_separator_variant_codes_and_hyphen_gates() {
        let hex = "c".repeat(32);
        for label in [
            format!("Claude ui2.{hex}"),
            format!("Claude ui2: {hex}"),
            format!("GPT-5 ui2 {hex}"),
            format!("Claude scope2/{hex}"),
            format!("ui2.{hex}"),
        ] {
            let cleaned = clean_visible_label(&label).unwrap_or_default();
            assert!(!cleaned.contains(&hex), "{label:?} -> {cleaned:?}");
            assert!(
                !cleaned.to_ascii_lowercase().split_whitespace()
                    .any(|t| matches!(t, "ui2" | "scope2" | "ui")),
                "{label:?} -> {cleaned:?}"
            );
        }
        assert_eq!(
            clean_visible_label(&format!("GPT-5 ui2 {hex}")).as_deref(),
            Some("GPT-5")
        );
        assert!(is_internal_model_code(&format!("ui2.{hex}")));
        assert_eq!(
            display_name("arena", Some(&format!("ui2: {hex}")), None),
            "Arena model"
        );
        // A short lookalike name is not plumbing.
        assert_eq!(clean_visible_label("UI2-2026 Assistant").as_deref(),
            Some("UI2-2026 Assistant"));
        // Hyphenated placeholder / gate spellings.
        assert_eq!(display_name("gemma", Some("select-a-model"), None),
            "Gemma AI model");
        assert_eq!(classify_availability("Model X", Some("Sign-in required")),
            ModelAvailability::LoginRequired);
        assert_eq!(classify_availability("Model X", Some("log-in required")),
            ModelAvailability::LoginRequired);
        assert_eq!(clean_visible_label("Model X (sign-in required)").as_deref(),
            Some("Model X"));
        assert!(!is_selectable_label("Model X", Some("sign-in required")));
    }
}

#[cfg(test)]
mod wave16_tests {
    use super::*;

    #[test]
    fn wave16_secret_shaped_labels_never_render() {
        for raw in [
            "sk-proj-abcdefghijklmnopqrstuvwxyz0123456789",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "AKIAIOSFODNN7EXAMPLE",
            "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.signature",
            "Model sk-proj-abcdefghijklmnopqrstuvwxyz0123456789",
        ] {
            let name = display_name("gemma", Some(raw), None);
            assert!(!name.contains("sk-proj"), "{raw} -> {name}");
            assert!(!name.contains("ghp_"), "{raw} -> {name}");
            assert!(!name.contains("AKIA"), "{raw} -> {name}");
            assert!(!name.contains("eyJ"), "{raw} -> {name}");
        }
        // A real clean name still renders.
        assert_eq!(
            display_name("gemma", Some("Gemma 3 27B"), None),
            "Gemma AI · Gemma 3 27B"
        );
    }
}
