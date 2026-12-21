//! `hyperframes lint`, in Rust form.
//!
//! The README's production loop is "plan the video, write valid HTML,
//! wire seekable animations, add media, lint, preview, and render".
//! Lint is the static gate before preview: it checks the composition
//! document itself (no browser, no render). Every finding is one of
//! three severities; an error blocks the project, a warning does not.

use super::composition::{ClipKind, Composition};
use super::seek::SeekAdapter;

/// Severity of a lint finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
}

/// One lint finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub rule: &'static str,
    pub message: String,
}

impl Finding {
    pub fn error(rule: &'static str, message: impl Into<String>) -> Self {
        Self { severity: Severity::Error, rule, message: message.into() }
    }
    pub fn warning(rule: &'static str, message: impl Into<String>) -> Self {
        Self { severity: Severity::Warning, rule, message: message.into() }
    }
}

/// Lint a composition document against the HyperFrames contract.
/// Returns every finding; the caller decides whether errors block.
/// Rules (all from the README's contract):
/// * composition must have clips (an empty stage renders nothing);
/// * video/audio/image clips need a `src`;
/// * a clip's `src` must be a local path (no http(s) URL — Lane A is
///   offline-only; the README example's CDN script is the same rule);
/// * audio clips should carry a volume (default is full volume);
/// * a composition with no text at all warns (captions/hooks are the
///   usual reason a composition exists, but silence is allowed).
pub fn lint_composition(comp: &Composition) -> Vec<Finding> {
    let mut out = Vec::new();
    if comp.clips.is_empty() {
        out.push(Finding::error(
            "empty-composition",
            format!("composition '{}' has no clips; it would render black frames", comp.id),
        ));
    }
    let mut has_text = false;
    for clip in &comp.clips {
        let name = clip.id.as_deref().unwrap_or("unnamed");
        match clip.kind {
            ClipKind::Text => has_text = true,
            ClipKind::Video | ClipKind::Audio | ClipKind::Image => {
                match &clip.src {
                    None => out.push(Finding::error(
                        "missing-src",
                        format!("clip '{name}' has no src"),
                    )),
                    Some(src) if src.starts_with("http://") || src.starts_with("https://") => {
                        out.push(Finding::error(
                            "remote-asset",
                            format!(
                                "clip '{name}' src '{src}' is a remote URL; \
                                 Lane A is offline-only — vendor the asset locally"
                            ),
                        ));
                    }
                    _ => {}
                }
            }
        }
        if clip.kind == ClipKind::Audio && clip.volume.is_none() {
            out.push(Finding::warning(
                "audio-no-volume",
                format!("audio clip '{name}' has no data-volume; it will play at full volume"),
            ));
        }
    }
    if !comp.clips.is_empty() && !has_text {
        out.push(Finding::warning(
            "no-text",
            "composition has no text element; add a title or captions for hooks and readability",
        ));
    }
    out
}

/// Lint the seek adapters bound to a composition: each adapter must
/// pass its own seek contract (see `seek::SeekAdapter::validate`).
pub fn lint_adapters(adapters: &[SeekAdapter]) -> Vec<Finding> {
    let mut out = Vec::new();
    if adapters.is_empty() {
        out.push(Finding::warning(
            "no-adapter",
            "no animation adapter is bound; the composition is static frames only",
        ));
    }
    for a in adapters {
        if let Err(e) = a.validate() {
            out.push(Finding::error("adapter-contract", e.message()));
        }
    }
    out
}

/// True when no finding is an error.
pub fn lint_passes(findings: &[Finding]) -> bool {
    !findings.iter().any(|f| f.severity == Severity::Error)
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::composition::Clip;
    use super::super::seek::AdapterKind;

    fn readme_comp() -> Composition {
        let mut c = Composition::new("launch", 1920, 1080, 6.0).unwrap();
        c.add_clip(
            Clip::new(ClipKind::Video, 0.0, 6.0, 0)
                .unwrap()
                .with_id("intro")
                .with_src("intro.mp4"),
        )
        .unwrap();
        c.add_clip(Clip::new(ClipKind::Text, 1.0, 4.0, 1).unwrap().with_id("title"))
            .unwrap();
        c.add_clip(
            Clip::new(ClipKind::Audio, 0.0, 6.0, 2)
                .unwrap()
                .with_src("music.wav")
                .with_volume(0.5)
                .unwrap(),
        )
        .unwrap();
        c
    }

    #[test]
    fn readme_example_lints_clean() {
        let findings = lint_composition(&readme_comp());
        assert!(lint_passes(&findings));
        assert!(findings.is_empty());
    }

    #[test]
    fn empty_composition_is_error() {
        let c = Composition::new("x", 1920, 1080, 2.0).unwrap();
        let f = lint_composition(&c);
        assert!(!lint_passes(&f));
        assert!(f.iter().any(|x| x.rule == "empty-composition"));
    }

    #[test]
    fn missing_src_is_error() {
        let mut c = Composition::new("x", 1920, 1080, 2.0).unwrap();
        c.add_clip(Clip::new(ClipKind::Video, 0.0, 2.0, 0).unwrap()).unwrap();
        let f = lint_composition(&c);
        assert!(f.iter().any(|x| x.rule == "missing-src"));
        assert!(!lint_passes(&f));
    }

    #[test]
    fn remote_asset_is_error() {
        let mut c = Composition::new("x", 1920, 1080, 2.0).unwrap();
        c.add_clip(
            Clip::new(ClipKind::Video, 0.0, 2.0, 0)
                .unwrap()
                .with_src("https://example.com/clip.mp4"),
        )
        .unwrap();
        let f = lint_composition(&c);
        assert!(f.iter().any(|x| x.rule == "remote-asset"));
    }

    #[test]
    fn audio_without_volume_warns_only() {
        let mut c = Composition::new("x", 1920, 1080, 2.0).unwrap();
        c.add_clip(
            Clip::new(ClipKind::Audio, 0.0, 2.0, 0)
                .unwrap()
                .with_src("music.wav"),
        )
        .unwrap();
        let f = lint_composition(&c);
        assert!(lint_passes(&f));
        assert!(f.iter().any(|x| x.rule == "audio-no-volume"));
    }

    #[test]
    fn adapter_lint_reports_contract_failure() {
        let mut a = SeekAdapter::new(AdapterKind::Gsap).with_timeline("launch");
        a.fetches_at_render = true;
        let f = lint_adapters(std::slice::from_ref(&a));
        assert!(!lint_passes(&f));
        assert!(f.iter().any(|x| x.rule == "adapter-contract"));
    }

    #[test]
    fn no_adapter_warns_only() {
        let f = lint_adapters(&[]);
        assert!(lint_passes(&f));
        assert!(f.iter().any(|x| x.rule == "no-adapter"));
    }
}
