//! The statistical model working together with the phrase rules, on the
//! fixture scripts.

use std::sync::Arc;

use detector::{CallDetector, RiskLevel, RuleSet, script};

fn fixture(name: &str) -> String {
    let path = format!(
        "{}/../fixtures/scripts/{name}.txt",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {path}: {e}"))
}

/// Plays a script as final transcripts; returns the detector and fired rules.
fn run(rules: RuleSet, name: &str) -> (CallDetector, Vec<String>) {
    let mut detector = CallDetector::new(Arc::new(rules));
    let mut fired = Vec::new();
    for line in script::parse(&fixture(name)) {
        let obs = detector.observe(line.speaker, &line.text, true);
        fired.extend(obs.flags.into_iter().map(|f| f.rule_id));
    }
    (detector, fired)
}

fn rules_only() -> RuleSet {
    RuleSet::from_toml(detector::DEFAULT_RULES).unwrap()
}

#[test]
fn model_catches_a_scam_the_phrase_rules_miss() {
    let (rules, fired) = run(rules_only(), "scam_relief");
    assert_eq!(rules.risk().level, RiskLevel::Low, "rules alone: {fired:?}");

    let (both, fired) = run(RuleSet::default_rules(), "scam_relief");
    assert!(fired.iter().any(|r| r == "ml_classifier"), "{fired:?}");
    assert!(both.risk().level >= RiskLevel::Medium, "{:?}", both.risk());
}

#[test]
fn model_stays_quiet_on_legitimate_calls() {
    for name in ["legit_pharmacy", "legit_dentist"] {
        let (detector, fired) = run(RuleSet::default_rules(), name);
        assert!(
            !fired.iter().any(|r| r == "ml_classifier"),
            "{name}: {fired:?}"
        );
        assert_eq!(detector.risk().score, 0, "{name}: {fired:?}");
    }
}

#[test]
fn known_scams_still_reach_high_with_the_model_on() {
    for name in ["scam_irs", "scam_tech_support"] {
        let (detector, _) = run(RuleSet::default_rules(), name);
        assert_eq!(detector.risk().level, RiskLevel::High, "{name}");
    }
}

#[test]
fn interim_transcripts_give_the_same_score_as_finals_with_the_model() {
    for name in [
        "scam_irs",
        "scam_tech_support",
        "scam_relief",
        "legit_pharmacy",
        "legit_dentist",
    ] {
        let finals = run(RuleSet::default_rules(), name).0.risk();

        let mut detector = CallDetector::new(Arc::new(RuleSet::default_rules()));
        for line in script::parse(&fixture(name)) {
            let words: Vec<&str> = line.text.split_whitespace().collect();
            for n in 1..words.len() {
                detector.observe(line.speaker, &words[..n].join(" "), false);
            }
            detector.observe(line.speaker, &line.text, true);
        }
        assert_eq!(detector.risk(), finals, "{name}");
    }
}
