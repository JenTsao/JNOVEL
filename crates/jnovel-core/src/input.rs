use std::sync::LazyLock;

use regex::Regex;
use url::Url;

use crate::models::ParsedInput;

static RE_NUMERIC_ID: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\d{3,20}$").unwrap());
static RE_FANQIE_PAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"fanqienovel\.com/page/(\d+)").unwrap());
static RE_FANQIE_SHORT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:fanqienovel\.com|changdunovel\.com)/t/[A-Za-z0-9_-]+").unwrap()
});
static RE_QIMAO_BOOK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:qimao\.com/shuku|app-share\.wtzw\.com/article-detail)/(\d+)").unwrap()
});

const SHORT_LINK_ALLOWED_HOSTS: &[&str] = &["fanqienovel.com", "changdunovel.com"];

pub fn is_allowed_short_link_host(raw_url: &str) -> bool {
    let Ok(url) = Url::parse(raw_url) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let lower = host.to_ascii_lowercase();
    SHORT_LINK_ALLOWED_HOSTS
        .iter()
        .any(|allowed| lower == *allowed || lower.ends_with(&format!(".{allowed}")))
}

/// Parses a single unified search/input box string into a structured action.
/// `rule_prefixes` contains `(source_id, url_prefix)` pairs for enabled rule-engine sources.
pub fn parse_smart_input(
    raw: &str,
    rule_prefixes: &[(String, String)],
    qimao_enabled: bool,
) -> ParsedInput {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ParsedInput::Keyword {
            text: String::new(),
        };
    }

    if RE_NUMERIC_ID.is_match(trimmed) {
        let mut candidates = vec!["tomato".to_string()];
        if qimao_enabled {
            candidates.push("qimao-skeleton".to_string());
        }
        return ParsedInput::NumericId {
            id: trimmed.to_string(),
            candidate_sources: candidates,
        };
    }

    if let Some(cap) = RE_FANQIE_PAGE.captures(trimmed) {
        let id = cap[1].to_string();
        return ParsedInput::BookUrl {
            source_id: "tomato".to_string(),
            normalized_url: format!("https://fanqienovel.com/page/{id}"),
            book_id: id,
        };
    }

    if let Ok(url) = Url::parse(trimmed) {
        let host = url.host_str().unwrap_or_default().to_ascii_lowercase();
        if host.contains("fanqienovel.com") || host.contains("changdunovel.com") {
            for (k, v) in url.query_pairs() {
                if (k == "book_id" || k == "bookId") && RE_NUMERIC_ID.is_match(&v) {
                    let id = v.into_owned();
                    return ParsedInput::BookUrl {
                        source_id: "tomato".to_string(),
                        normalized_url: format!("https://fanqienovel.com/page/{id}"),
                        book_id: id,
                    };
                }
            }
        }
    }

    if RE_FANQIE_SHORT.is_match(trimmed) {
        let candidate_url = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("https://{trimmed}")
        };
        if is_allowed_short_link_host(&candidate_url) {
            return ParsedInput::ShortLink {
                source_id: "tomato".to_string(),
                url: candidate_url,
            };
        }
    }

    if let Some(cap) = RE_QIMAO_BOOK.captures(trimmed) {
        let id = cap[1].to_string();
        return ParsedInput::BookUrl {
            source_id: "qimao-skeleton".to_string(),
            normalized_url: format!("https://www.qimao.com/shuku/{id}/"),
            book_id: id,
        };
    }

    if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        let lower = trimmed.to_ascii_lowercase();
        for (source_id, prefix) in rule_prefixes {
            let norm_prefix = prefix.trim_end_matches('/').to_ascii_lowercase();
            if !norm_prefix.is_empty() && lower.starts_with(&norm_prefix) {
                return ParsedInput::BookUrl {
                    source_id: source_id.clone(),
                    book_id: trimmed.to_string(),
                    normalized_url: trimmed.to_string(),
                };
            }
        }
    }

    ParsedInput::Keyword {
        text: trimmed.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_input_forms() {
        let rules = vec![(
            "demo-rule".to_string(),
            "https://books.example.com".to_string(),
        )];

        assert_eq!(
            parse_smart_input("7123456789", &rules, true),
            ParsedInput::NumericId {
                id: "7123456789".to_string(),
                candidate_sources: vec!["tomato".to_string(), "qimao-skeleton".to_string()],
            }
        );

        assert_eq!(
            parse_smart_input(
                "https://fanqienovel.com/page/7123456789?enter_from=x",
                &rules,
                false
            ),
            ParsedInput::BookUrl {
                source_id: "tomato".to_string(),
                book_id: "7123456789".to_string(),
                normalized_url: "https://fanqienovel.com/page/7123456789".to_string(),
            }
        );

        assert_eq!(
            parse_smart_input(
                "https://changdunovel.com/share?bookId=99887766",
                &rules,
                false
            ),
            ParsedInput::BookUrl {
                source_id: "tomato".to_string(),
                book_id: "99887766".to_string(),
                normalized_url: "https://fanqienovel.com/page/99887766".to_string(),
            }
        );

        assert_eq!(
            parse_smart_input("https://www.qimao.com/shuku/123456/", &rules, false),
            ParsedInput::BookUrl {
                source_id: "qimao-skeleton".to_string(),
                book_id: "123456".to_string(),
                normalized_url: "https://www.qimao.com/shuku/123456/".to_string(),
            }
        );

        assert_eq!(
            parse_smart_input("https://fanqienovel.com/t/AbC123/", &rules, false),
            ParsedInput::ShortLink {
                source_id: "tomato".to_string(),
                url: "https://fanqienovel.com/t/AbC123/".to_string(),
            }
        );

        assert_eq!(
            parse_smart_input("https://books.example.com/book/42/", &rules, false),
            ParsedInput::BookUrl {
                source_id: "demo-rule".to_string(),
                book_id: "https://books.example.com/book/42/".to_string(),
                normalized_url: "https://books.example.com/book/42/".to_string(),
            }
        );

        assert_eq!(
            parse_smart_input("诡秘之主", &rules, false),
            ParsedInput::Keyword {
                text: "诡秘之主".to_string(),
            }
        );
    }

    #[test]
    fn short_link_allowlist_blocks_arbitrary_domains() {
        assert!(is_allowed_short_link_host("https://fanqienovel.com/t/xyz"));
        assert!(!is_allowed_short_link_host("https://evil.example/t/xyz"));
        assert!(!is_allowed_short_link_host(
            "https://fanqienovel.com.evil.example/t/xyz"
        ));
    }
}
