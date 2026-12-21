//! Lottie JSON document validation (header + safety scan), std-only.
//!
//! A Lottie animation is a JSON document. Ali Studio never executes the
//! JSON: it validates the header, scans for the two things that break the
//! Lane A contract (embedded After Effects expressions, remote assets),
//! and derives the frame range. Real parsing of the full schema is out of
//! scope here — the player does that; this module only decides whether a
//! document is safe to hand to a light build.

use crate::driver_common::DriverError;
use crate::rust_form::Result;

/// Minimal valid Lottie document, shared by the test modules.
#[cfg(test)]
pub(crate) const MINIMAL_JSON: &str = r#"{
        "v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
        "layers": []
    }"#;

/// Header fields every Lottie document must carry.
#[derive(Debug, Clone, PartialEq)]
pub struct LottieDoc {
    /// Lottie format version, e.g. "5.7.4".
    pub version: String,
    /// Frames per second (`fr`).
    pub fps: f64,
    /// First frame (`ip`).
    pub in_point: f64,
    /// Last frame (`op`).
    pub out_point: f64,
    /// Composition width (`w`).
    pub width: u32,
    /// Composition height (`h`).
    pub height: u32,
    /// True when the document contains After Effects expressions.
    ///
    /// Expressions appear as `"x": "<js>"` on keyframes. The full build
    /// executes them with `eval(`; the light build has no expression
    /// engine, so an expression document renders differently (or not at
    /// all) under light — it must be flagged, never silently degraded.
    pub has_expressions: bool,
    /// True when an asset references a remote URL (Lane A forbids
    /// render-time network fetches; assets must be vendored locally).
    pub has_remote_assets: bool,
}

impl LottieDoc {
    /// Total frames in the composition: `op - ip`.
    pub fn total_frames(&self) -> f64 {
        self.out_point - self.in_point
    }

    /// Duration in milliseconds.
    pub fn duration_ms(&self) -> f64 {
        if self.fps <= 0.0 {
            0.0
        } else {
            self.total_frames() / self.fps * 1000.0
        }
    }

    /// A document is renderable under a light build only when it has no
    /// expressions and no remote assets.
    pub fn light_safe(&self) -> bool {
        !self.has_expressions && !self.has_remote_assets
    }

    /// Parse and validate a Lottie JSON document (header + safety scan).
    ///
    /// This is a deliberately small scanner, not a JSON parser: it reads
    /// the numeric header fields and scans the raw text for the two
    /// safety signals. A document that fails either check is refused with
    /// a labelled error, never silently accepted.
    pub fn parse(json_text: &str) -> Result<LottieDoc> {
        let text = json_text.trim();
        if !text.starts_with('{') {
            return Err(DriverError::Input("lottie document must be a JSON object".to_string()));
        }
        let version = find_string(text, "\"v\"").unwrap_or_default();
        if version.is_empty() {
            return Err(DriverError::Input("lottie document is missing its version (\"v\")".to_string()));
        }
        let fps = find_number(text, "\"fr\"")
            .ok_or_else(|| DriverError::Input("lottie document is missing frame rate (\"fr\")".to_string()))?;
        if fps <= 0.0 || fps > 240.0 {
            return Err(DriverError::Input(format!("lottie frame rate out of range: {fps}")));
        }
        let in_point = find_number(text, "\"ip\"").unwrap_or(0.0);
        let out_point = find_number(text, "\"op\"")
            .ok_or_else(|| DriverError::Input("lottie document is missing out point (\"op\")".to_string()))?;
        if out_point <= in_point {
            return Err(DriverError::Input(format!(
                "lottie out point ({out_point}) must be after in point ({in_point})"
            )));
        }
        let width = find_number(text, "\"w\"")
            .ok_or_else(|| DriverError::Input("lottie document is missing width (\"w\")".to_string()))?;
        let height = find_number(text, "\"h\"")
            .ok_or_else(|| DriverError::Input("lottie document is missing height (\"h\")".to_string()))?;
        if width <= 0.0 || height <= 0.0 {
            return Err(DriverError::Input("lottie width/height must be positive".to_string()));
        }
        // Expressions: a keyframe `"x"` holding a string is an AE expression.
        let has_expressions = contains_expression_key(text);
        // Remote assets: any http(s) URL anywhere in the document.
        let has_remote_assets =
            text.contains("http://") || text.contains("https://") || text.contains("\"u\": \"http");
        Ok(LottieDoc {
            version,
            fps,
            in_point,
            out_point,
            width: width as u32,
            height: height as u32,
            has_expressions,
            has_remote_assets,
        })
    }
}

/// Find a JSON number following a `"key":` marker. Returns None when absent.
fn find_number(text: &str, key: &str) -> Option<f64> {
    let idx = text.find(key)?;
    let rest = &text[idx + key.len()..];
    let rest = rest.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    let mut end = 0;
    for (i, c) in rest.char_indices() {
        if c.is_ascii_digit() || c == '.' || c == '-' || c == '+' || c == 'e' || c == 'E' {
            end = i + c.len_utf8();
        } else {
            break;
        }
    }
    if end == 0 {
        return None;
    }
    rest[..end].parse::<f64>().ok()
}

/// Find a JSON string following a `"key":` marker. Returns None when absent.
fn find_string(text: &str, key: &str) -> Option<String> {
    let idx = text.find(key)?;
    let rest = &text[idx + key.len()..];
    let rest = rest.trim_start_matches([':', ' ', '\t', '\n', '\r']);
    let rest = rest.strip_prefix('"')?;
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

/// True when the text contains a `"x": "<string>"` keyframe expression.
/// Lottie expressions are stored on keyframes under the `x` key; a
/// numeric/empty `x` is not an expression.
fn contains_expression_key(text: &str) -> bool {
    let mut search_from = 0;
    while let Some(idx) = text[search_from..].find("\"x\"") {
        let abs = search_from + idx;
        let rest = &text[abs + 3..];
        let rest = rest.trim_start_matches([':', ' ', '\t', '\n', '\r']);
        if rest.starts_with('"') {
            return true;
        }
        search_from = abs + 3;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_minimal_document() {
        let doc = LottieDoc::parse(MINIMAL_JSON).unwrap();
        assert_eq!(doc.version, "5.7.4");
        assert_eq!(doc.fps, 30.0);
        assert_eq!(doc.total_frames(), 60.0);
        assert_eq!(doc.duration_ms(), 2000.0);
        assert!(doc.light_safe());
    }

    #[test]
    fn missing_version_is_input_error() {
        let err = LottieDoc::parse(r#"{"fr": 30, "ip": 0, "op": 60}"#).unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
    }

    #[test]
    fn out_point_before_in_point_is_refused() {
        let err = LottieDoc::parse(
            r#"{"v": "5.7.4", "fr": 30, "ip": 60, "op": 60, "w": 640, "h": 360}"#,
        )
        .unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
    }

    #[test]
    fn expression_key_is_detected() {
        let json = r#"{"v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
            "layers": [{"ks": {"o": {"a": 1, "k": [{"t": 0, "s": [100], "x": "effect('Slider')"}]}}}]}"#;
        let doc = LottieDoc::parse(json).unwrap();
        assert!(doc.has_expressions);
        assert!(!doc.light_safe());
    }

    #[test]
    fn remote_asset_url_is_detected() {
        let json = r#"{"v": "5.7.4", "fr": 30, "ip": 0, "op": 60, "w": 640, "h": 360,
            "assets": [{"id": "img_0", "p": "https://example.com/a.png"}]}"#;
        let doc = LottieDoc::parse(json).unwrap();
        assert!(doc.has_remote_assets);
        assert!(!doc.light_safe());
    }

    #[test]
    fn non_object_input_is_refused() {
        let err = LottieDoc::parse("not json").unwrap_err();
        assert!(matches!(err, DriverError::Input(_)));
    }
}
