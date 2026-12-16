//! Omnibox input classification and suggestion ranking.
//!
//! One field does navigation, search, commands and arithmetic. The rules are
//! pure so the precedence is testable: command, then calculator, then URL,
//! then search.

use url::Url;

use crate::error::UiError;

/// A `:command` from the omnibox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OmniboxCommand {
    /// `:settings`
    Settings,
    /// `:containers`
    Containers,
    /// `:limits`
    Limits,
    /// `:downloads`
    Downloads,
    /// `:history`
    History,
    /// `:bookmarks`
    Bookmarks,
    /// `:vault` - the password vault
    Vault,
    /// `:reader` - reader mode for the active page
    Reader,
    /// `:pip` - move the page video to a floating window
    Pip,
    /// `:lite` - toggle text-only mode
    Lite,
    /// `:private` - open a private tab
    Private,
    /// `:extensions`
    Extensions,
    /// `:clear` - clear browsing data
    ClearData,
}

impl OmniboxCommand {
    /// Parses the command name without the leading colon.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "settings" => Some(Self::Settings),
            "containers" => Some(Self::Containers),
            "limits" => Some(Self::Limits),
            "downloads" => Some(Self::Downloads),
            "history" => Some(Self::History),
            "bookmarks" => Some(Self::Bookmarks),
            "vault" => Some(Self::Vault),
            "reader" => Some(Self::Reader),
            "pip" => Some(Self::Pip),
            "lite" => Some(Self::Lite),
            "private" => Some(Self::Private),
            "extensions" => Some(Self::Extensions),
            "clear" => Some(Self::ClearData),
            _ => None,
        }
    }
}

/// What the omnibox decided the input means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OmniboxInput {
    /// Navigate to this URL.
    Url(Url),
    /// Search the default engine for this text.
    Search(String),
    /// Run a browser command.
    Command(OmniboxCommand),
    /// Evaluate this arithmetic expression.
    Calculator(String),
}

/// Classifies one omnibox submission.
pub fn parse_omnibox(input: &str) -> Result<OmniboxInput, UiError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(UiError::EmptyInput);
    }
    if let Some(name) = trimmed.strip_prefix(':') {
        return OmniboxCommand::parse(name)
            .map(OmniboxInput::Command)
            .ok_or_else(|| UiError::UnknownCommand(name.to_owned()));
    }
    if is_calculator(trimmed) {
        return Ok(OmniboxInput::Calculator(trimmed.to_owned()));
    }
    if let Some(url) = as_url(trimmed) {
        return Ok(OmniboxInput::Url(url));
    }
    Ok(OmniboxInput::Search(trimmed.to_owned()))
}

/// Arithmetic: digits plus an explicit binary operator, nothing else.
fn is_calculator(input: &str) -> bool {
    let has_digit = input.chars().any(|c| c.is_ascii_digit());
    let has_operator = input
        .chars()
        .any(|c| matches!(c, '+' | '*' | '/' | '%' | '^'));
    let only_expression_chars = input.chars().all(|c| {
        c.is_ascii_digit() || matches!(c, '.' | '+' | '-' | '*' | '/' | '%' | '^' | '(' | ')' | ' ')
    });
    has_digit && has_operator && only_expression_chars
}

fn as_url(input: &str) -> Option<Url> {
    if input.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = input.to_ascii_lowercase();
    for scheme in ["http://", "https://", "file://", "about:", "data:"] {
        if lower.starts_with(scheme) {
            return Url::parse(input).ok();
        }
    }
    let host = bare_host(input);
    let is_ip = host.parse::<std::net::Ipv4Addr>().is_ok()
        || host
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .is_some_and(|inner| inner.parse::<std::net::Ipv6Addr>().is_ok());
    let is_localhost = host.eq_ignore_ascii_case("localhost");
    if is_ip || is_localhost || has_alphabetic_tld(host) {
        // Local devices and LAN servers rarely speak TLS: default them to HTTP
        // so a typed address works on the first try. Public hosts get HTTPS.
        let scheme = if nexus_core::is_local_host(host) {
            "http"
        } else {
            "https"
        };
        return Url::parse(&format!("{scheme}://{input}")).ok();
    }
    None
}

/// Host part of a bare authority: no path, query, fragment, user info or port.
fn bare_host(input: &str) -> &str {
    let authority = input.split(['/', '?', '#']).next().unwrap_or(input);
    let authority = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    if let Some(rest) = authority.strip_prefix('[') {
        // Bracketed IPv6, optionally followed by :port.
        return rest.split_once(']').map_or(rest, |(host, _)| host);
    }
    match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    }
}

fn has_alphabetic_tld(host: &str) -> bool {
    let Some((_, tld)) = host.rsplit_once('.') else {
        return false;
    };
    tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())
}

/// Where a suggestion came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum SuggestionKind {
    /// A `:command`.
    Command,
    /// An open tab.
    OpenTab,
    /// A bookmark.
    Bookmark,
    /// A history entry.
    History,
    /// A direct URL guess.
    Url,
    /// A search query.
    Search,
}

/// One omnibox suggestion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    /// Source of the suggestion.
    pub kind: SuggestionKind,
    /// Main line.
    pub title: String,
    /// Secondary line, for example the URL.
    pub subtitle: String,
    /// Ranking score, filled in by [`rank_suggestions`].
    pub score: u32,
}

impl Suggestion {
    /// A suggestion with no score yet.
    #[must_use]
    pub fn new(
        kind: SuggestionKind,
        title: impl Into<String>,
        subtitle: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            title: title.into(),
            subtitle: subtitle.into(),
            score: 0,
        }
    }
}

/// Scores and sorts suggestions for `input`, highest first, at most `limit`.
///
/// Exact match beats prefix, prefix beats a match at a word start, which beats
/// a match inside a word. Ties prefer the more specific kind, then the shorter
/// title. Candidates that do not match are dropped.
#[must_use]
pub fn rank_suggestions(input: &str, candidates: Vec<Suggestion>, limit: usize) -> Vec<Suggestion> {
    let needle = input.trim().to_ascii_lowercase();
    if needle.is_empty() || limit == 0 {
        return Vec::new();
    }
    let mut scored: Vec<Suggestion> = candidates
        .into_iter()
        .filter_map(|mut suggestion| {
            let haystack = suggestion.title.to_ascii_lowercase();
            let base = if haystack == needle {
                1_000
            } else if haystack.starts_with(&needle) {
                800
            } else if haystack
                .split([' ', '-', '_', '.', '/'])
                .any(|word| word.starts_with(&needle))
            {
                600
            } else if haystack.contains(&needle) {
                400
            } else {
                return None;
            };
            suggestion.score = base + (100_u32).saturating_sub(haystack.len().min(100) as u32);
            Some(suggestion)
        })
        .collect();
    scored.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.title.len().cmp(&b.title.len()))
    });
    scored.truncate(limit);
    scored
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("test url parses")
    }

    #[test]
    fn empty_input_is_an_error() {
        assert_eq!(parse_omnibox("   "), Err(UiError::EmptyInput));
    }

    #[test]
    fn command_is_recognised() {
        assert_eq!(
            parse_omnibox(":settings"),
            Ok(OmniboxInput::Command(OmniboxCommand::Settings))
        );
        assert_eq!(
            parse_omnibox(":limits"),
            Ok(OmniboxInput::Command(OmniboxCommand::Limits))
        );
    }

    #[test]
    fn unknown_command_is_rejected() {
        assert_eq!(
            parse_omnibox(":nope"),
            Err(UiError::UnknownCommand("nope".to_owned()))
        );
    }

    #[test]
    fn full_url_is_navigated() {
        assert_eq!(
            parse_omnibox("https://example.com/a?b=c"),
            Ok(OmniboxInput::Url(url("https://example.com/a?b=c")))
        );
    }

    #[test]
    fn bare_domain_gets_https() {
        assert_eq!(
            parse_omnibox("example.com/docs"),
            Ok(OmniboxInput::Url(url("https://example.com/docs")))
        );
    }

    #[test]
    fn localhost_with_port_is_a_url() {
        assert_eq!(
            parse_omnibox("localhost:3000"),
            Ok(OmniboxInput::Url(url("http://localhost:3000")))
        );
    }

    #[test]
    fn ip_with_port_is_a_url() {
        assert_eq!(
            parse_omnibox("127.0.0.1:8080/admin"),
            Ok(OmniboxInput::Url(url("http://127.0.0.1:8080/admin")))
        );
    }

    #[test]
    fn internal_schemes_are_urls() {
        assert_eq!(
            parse_omnibox("about:blank"),
            Ok(OmniboxInput::Url(url("about:blank")))
        );
    }

    #[test]
    fn plain_words_are_a_search() {
        assert_eq!(
            parse_omnibox("rust borrow checker"),
            Ok(OmniboxInput::Search("rust borrow checker".to_owned()))
        );
    }

    #[test]
    fn decimal_number_is_a_search_not_a_domain() {
        assert_eq!(
            parse_omnibox("2.5"),
            Ok(OmniboxInput::Search("2.5".to_owned()))
        );
    }

    #[test]
    fn arithmetic_is_a_calculator_expression() {
        assert_eq!(
            parse_omnibox("(12 + 30) * 2"),
            Ok(OmniboxInput::Calculator("(12 + 30) * 2".to_owned()))
        );
    }

    #[test]
    fn negative_number_is_a_search() {
        assert_eq!(
            parse_omnibox("-5"),
            Ok(OmniboxInput::Search("-5".to_owned()))
        );
    }

    #[test]
    fn ranking_puts_exact_match_first() {
        let ranked = rank_suggestions(
            "rust",
            vec![
                Suggestion::new(
                    SuggestionKind::History,
                    "Rust weekly",
                    "https://rust.example/",
                ),
                Suggestion::new(SuggestionKind::Bookmark, "rust", "https://rust-lang.org/"),
                Suggestion::new(SuggestionKind::Search, "rustacean", ""),
            ],
            3,
        );
        assert_eq!(ranked[0].title, "rust");
        assert_eq!(ranked.len(), 3);
    }

    #[test]
    fn ranking_drops_non_matches_and_respects_the_limit() {
        let ranked = rank_suggestions(
            "rust",
            vec![
                Suggestion::new(SuggestionKind::History, "rust", ""),
                Suggestion::new(SuggestionKind::History, "rust book", ""),
                Suggestion::new(SuggestionKind::History, "python", ""),
            ],
            1,
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].title, "rust");
    }

    #[test]
    fn ranking_is_case_insensitive() {
        let ranked = rank_suggestions(
            "RUST",
            vec![Suggestion::new(SuggestionKind::History, "rust-lang", "")],
            5,
        );
        assert_eq!(ranked.len(), 1);
    }

    #[test]
    fn ranking_prefers_a_word_start_over_a_mid_word_match() {
        let ranked = rank_suggestions(
            "book",
            vec![
                Suggestion::new(SuggestionKind::History, "facebook", ""),
                Suggestion::new(SuggestionKind::History, "book marks", ""),
            ],
            5,
        );
        assert_eq!(ranked[0].title, "book marks");
    }

    #[test]
    fn empty_input_ranks_nothing() {
        assert!(
            rank_suggestions("  ", vec![Suggestion::new(SuggestionKind::Url, "x", "")], 5)
                .is_empty()
        );
    }
}
