//! Per-call detection state.

use std::{collections::HashSet, sync::Arc};

use serde::Serialize;

use crate::{
    Speaker,
    risk::Risk,
    rules::{Rule, RuleSet},
};

/// `Flag::rule_id` for flags raised by the statistical model.
pub const ML_RULE_ID: &str = "ml_classifier";

/// A rule match inside one transcript.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Match {
    pub rule_id: String,
    /// The text that matched, as it appears in the transcript.
    pub phrase: String,
    /// Byte offsets of the match within the transcript.
    pub start: usize,
    pub end: usize,
}

/// A newly raised flag, to show on the live page.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Flag {
    pub rule_id: String,
    pub description: String,
    pub phrase: String,
    /// The rule's configured weight.
    pub weight: u32,
    /// What this flag added to the score: the weight the first time the rule
    /// fires in a call, zero after that.
    pub added: u32,
    /// Byte offset in the transcript where the matched phrase ends.
    pub match_end: usize,
}

/// What one transcript changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Observation {
    /// Every match in the transcript, including ones flagged earlier (for highlighting).
    pub matches: Vec<Match>,
    /// Flags not raised before for this utterance.
    pub flags: Vec<Flag>,
    pub risk: Risk,
    pub risk_changed: bool,
}

/// Tracks one call. Feed it every transcript, interim and final, in order.
pub struct CallDetector {
    rules: Arc<RuleSet>,
    /// Rules that have already added their weight in this call.
    scored_rules: HashSet<String>,
    /// `(rule, phrase)` already flagged in the caller's current utterance, so
    /// that interim results and the final for the same words flag only once.
    flagged_in_utterance: HashSet<(String, String)>,
    /// Everything the caller has said in finalized utterances, for the model.
    caller_text: String,
    /// Points the model has contributed so far (it can only go up).
    ml_points: u32,
    score: u32,
}

impl CallDetector {
    pub fn new(rules: Arc<RuleSet>) -> Self {
        Self {
            rules,
            scored_rules: HashSet::new(),
            flagged_in_utterance: HashSet::new(),
            caller_text: String::new(),
            ml_points: 0,
            score: 0,
        }
    }

    pub fn risk(&self) -> Risk {
        Risk {
            level: self.rules.thresholds.level(self.score),
            score: self.score,
        }
    }

    pub fn observe(&mut self, speaker: Speaker, text: &str, is_final: bool) -> Observation {
        let before = self.risk();
        if speaker == Speaker::User {
            return Observation {
                matches: Vec::new(),
                flags: Vec::new(),
                risk: before,
                risk_changed: false,
            };
        }

        let rules = Arc::clone(&self.rules);
        let matches: Vec<(&Rule, Match)> = rules
            .rules
            .iter()
            .flat_map(|rule| rule.find_all(text).map(move |m| (rule, to_match(rule, m))))
            .collect();
        let mut flags: Vec<Flag> = matches
            .iter()
            .filter_map(|(rule, m)| self.raise(rule, m))
            .collect();

        if is_final {
            self.flagged_in_utterance.clear();
            flags.extend(self.consult_model(text));
        }
        let risk = self.risk();
        Observation {
            matches: matches.into_iter().map(|(_, m)| m).collect(),
            flags,
            risk,
            risk_changed: risk != before,
        }
    }

    /// Adds the finalized utterance to what the caller has said so far and
    /// asks the model about all of it. Only finals count, so partial results
    /// can't swing the score. Returns a flag when the model's points rise.
    fn consult_model(&mut self, text: &str) -> Option<Flag> {
        if !self.caller_text.is_empty() {
            self.caller_text.push(' ');
        }
        self.caller_text.push_str(text);

        let rules = Arc::clone(&self.rules);
        let p = rules.model.as_ref()?.predict(&self.caller_text)?;
        let points = rules.ml.points(p);
        if points <= self.ml_points {
            return None;
        }
        let added = points - self.ml_points;
        self.ml_points = points;
        self.score += added;
        Some(Flag {
            rule_id: ML_RULE_ID.to_string(),
            description: "Overall wording resembles known scam calls".to_string(),
            phrase: format!("{:.0}% match to scam scripts", p * 100.0),
            weight: points,
            added,
            match_end: text.len(),
        })
    }

    /// Raises a flag for `m` unless this utterance already flagged it, adding
    /// the rule's weight the first time the rule fires in the call.
    fn raise(&mut self, rule: &Rule, m: &Match) -> Option<Flag> {
        let key = (rule.id.clone(), m.phrase.to_lowercase());
        if !self.flagged_in_utterance.insert(key) {
            return None;
        }
        let added = if self.scored_rules.insert(rule.id.clone()) {
            rule.weight
        } else {
            0
        };
        self.score += added;
        Some(Flag {
            rule_id: rule.id.clone(),
            description: rule.description.clone(),
            phrase: m.phrase.clone(),
            weight: rule.weight,
            added,
            match_end: m.end,
        })
    }
}

fn to_match(rule: &Rule, m: regex::Match<'_>) -> Match {
    Match {
        rule_id: rule.id.clone(),
        phrase: m.as_str().to_string(),
        start: m.start(),
        end: m.end(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RiskLevel;

    fn detector() -> CallDetector {
        CallDetector::new(Arc::new(RuleSet::default_rules()))
    }

    #[test]
    fn scores_each_rule_once_per_call() {
        let mut d = detector();
        let first = d.observe(Speaker::Caller, "Buy gift cards.", true);
        assert_eq!(first.flags.len(), 1);
        assert_eq!((first.flags[0].added, first.risk.score), (4, 4));
        assert!(first.risk_changed);

        let again = d.observe(Speaker::Caller, "I said Google Play gift cards!", true);
        assert_eq!(again.flags.len(), 2, "still flagged so the user sees it");
        assert!(again.flags.iter().all(|f| f.added == 0));
        assert_eq!(again.risk.score, 4);
        assert!(!again.risk_changed);
    }

    #[test]
    fn interim_then_final_does_not_double_count_or_reflag() {
        let mut d = detector();
        assert!(
            d.observe(Speaker::Caller, "this is the", false)
                .flags
                .is_empty()
        );
        let interim = d.observe(Speaker::Caller, "this is the IRS", false);
        assert_eq!(interim.flags.len(), 1, "partials may fire early");
        let interim2 = d.observe(Speaker::Caller, "this is the IRS calling", false);
        assert!(interim2.flags.is_empty());
        let fin = d.observe(Speaker::Caller, "This is the IRS calling.", true);
        assert!(fin.flags.is_empty(), "final must not re-flag");
        assert_eq!(
            fin.matches.len(),
            1,
            "but still reports the match for highlighting"
        );
        assert_eq!(fin.risk.score, 3);
    }

    #[test]
    fn user_speech_is_not_scored() {
        let mut d = detector();
        let obs = d.observe(
            Speaker::User,
            "Should I buy gift cards right now for the IRS?",
            true,
        );
        assert!(obs.flags.is_empty() && obs.matches.is_empty());
        assert_eq!(
            obs.risk,
            Risk {
                level: RiskLevel::Low,
                score: 0
            }
        );
    }

    #[test]
    fn flag_reports_match_position() {
        let mut d = detector();
        let text = "Download AnyDesk now";
        let flag = &d.observe(Speaker::Caller, text, true).flags[0];
        assert_eq!(
            (flag.rule_id.as_str(), flag.phrase.as_str()),
            ("tech_support", "AnyDesk")
        );
        assert_eq!(&text[..flag.match_end], "Download AnyDesk");
    }

    #[test]
    fn contractions_and_spoken_variants_match() {
        let mut d = detector();
        let flags = d
            .observe(
                Speaker::Caller,
                "Don't tell anyone and do not hang up. Use any desk.",
                true,
            )
            .flags;
        let rules: HashSet<_> = flags.iter().map(|f| f.rule_id.as_str()).collect();
        assert!(
            rules.contains("secrecy") && rules.contains("tech_support"),
            "{flags:?}"
        );
    }

    // --- statistical model ---------------------------------------------

    use crate::ScamModel;

    /// z = -2 + weight/norm: "prize" alone gives p = 0.98 (5 points),
    /// "lottery" alone p = 0.82 (3 points), both p = 0.99. Neither word is
    /// in rules.toml, so only the model can react to them.
    const TINY_MODEL: &str = r#"{"version":1,"bias":-2.0,"min_words":3,
        "features":{"prize":[1.0,6.0],"lottery":[1.0,3.5]}}"#;

    fn ml_detector() -> CallDetector {
        let rules = RuleSet::default_rules().with_model(ScamModel::from_json(TINY_MODEL).unwrap());
        CallDetector::new(Arc::new(rules))
    }

    fn ml_flags(obs: &Observation) -> Vec<&Flag> {
        obs.flags
            .iter()
            .filter(|f| f.rule_id == ML_RULE_ID)
            .collect()
    }

    #[test]
    fn model_adds_medium_then_upgrades_to_its_cap() {
        let mut d = ml_detector();
        let first = d.observe(
            Speaker::Caller,
            "please call about the lottery results",
            true,
        );
        let flags = ml_flags(&first);
        assert_eq!(flags.len(), 1);
        assert_eq!((flags[0].weight, flags[0].added), (3, 3));
        assert_eq!(flags[0].phrase, "82% match to scam scripts");
        assert_eq!(first.risk.score, 3);
        assert!(first.risk_changed);

        let second = d.observe(Speaker::Caller, "and also send a prize", true);
        let flags = ml_flags(&second);
        assert_eq!(
            (flags[0].weight, flags[0].added),
            (5, 2),
            "upgrade adds the difference"
        );
        assert_eq!(second.risk.score, 5);

        let third = d.observe(Speaker::Caller, "a prize a prize a prize", true);
        assert!(ml_flags(&third).is_empty(), "no new points, no new flag");
        assert_eq!(third.risk.score, 5);
    }

    #[test]
    fn model_alone_cannot_reach_high() {
        let mut d = ml_detector();
        d.observe(
            Speaker::Caller,
            "claim your prize and the lottery money",
            true,
        );
        assert_eq!(d.risk().level, crate::RiskLevel::Medium);
        // A phrase rule agreeing is what tips it over.
        d.observe(Speaker::Caller, "do not tell anyone", true);
        assert_eq!(d.risk().level, crate::RiskLevel::High);
    }

    #[test]
    fn model_reads_the_whole_call_not_just_the_last_utterance() {
        let mut d = ml_detector();
        // Two words is below min_words even though "prize" is a scam word.
        assert!(ml_flags(&d.observe(Speaker::Caller, "the prize", true)).is_empty());
        let obs = d.observe(Speaker::Caller, "was sent", true);
        assert_eq!(ml_flags(&obs).len(), 1);
    }

    #[test]
    fn model_ignores_interim_results_and_the_user() {
        let mut d = ml_detector();
        let interim = d.observe(Speaker::Caller, "send a prize please thanks", false);
        assert!(ml_flags(&interim).is_empty());
        let user = d.observe(Speaker::User, "should I send a prize please thanks", true);
        assert!(user.flags.is_empty());
        assert_eq!(d.risk().score, 0);
        // Neither the interim nor the user's words reach the model later.
        let later = d.observe(Speaker::Caller, "have a nice day dear", true);
        assert!(ml_flags(&later).is_empty());
    }

    #[test]
    fn flag_position_is_a_valid_offset_into_the_utterance() {
        let mut d = ml_detector();
        let text = "claim a prize here, caf\u{e9}";
        let flag = d.observe(Speaker::Caller, text, true).flags.remove(0);
        assert_eq!(&text[..flag.match_end], text);
    }

    #[test]
    fn without_a_model_only_rules_score() {
        let mut d = CallDetector::new(Arc::new(RuleSet::from_toml(crate::DEFAULT_RULES).unwrap()));
        let obs = d.observe(Speaker::Caller, "send a prize to someone please", true);
        assert!(ml_flags(&obs).is_empty());
        assert_eq!(obs.risk.score, 0);
    }
}
