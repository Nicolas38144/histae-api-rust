use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Language {
    #[default]
    Fr,
    En,
    Es,
    It,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::Fr, Self::En, Self::Es, Self::It];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fr => "fr",
            Self::En => "en",
            Self::Es => "es",
            Self::It => "it",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "fr" => Some(Self::Fr),
            "en" => Some(Self::En),
            "es" => Some(Self::Es),
            "it" => Some(Self::It),
            _ => None,
        }
    }

    /// Select supported primary tags by quality, preserving header order on ties.
    /// Malformed, oversized and unsupported headers have a deterministic French fallback.
    pub fn negotiate(value: &str) -> Self {
        if value.len() > 1024 {
            return Self::Fr;
        }
        let mut best = None;
        for item in value.split(',').take(32) {
            let item = item.trim_matches([' ', '\t']);
            let (tag, quality) = match item.split_once(';') {
                Some((tag, parameter)) => {
                    let Some(quality) = parse_quality(parameter.trim_start_matches([' ', '\t']))
                    else {
                        continue;
                    };
                    (tag.trim_end_matches([' ', '\t']), quality)
                }
                None => (item, 1000),
            };
            let mut subtags = tag.split('-');
            let primary = subtags.next().unwrap_or_default().to_ascii_lowercase();
            let Some(language) = Self::parse(&primary) else {
                continue;
            };
            if !subtags.all(|part| {
                (1..=8).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_alphanumeric())
            }) {
                continue;
            }
            if quality > 0 && best.is_none_or(|(_, q)| quality > q) {
                best = Some((language, quality));
            }
        }
        best.map_or(Self::Fr, |(language, _)| language)
    }
}

// HTTP qvalue (RFC 9110, section 12.4.2), expressed in thousandths.
fn parse_quality(parameter: &str) -> Option<u16> {
    let raw = parameter
        .strip_prefix("q=")
        .or_else(|| parameter.strip_prefix("Q="))?;
    let (whole, fraction) = raw.split_once('.').unwrap_or((raw, ""));
    if fraction.len() > 3 || !fraction.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    match whole {
        "0" if fraction.is_empty() => Some(0),
        "0" => {
            let scale = match fraction.len() {
                1 => 100,
                2 => 10,
                _ => 1,
            };
            fraction.parse::<u16>().ok()?.checked_mul(scale)
        }
        "1" if fraction.bytes().all(|b| b == b'0') => Some(1000),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn negotiates_quality_regions_and_safe_fallbacks() {
        for (header, expected) in [
            ("de, it-IT;q=0.8, en;q=0.5", Language::It),
            ("en-US,en;q=0.9,fr;q=0.8", Language::En),
            ("es;q=0.5,it;q=0.5", Language::Es),
            ("es;q=0,it;q=1", Language::It),
            ("de, *;q=0.5", Language::Fr),
            ("en;q=NaN,es;q=2,fr", Language::Fr),
            ("IT-it", Language::It),
        ] {
            assert_eq!(Language::negotiate(header), expected, "{header}");
        }
        assert_eq!(Language::negotiate(&"x".repeat(1025)), Language::Fr);
        assert!(serde_json::from_str::<Language>("\"de\"").is_err());
    }

    #[test]
    fn ignores_only_the_malformed_language_range() {
        for invalid in [
            "en-",
            "en--US",
            "en-US-",
            "en-123456789",
            "en-U_S",
            "en-é",
            "en;q=0.1;q=1",
            "en;q=1; q=1",
            "en;q=1;Q=1",
            "en;q=1;",
            "en;other=1",
            "en;q=1e0",
            "en;q=+1",
            "en;q=.9",
            "en;q=01",
            "en;q=0.9999",
            "en;q=1.0000",
            "en;q=1.001",
            "en;q=1..",
            "en;q=",
            "en;q= 1",
        ] {
            assert_eq!(Language::negotiate(invalid), Language::Fr, "{invalid}");
            let header = format!("{invalid}, it;q=0.001");
            assert_eq!(Language::negotiate(&header), Language::It, "{header}");
        }
    }

    #[test]
    fn accepts_http_weights_and_keeps_header_order_on_ties() {
        for (header, expected) in [
            ("es-419;q=0.001, en;q=0.", Language::Es),
            ("en-Latn-US;q=1., it", Language::En),
            ("IT-abcdefgh ;\tQ=1.000, en;q=1", Language::It),
            ("es;q=0.8, it;q=0.800", Language::Es),
            ("it;q=0.09, en;q=0.091", Language::En),
            ("en;q=0.000, es;q=0", Language::Fr),
        ] {
            assert_eq!(Language::negotiate(header), expected, "{header}");
        }
    }
}
