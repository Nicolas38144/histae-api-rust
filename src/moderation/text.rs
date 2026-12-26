use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use unicode_normalization::{UnicodeNormalization as _, char::is_combining_mark};

use crate::profiles::domain::{AutomatedModerationDecision, ModerationReason, ModerationStatus};

pub const TEXT_MODERATION_POLICY_VERSION: &str = "text_rules_v2_multilingual";

struct Rules {
    words: Regex,
    contact: [Regex; 4],
    spam_action: Regex,
}
static RULES: LazyLock<Result<Rules, regex::Error>> = LazyLock::new(|| {
    Ok(Rules {
        words: Regex::new(r"[a-z0-9]+")?,
        contact: [
            javascript_regex(r"\b[a-z0-9._%+-]+\s*(?:@|\bat\b)\s*[a-z0-9.-]+\.[a-z]{2,}\b")?,
            javascript_regex(
                r"(?:https?://|www\.|\b[a-z0-9-]+\.(?:com|fr|es|it|uk|net|org|io)\b)",
            )?,
            javascript_regex(r"(?:^|\s)@[a-z0-9._-]{3,32}\b")?,
            javascript_regex(r"(?:\+?\d[\s().-]*){8,}")?,
        ],
        spam_action: Regex::new(
            r"(?:contact|dm|ajoute|rejoins|gagne|gratuit|promo|join|win|free|anade|unete|gana|gratis|aggiungi|unisciti|vinci|gratuito)",
        )?,
    })
});

const INSULTS: &[&str] = &[
    "abruti",
    "abrutie",
    "connard",
    "connasse",
    "conne",
    "cretin",
    "cretine",
    "debile",
    "idiot",
    "idiote",
    "imbecile",
    "merde",
    "salope",
    "pute",
    "asshole",
    "bastard",
    "bitch",
    "moron",
    "slut",
    "whore",
    "fuck",
    "fucking",
    "stupid",
    "dumbass",
    "cabron",
    "cabrona",
    "gilipollas",
    "pendejo",
    "pendeja",
    "mierda",
    "zorra",
    "stronzo",
    "stronza",
    "coglione",
    "cogliona",
    "vaffanculo",
    "troia",
];

// ECMAScript /u (without /i): word boundaries and digits are ASCII, but
// whitespace includes BOM and excludes U+0085. These are static patterns.
fn javascript_regex(pattern: &str) -> Result<Regex, regex::Error> {
    let pattern = pattern
        .replace(r"\b", r"(?-u:\b)")
        .replace(r"\d", "[0-9]")
        .replace(r"\s", r"[\u{0009}-\u{000d}\u{0020}\u{00a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}]");
    Regex::new(&pattern)
}
const SEXUAL_TERMS: &[&str] = &[
    "baise",
    "baiser",
    "bite",
    "chatte",
    "cul",
    "escort",
    "nude",
    "nudes",
    "onlyfans",
    "porn",
    "porno",
    "pornographie",
    "sexe",
    "sexcam",
    "sugarbaby",
    "naked",
    "pornography",
    "sexting",
    "blowjob",
    "follar",
    "polla",
    "desnudo",
    "desnuda",
    "pornografia",
    "sexo",
    "scopare",
    "cazzo",
    "figa",
    "sesso",
    "nudo",
    "nuda",
];
const SPAM_TERMS: &[&str] = &[
    "bitcoin",
    "casino",
    "crypto",
    "cryptomonnaie",
    "cryptocurrency",
    "criptomoneda",
    "criptovaluta",
    "investment",
    "inversion",
    "investimento",
    "dropshipping",
    "investissement",
    "promotion",
    "promo",
    "telegram",
    "whatsapp",
    "snapchat",
    "onlyfans",
];

#[derive(Clone, Copy, Debug, Default)]
pub struct TextModerator;

impl TextModerator {
    #[cfg(feature = "webauthn-probe")]
    pub(crate) fn validate_rules() -> Result<(), &'static regex::Error> {
        RULES.as_ref().map(|_| ())
    }
    pub fn analyze(
        self,
        value: &str,
    ) -> Result<AutomatedModerationDecision, &'static regex::Error> {
        let rules = RULES.as_ref()?;
        let normalized = normalize_for_rules(value);
        let mut words = HashMap::new();
        for word in rules.words.find_iter(&normalized) {
            let count = words.entry(word.as_str()).or_insert(0_u8);
            // Only the threshold matters. Keep scanning for other reasons.
            *count = count.saturating_add(1);
        }
        let contains_any = |terms: &[&str]| terms.iter().any(|term| words.contains_key(term));
        let mut reasons = Vec::new();
        if words.values().any(|&count| count >= 5)
            || has_repeated_character_run(&normalized, 8)
            || (contains_any(SPAM_TERMS) && rules.spam_action.is_match(&normalized))
        {
            reasons.push(ModerationReason::Spam);
        }
        if contains_any(INSULTS) {
            reasons.push(ModerationReason::Insult);
        }
        if rules.contact.iter().any(|r| r.is_match(&normalized)) {
            reasons.push(ModerationReason::PersonalContact);
        }
        if contains_any(SEXUAL_TERMS) {
            reasons.push(ModerationReason::SexualContent);
        }
        Ok(AutomatedModerationDecision {
            status: if reasons.is_empty() {
                ModerationStatus::Approved
            } else {
                ModerationStatus::Pending
            },
            reasons,
            policy_version: TEXT_MODERATION_POLICY_VERSION,
        })
    }
}

fn normalize_for_rules(value: &str) -> String {
    value
        .nfkd()
        .filter(|value| !is_combining_mark(*value))
        .flat_map(char::to_lowercase)
        .collect()
}

fn has_repeated_character_run(value: &str, minimum: usize) -> bool {
    let mut previous = None;
    let mut count = 0_usize;
    for current in value.chars() {
        if matches!(current, '\n' | '\r' | '\u{2028}' | '\u{2029}') {
            previous = None;
            count = 0;
            continue;
        }
        if previous == Some(current) {
            // Once the threshold is reached no larger count changes the decision.
            count = count.saturating_add(1);
        } else {
            previous = Some(current);
            count = 1;
        }
        if count >= minimum {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_all_languages_without_trusting_a_declared_locale() {
        for text in [
            "I enjoy hiking and cooking.",
            "Me gusta viajar y cocinar.",
            "Mi piace viaggiare e cucinare.",
            "J’aime voyager et cuisiner.",
        ] {
            assert_eq!(
                TextModerator
                    .analyze(text)
                    .expect("valid moderation rules")
                    .status,
                ModerationStatus::Approved,
                "{text}"
            );
        }
        for (text, reason) in [
            ("Eres un gilipollas", ModerationReason::Insult),
            ("Sei uno stronzo", ModerationReason::Insult),
            ("You are an asshole", ModerationReason::Insult),
            ("Gana bitcoin gratis", ModerationReason::Spam),
            ("Vinci crypto gratuito", ModerationReason::Spam),
            ("Get free crypto", ModerationReason::Spam),
            ("visit example.es", ModerationReason::PersonalContact),
            ("visita example.it", ModerationReason::PersonalContact),
            ("Hello, fóllar", ModerationReason::SexualContent),
            ("ciao, sésso", ModerationReason::SexualContent),
        ] {
            assert!(
                TextModerator
                    .analyze(text)
                    .expect("valid moderation rules")
                    .reasons
                    .contains(&reason),
                "{text}"
            );
        }
    }

    #[test]
    fn matches_javascript_unicode_boundaries_digits_whitespace_and_dot() {
        for text in [
            "你example.com你",
            "你test@example.dev你",
            "hello\u{feff}@contact",
            "01\u{feff}23 45 67 89",
        ] {
            assert_eq!(
                TextModerator
                    .analyze(text)
                    .expect("valid moderation rules")
                    .reasons,
                vec![ModerationReason::PersonalContact],
                "{text:?}"
            );
        }
        for text in [
            "٠١٢٣٤٥٦٧٨٩",
            "hello\n\n\n\n\n\n\n\nworld",
            "hello\u{0085}@contact",
        ] {
            assert_eq!(
                TextModerator
                    .analyze(text)
                    .expect("valid moderation rules")
                    .status,
                ModerationStatus::Approved,
                "{text:?}"
            );
        }
    }

    #[test]
    fn repeated_words_trigger_spam_at_five_without_hiding_later_reasons() {
        let four = "café Cafe CAFÉ cafe";
        assert!(TextModerator.analyze(four).unwrap().reasons.is_empty());
        for text in [
            format!("{four} cafe crétin"),
            format!("{} crétin", "cafe ".repeat(256)),
        ] {
            assert_eq!(
                TextModerator.analyze(&text).unwrap().reasons,
                vec![ModerationReason::Spam, ModerationReason::Insult]
            );
        }
    }

    #[test]
    fn preserves_reason_order_and_nfkd_matching() {
        let result = TextModerator
            .analyze("PROMO crypto contacte moi, crétin: test@example.com sexe")
            .expect("valid moderation rules");
        assert_eq!(result.status, ModerationStatus::Pending);
        assert_eq!(
            result.reasons,
            vec![
                ModerationReason::Spam,
                ModerationReason::Insult,
                ModerationReason::PersonalContact,
                ModerationReason::SexualContent,
            ]
        );
    }

    #[test]
    fn approves_text_without_a_rule_match() {
        let result = TextModerator
            .analyze("Curieuse et voyageuse.")
            .expect("valid moderation rules");
        assert_eq!(result.status, ModerationStatus::Approved);
        assert!(result.reasons.is_empty());
        assert_eq!(result.policy_version, TEXT_MODERATION_POLICY_VERSION);
    }

    #[test]
    fn detects_the_javascript_eight_character_spam_run_without_regex_backreferences() {
        assert_eq!(
            TextModerator
                .analyze("heyyyyyyyy")
                .expect("valid moderation rules")
                .reasons,
            vec![ModerationReason::Spam]
        );
    }
}
