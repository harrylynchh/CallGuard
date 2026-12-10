//! Statistical scam classifier: TF-IDF word n-grams into logistic regression.
//!
//! The model is trained offline by `ml/train.py`, which writes
//! `detector/model.json`. This file only does inference, and its tokenizer
//! must match `TOKEN_PATTERN` in `ml/train.py`.

use std::{collections::HashMap, collections::HashSet, fmt, mem};

use serde::Deserialize;

/// The model shipped with the crate.
pub const BUNDLED_MODEL: &str = include_str!("../model.json");

const SUPPORTED_VERSION: u32 = 1;

#[derive(Debug, Clone, Deserialize)]
pub struct ParityExample {
    pub text: String,
    /// What the Python exporter scored this text.
    pub p: f64,
}

#[derive(Debug, Deserialize)]
struct RawModel {
    version: u32,
    bias: f64,
    min_words: usize,
    /// n-gram -> `[idf, weight]`
    features: HashMap<String, (f64, f64)>,
    #[serde(default)]
    parity: Vec<ParityExample>,
}

#[derive(Debug)]
pub enum ModelError {
    Json(serde_json::Error),
    UnsupportedVersion(u32),
}

impl fmt::Display for ModelError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ModelError::Json(e) => write!(f, "invalid model file: {e}"),
            ModelError::UnsupportedVersion(v) => {
                write!(
                    f,
                    "model version {v} is not supported (expected {SUPPORTED_VERSION})"
                )
            }
        }
    }
}

impl std::error::Error for ModelError {}

#[derive(Debug)]
pub struct ScamModel {
    bias: f64,
    min_words: usize,
    features: HashMap<String, (f64, f64)>,
    parity: Vec<ParityExample>,
}

impl ScamModel {
    pub fn from_json(source: &str) -> Result<Self, ModelError> {
        let raw: RawModel = serde_json::from_str(source).map_err(ModelError::Json)?;
        if raw.version != SUPPORTED_VERSION {
            return Err(ModelError::UnsupportedVersion(raw.version));
        }
        Ok(Self {
            bias: raw.bias,
            min_words: raw.min_words,
            features: raw.features,
            parity: raw.parity,
        })
    }

    /// The built-in `model.json`.
    pub fn bundled() -> Self {
        Self::from_json(BUNDLED_MODEL).expect("bundled model.json is valid")
    }

    /// Examples the exporter scored, for checking this scorer against it.
    pub fn parity_examples(&self) -> &[ParityExample] {
        &self.parity
    }

    /// Probability (0 to 1) that `text` is the caller of a scam call, or
    /// `None` when there are too few words to judge.
    pub fn predict(&self, text: &str) -> Option<f64> {
        let words = tokens(text);
        if words.len() < self.min_words {
            return None;
        }
        let mut grams: HashSet<String> = words.iter().cloned().collect();
        grams.extend(words.windows(2).map(|w| format!("{} {}", w[0], w[1])));

        let (mut norm_sq, mut dot) = (0.0, 0.0);
        for (idf, weight) in grams.iter().filter_map(|g| self.features.get(g)) {
            norm_sq += idf * idf;
            dot += idf * weight;
        }
        let z = if norm_sq > 0.0 {
            self.bias + dot / norm_sq.sqrt()
        } else {
            self.bias
        };
        Some(1.0 / (1.0 + (-z).exp()))
    }
}

/// Lowercased runs of `[a-z0-9']`, with curly apostrophes straightened.
fn tokens(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    for c in text.to_lowercase().chars() {
        let c = if c == '\u{2019}' { '\'' } else { c };
        if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '\'' {
            current.push(c);
        } else if !current.is_empty() {
            out.push(mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// z = -2 + idf*weight/norm, so "gift" alone gives z = 4.
    const TINY: &str = r#"{"version":1,"bias":-2.0,"min_words":3,
        "features":{"gift":[1.0,6.0],"irs":[1.0,3.5],"gift cards":[1.0,0.0]}}"#;

    fn sigmoid(z: f64) -> f64 {
        1.0 / (1.0 + (-z).exp())
    }

    #[test]
    fn tokenizer_lowercases_splits_and_straightens_apostrophes() {
        assert_eq!(
            tokens("Don\u{2019}t hang up! Call 555-1234, Dr. O'Neil."),
            ["don't", "hang", "up", "call", "555", "1234", "dr", "o'neil"]
        );
        assert!(tokens("... !!!").is_empty());
    }

    #[test]
    fn predicts_from_idf_weighted_normalised_features() {
        let model = ScamModel::from_json(TINY).unwrap();
        let p = |t: &str| model.predict(t).unwrap();
        // No known n-grams: just the bias.
        assert!((p("hello there friend") - sigmoid(-2.0)).abs() < 1e-12);
        // One feature: normalised to length 1.
        assert!((p("send a gift today") - sigmoid(4.0)).abs() < 1e-12);
        // Two features: dot / sqrt(2).
        let z = -2.0 + (6.0 + 3.5) / 2f64.sqrt();
        assert!((p("the irs wants a gift today") - sigmoid(z)).abs() < 1e-12);
        // Repeats don't count twice (binary features).
        assert_eq!(p("gift gift gift gift"), p("gift gift gift"));
    }

    #[test]
    fn too_few_words_gives_no_opinion() {
        let model = ScamModel::from_json(TINY).unwrap();
        assert_eq!(model.predict("gift cards"), None);
        assert_eq!(model.predict(""), None);
    }

    #[test]
    fn rejects_bad_models() {
        assert!(matches!(
            ScamModel::from_json("nope"),
            Err(ModelError::Json(_))
        ));
        let v2 = TINY.replace("\"version\":1", "\"version\":2");
        assert!(matches!(
            ScamModel::from_json(&v2),
            Err(ModelError::UnsupportedVersion(2))
        ));
    }

    #[test]
    fn bundled_model_matches_the_python_exporter() {
        let model = ScamModel::bundled();
        assert!(!model.parity_examples().is_empty());
        for example in model.parity_examples() {
            let p = model
                .predict(&example.text)
                .expect("parity texts are long enough");
            assert!(
                (p - example.p).abs() < 1e-4,
                "{:?}: rust {p}, python {}",
                example.text,
                example.p
            );
        }
    }

    #[test]
    fn bundled_model_separates_new_scam_and_legit_wording() {
        let model = ScamModel::bundled();
        let scam = [
            "To release your prize we need your credit card number and your bank account details, plus a small processing fee.",
            "Congratulations, you have won a free vacation. To claim your prize we need your credit card information and a small payment.",
            "This is the social security administration. Your account is suspended, so verify your number and bank information now.",
            "You have been selected for a federal relief payment. To release it we need your full banking details and a small administrative fee by tomorrow.",
        ];
        let legit = [
            "Hi, this is Maria from the dental office calling to confirm your cleaning on Tuesday. Would you like to reschedule?",
            "Your library book is due soon. You can return it at any branch or renew it online, and we have new arrivals you might like.",
            "Hello, this is your pharmacy. Your prescription is ready for pickup whenever you would like to come by this week.",
        ];
        for text in scam {
            let p = model.predict(text).unwrap();
            assert!(p > 0.75, "scam scored {p}: {text}");
        }
        for text in legit {
            let p = model.predict(text).unwrap();
            assert!(p < 0.25, "legit scored {p}: {text}");
        }
    }
}
