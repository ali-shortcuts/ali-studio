//! Confidence scoring with mr-scanner `ConfidenceEngineV3` parity.
//!
//! Log-odds model: each signal adds or subtracts its evidence-class weight
//! (DEFINITIVE 3.0, STRONG 1.5, MODERATE 0.7, WEAK 0.3), the sum is squashed
//! through a logistic and clamped to 0.05..=0.95 so a verdict is never
//! reported as certainty. The verdict is symmetric: decisive support yields
//! `CONFIRMED_CANDIDATE`, decisive refutation yields
//! `CONFIRMED_NOT_VULNERABLE`, anything else is `WEAK_SIGNAL_ONLY`.
//! "Decisive" means one DEFINITIVE signal or at least two STRONG signals of
//! the same polarity; if both sides are decisive the heavier side must win
//! by more than 1.0 log-odds, otherwise the conflict stays weak.
//!
//! Polarity names keep mr-scanner's wire format (`SUPPORTS_BYPASS` /
//! `REFUTES_BYPASS`) so exported JSON stays comparable with the Kotlin core.
//! On desktop this is a detection/audit score only — it never implies a
//! bypass was attempted or works.
//!
//! Wave-11 accuracy deviation from V3, deliberate: repeated signals from
//! the *same* plugin with the same polarity count once (the strongest
//! class wins). V3 summed duplicates, so one plugin reporting twice
//! could manufacture a decisive verdict out of a single observation;
//! independent corroboration must come from independent plugins. A
//! plugin supporting *and* refuting still counts on both sides (that is
//! a genuine conflict, resolved by the margin rule).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SignalPolarity {
    #[serde(rename = "SUPPORTS_BYPASS")]
    Supports,
    #[serde(rename = "REFUTES_BYPASS")]
    Refutes,
    #[serde(rename = "ABSTAIN")]
    Abstain,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EvidenceClass {
    #[serde(rename = "DEFINITIVE")]
    Definitive,
    #[serde(rename = "STRONG")]
    Strong,
    #[serde(rename = "MODERATE")]
    Moderate,
    #[serde(rename = "WEAK")]
    Weak,
}

impl EvidenceClass {
    pub fn log_odds_weight(self) -> f64 {
        match self {
            EvidenceClass::Definitive => 3.0,
            EvidenceClass::Strong => 1.5,
            EvidenceClass::Moderate => 0.7,
            EvidenceClass::Weak => 0.3,
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            EvidenceClass::Definitive => "DEFINITIVE",
            EvidenceClass::Strong => "STRONG",
            EvidenceClass::Moderate => "MODERATE",
            EvidenceClass::Weak => "WEAK",
        }
    }
}

impl SignalPolarity {
    pub fn label(self) -> &'static str {
        match self {
            SignalPolarity::Supports => "SUPPORTS_BYPASS",
            SignalPolarity::Refutes => "REFUTES_BYPASS",
            SignalPolarity::Abstain => "ABSTAIN",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Signal {
    pub plugin_id: String,
    pub polarity: SignalPolarity,
    pub evidence_class: EvidenceClass,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Signal {
    pub fn new(
        plugin_id: &str,
        polarity: SignalPolarity,
        evidence_class: EvidenceClass,
        reason: impl Into<String>,
    ) -> Self {
        Signal {
            plugin_id: plugin_id.to_string(),
            polarity,
            evidence_class,
            reason: Some(reason.into()),
        }
    }
    pub fn abstain(plugin_id: &str, evidence_class: EvidenceClass, reason: impl Into<String>) -> Self {
        Self::new(plugin_id, SignalPolarity::Abstain, evidence_class, reason)
    }
    fn signed_weight(&self) -> f64 {
        match self.polarity {
            SignalPolarity::Supports => self.evidence_class.log_odds_weight(),
            SignalPolarity::Refutes => -self.evidence_class.log_odds_weight(),
            SignalPolarity::Abstain => 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    #[serde(rename = "CONFIRMED_CANDIDATE")]
    ConfirmedCandidate,
    #[serde(rename = "CONFIRMED_NOT_VULNERABLE")]
    ConfirmedNotVulnerable,
    #[serde(rename = "WEAK_SIGNAL_ONLY")]
    WeakSignalOnly,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::ConfirmedCandidate => "CONFIRMED_CANDIDATE",
            Verdict::ConfirmedNotVulnerable => "CONFIRMED_NOT_VULNERABLE",
            Verdict::WeakSignalOnly => "WEAK_SIGNAL_ONLY",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfidenceReport {
    /// Logistic confidence, clamped to 0.05..=0.95 (never certainty).
    pub confidence: f64,
    pub log_odds: f64,
    pub verdict: Verdict,
    /// Non-abstaining signals that contributed, input order.
    pub contributing_signals: Vec<Signal>,
    pub explanation: String,
}

fn decisive(signals: &[Signal], polarity: SignalPolarity) -> bool {
    let definitive = signals
        .iter()
        .any(|s| s.evidence_class == EvidenceClass::Definitive && s.polarity == polarity);
    let strong = signals
        .iter()
        .filter(|s| s.evidence_class == EvidenceClass::Strong && s.polarity == polarity)
        .count()
        >= 2;
    definitive || strong
}

fn side_score(signals: &[Signal], polarity: SignalPolarity) -> f64 {
    signals
        .iter()
        .filter(|s| s.polarity == polarity)
        .map(|s| s.evidence_class.log_odds_weight())
        .sum()
}

/// Strongest signal per (plugin, polarity); abstentions dropped.
/// Input order of first appearance is preserved for the explanation.
fn dedupe_signals(signals: &[Signal]) -> Vec<Signal> {
    let mut out: Vec<Signal> = Vec::new();
    for signal in signals.iter().filter(|s| s.polarity != SignalPolarity::Abstain) {
        match out.iter_mut().find(|s| {
            s.plugin_id == signal.plugin_id && s.polarity == signal.polarity
        }) {
            Some(existing) => {
                if signal.evidence_class.log_odds_weight()
                    > existing.evidence_class.log_odds_weight()
                {
                    *existing = signal.clone();
                }
            }
            None => out.push(signal.clone()),
        }
    }
    out
}

/// Compute the report as mr-scanner's ConfidenceEngineV3 does, with the
/// wave-11 per-plugin dedupe documented at the top of this module.
pub fn compute(signals: &[Signal]) -> ConfidenceReport {
    let signals = &dedupe_signals(signals);
    let log_odds: f64 = signals.iter().map(|s| s.signed_weight()).sum();
    let raw = 1.0 / (1.0 + (-log_odds).exp());
    let confidence = raw.clamp(0.05, 0.95);
    let support = decisive(signals, SignalPolarity::Supports);
    let refute = decisive(signals, SignalPolarity::Refutes);
    let verdict = match (support, refute) {
        (true, true) => {
            let s = side_score(signals, SignalPolarity::Supports);
            let r = side_score(signals, SignalPolarity::Refutes);
            if s > r + 1.0 {
                Verdict::ConfirmedCandidate
            } else if r > s + 1.0 {
                Verdict::ConfirmedNotVulnerable
            } else {
                Verdict::WeakSignalOnly
            }
        }
        (true, false) => Verdict::ConfirmedCandidate,
        (false, true) => Verdict::ConfirmedNotVulnerable,
        (false, false) => Verdict::WeakSignalOnly,
    };
    let active: Vec<Signal> = signals.to_vec();
    let explanation = explain(verdict, &active, confidence);
    ConfidenceReport {
        confidence,
        log_odds,
        verdict,
        contributing_signals: active,
        explanation,
    }
}

/// Same explanation shape as mr-scanner's EvidenceExplainer.
pub fn explain(verdict: Verdict, signals: &[Signal], confidence: f64) -> String {
    if signals.is_empty() {
        return format!("verdict={} conf={:.2} top=[]", verdict.label(), confidence);
    }
    let mut top: Vec<&Signal> = signals.iter().collect();
    top.sort_by(|a, b| {
        b.evidence_class
            .log_odds_weight()
            .partial_cmp(&a.evidence_class.log_odds_weight())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let top_str = top
        .iter()
        .take(5)
        .map(|s| {
            let short = s.plugin_id.rsplit('.').next().unwrap_or(&s.plugin_id);
            format!("{}:{}/{}", short, s.polarity.label(), s.evidence_class.label())
        })
        .collect::<Vec<_>>()
        .join(", ");
    let count = |class: EvidenceClass, polarity: SignalPolarity| {
        signals
            .iter()
            .filter(|s| s.evidence_class == class && s.polarity == polarity)
            .count()
    };
    format!(
        "verdict={} conf={:.2} DEF xS{}/R{} STR xS{}/R{} top=[{}]",
        verdict.label(),
        confidence,
        count(EvidenceClass::Definitive, SignalPolarity::Supports),
        count(EvidenceClass::Definitive, SignalPolarity::Refutes),
        count(EvidenceClass::Strong, SignalPolarity::Supports),
        count(EvidenceClass::Strong, SignalPolarity::Refutes),
        top_str
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sig(p: SignalPolarity, c: EvidenceClass) -> Signal {
        // Distinct plugin per call: wave-11 dedupe counts one signal per
        // (plugin, polarity), so corroboration fixtures need real plugins.
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Signal::new(&format!("plugin.test{n}"), p, c, "fixture")
    }

    #[test]
    fn empty_and_abstain_are_weak_and_neutral() {
        let r = compute(&[]);
        assert_eq!(r.verdict, Verdict::WeakSignalOnly);
        assert!((r.confidence - 0.5).abs() < 1e-9);
        assert_eq!(r.log_odds, 0.0);
        let r = compute(&[sig(SignalPolarity::Abstain, EvidenceClass::Definitive)]);
        assert_eq!(r.verdict, Verdict::WeakSignalOnly);
        assert!(r.contributing_signals.is_empty());
    }

    #[test]
    fn definitive_is_symmetric() {
        let s = compute(&[sig(SignalPolarity::Supports, EvidenceClass::Definitive)]);
        let r = compute(&[sig(SignalPolarity::Refutes, EvidenceClass::Definitive)]);
        assert_eq!(s.verdict, Verdict::ConfirmedCandidate);
        assert_eq!(r.verdict, Verdict::ConfirmedNotVulnerable);
        assert!((s.confidence + r.confidence - 1.0).abs() < 1e-9);
        assert!((s.log_odds - 3.0).abs() < 1e-9 && (r.log_odds + 3.0).abs() < 1e-9);
    }

    #[test]
    fn two_strong_decisive_one_strong_not() {
        let one = compute(&[sig(SignalPolarity::Supports, EvidenceClass::Strong)]);
        assert_eq!(one.verdict, Verdict::WeakSignalOnly);
        let two = compute(&[
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
        ]);
        assert_eq!(two.verdict, Verdict::ConfirmedNotVulnerable);
    }

    #[test]
    fn conflict_needs_margin_over_one() {
        // DEF support (3.0) vs 2xSTRONG refute (3.0): tie -> weak.
        let tie = compute(&[
            sig(SignalPolarity::Supports, EvidenceClass::Definitive),
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
        ]);
        assert_eq!(tie.verdict, Verdict::WeakSignalOnly);
        // Extra STRONG support: 4.5 vs 3.0, margin 1.5 > 1 -> candidate.
        let win = compute(&[
            sig(SignalPolarity::Supports, EvidenceClass::Definitive),
            sig(SignalPolarity::Supports, EvidenceClass::Strong),
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
        ]);
        assert_eq!(win.verdict, Verdict::ConfirmedCandidate);
        // Mirror image must flip the verdict, not the magnitude.
        let lose = compute(&[
            sig(SignalPolarity::Refutes, EvidenceClass::Definitive),
            sig(SignalPolarity::Refutes, EvidenceClass::Strong),
            sig(SignalPolarity::Supports, EvidenceClass::Strong),
            sig(SignalPolarity::Supports, EvidenceClass::Strong),
        ]);
        assert_eq!(lose.verdict, Verdict::ConfirmedNotVulnerable);
        assert!((win.confidence + lose.confidence - 1.0).abs() < 1e-9);
    }

    #[test]
    fn confidence_is_clamped() {
        let many: Vec<Signal> = (0..20)
            .map(|_| sig(SignalPolarity::Supports, EvidenceClass::Definitive))
            .collect();
        assert_eq!(compute(&many).confidence, 0.95);
        let many: Vec<Signal> = (0..20)
            .map(|_| sig(SignalPolarity::Refutes, EvidenceClass::Definitive))
            .collect();
        assert_eq!(compute(&many).confidence, 0.05);
    }

    #[test]
    fn wire_names_match_mr_scanner() {
        let json = serde_json::to_string(&compute(&[sig(
            SignalPolarity::Supports,
            EvidenceClass::Definitive,
        )]))
        .unwrap();
        assert!(json.contains("CONFIRMED_CANDIDATE"), "{json}");
        assert!(json.contains("SUPPORTS_BYPASS"), "{json}");
        assert!(json.contains("DEFINITIVE"), "{json}");
    }

    #[test]
    fn wave11_same_plugin_repeats_do_not_manufacture_decisive() {
        // One plugin, same polarity, reported twice: counts once.
        let dup = vec![
            Signal::new("plugin.a", SignalPolarity::Supports, EvidenceClass::Strong, "x"),
            Signal::new("plugin.a", SignalPolarity::Supports, EvidenceClass::Strong, "x again"),
        ];
        let r = compute(&dup);
        assert_eq!(r.verdict, Verdict::WeakSignalOnly);
        assert_eq!(r.contributing_signals.len(), 1);
        assert!((r.log_odds - 1.5).abs() < 1e-9);
        // Two independent plugins corroborate decisively.
        let two = vec![
            Signal::new("plugin.a", SignalPolarity::Supports, EvidenceClass::Strong, "x"),
            Signal::new("plugin.b", SignalPolarity::Supports, EvidenceClass::Strong, "y"),
        ];
        assert_eq!(compute(&two).verdict, Verdict::ConfirmedCandidate);
        // Strongest class wins for a repeated plugin.
        let upgraded = vec![
            Signal::new("plugin.a", SignalPolarity::Refutes, EvidenceClass::Weak, "x"),
            Signal::new("plugin.a", SignalPolarity::Refutes, EvidenceClass::Definitive, "y"),
        ];
        let r = compute(&upgraded);
        assert_eq!(r.verdict, Verdict::ConfirmedNotVulnerable);
        assert!((r.log_odds + 3.0).abs() < 1e-9);
        // Same plugin on both sides is a real conflict, kept on both.
        let conflict = vec![
            Signal::new("plugin.a", SignalPolarity::Supports, EvidenceClass::Definitive, "x"),
            Signal::new("plugin.a", SignalPolarity::Refutes, EvidenceClass::Definitive, "y"),
        ];
        let r = compute(&conflict);
        assert_eq!(r.contributing_signals.len(), 2);
        assert_eq!(r.verdict, Verdict::WeakSignalOnly);
    }

}
