//! Reading UTM parameters from a destination URL.

use crate::form;
use serde::Serialize;

/// The five UTM parameters read from a destination URL's query string. A missing parameter
/// is "".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Utm {
    pub utm_source: String,
    pub utm_medium: String,
    pub utm_campaign: String,
    pub utm_content: String,
    pub utm_term: String,
}

/// Reads the UTM parameters from `url`'s query string, ignoring any `#fragment`. Values are
/// percent-decoded, and the first occurrence of each parameter wins.
pub fn utm_of(url: &str) -> Utm {
    let head = url.split('#').next().unwrap_or("");
    let Some((_, query)) = head.split_once('?') else {
        return Utm::default();
    };
    let pairs = form::parse(query);
    let value = |name| form::get(&pairs, name).unwrap_or("").to_string();
    Utm {
        utm_source: value("utm_source"),
        utm_medium: value("utm_medium"),
        utm_campaign: value("utm_campaign"),
        utm_content: value("utm_content"),
        utm_term: value("utm_term"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_all_five_utm_parameters_and_decodes_them() {
        let u = utm_of("https://example.com/pricing?utm_source=news%20letter&utm_medium=email&utm_campaign=spring+sale&utm_content=hero&utm_term=crm");
        assert_eq!(u.utm_source, "news letter");
        assert_eq!(u.utm_medium, "email");
        assert_eq!(u.utm_campaign, "spring sale");
        assert_eq!(u.utm_content, "hero");
        assert_eq!(u.utm_term, "crm");
    }

    #[test]
    fn ignores_the_fragment_and_unrelated_parameters() {
        let u = utm_of("https://example.com/?ref=x&utm_campaign=launch#utm_source=nope");
        assert_eq!(u.utm_campaign, "launch");
        assert_eq!(u.utm_source, "");
    }

    #[test]
    fn first_occurrence_wins() {
        let u = utm_of("https://example.com/?utm_campaign=first&utm_campaign=second");
        assert_eq!(u.utm_campaign, "first");
    }

    #[test]
    fn a_url_without_a_query_has_no_utm_parameters() {
        assert_eq!(utm_of("https://example.com/a"), Utm::default());
        assert_eq!(
            utm_of("https://example.com/a#x?utm_campaign=y"),
            Utm::default()
        );
    }
}
