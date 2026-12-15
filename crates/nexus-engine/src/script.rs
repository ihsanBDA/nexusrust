//! User script and stylesheet injection.

use url::Url;

/// When a script runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectionTime {
    /// Before the document parses: fingerprint patches, force-dark.
    DocumentStart,
    /// After the DOM is ready: reader tools, page hooks.
    DocumentEnd,
}

/// Which JavaScript world the script runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptWorld {
    /// The page's own world. Page scripts can see and tamper with it.
    Main,
    /// An isolated world, invisible to the page. Preferred for browser UI.
    Isolated,
}

/// One script injected into matching pages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserScript {
    /// Stable name, shown in the diagnostics panel.
    pub name: String,
    /// URL patterns the script applies to; empty means every page.
    pub matches: Vec<String>,
    /// Script source.
    pub source: String,
    /// When to run.
    pub at: InjectionTime,
    /// Which world to run in.
    pub world: ScriptWorld,
}

impl UserScript {
    /// Whether this script applies to `url`.
    #[must_use]
    pub fn applies_to(&self, url: &Url) -> bool {
        if self.matches.is_empty() {
            return true;
        }
        let href = url.as_str();
        self.matches
            .iter()
            .any(|pattern| match_pattern(pattern, href))
    }
}

/// Minimal glob matcher for `*://host/path*` style patterns.
///
/// `*` matches any run of characters; everything else is literal. A pattern
/// without `*` must equal the URL exactly.
fn match_pattern(pattern: &str, href: &str) -> bool {
    let parts: Vec<&str> = pattern.split('*').collect();
    if parts.len() == 1 {
        return pattern == href;
    }
    let mut rest = href;
    let first = parts[0];
    if !rest.starts_with(first) {
        return false;
    }
    rest = &rest[first.len()..];
    for (index, part) in parts.iter().enumerate().skip(1) {
        if part.is_empty() {
            continue;
        }
        if index == parts.len() - 1 {
            return rest.ends_with(part);
        }
        match rest.find(part) {
            Some(position) => rest = &rest[position + part.len()..],
            None => return false,
        }
    }
    true
}

/// Supplies the scripts that apply to a URL.
pub trait ScriptProvider: Send + Sync {
    /// Scripts for `url`, in injection order.
    fn scripts_for(&self, url: &Url) -> Vec<UserScript>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn script(matches: &[&str]) -> UserScript {
        UserScript {
            name: "test".to_owned(),
            matches: matches.iter().map(|m| (*m).to_owned()).collect(),
            source: String::new(),
            at: InjectionTime::DocumentStart,
            world: ScriptWorld::Main,
        }
    }

    fn url(raw: &str) -> Url {
        Url::parse(raw).expect("test url parses")
    }

    #[test]
    fn empty_matches_apply_everywhere() {
        assert!(script(&[]).applies_to(&url("https://example.com/")));
    }

    #[test]
    fn host_glob_matches_any_path() {
        let script = script(&["*://example.com/*"]);
        assert!(script.applies_to(&url("https://example.com/a/b?c=d")));
        assert!(!script.applies_to(&url("https://other.example/")));
    }

    #[test]
    fn exact_pattern_requires_exact_url() {
        let script = script(&["https://example.com/only"]);
        assert!(script.applies_to(&url("https://example.com/only")));
        assert!(!script.applies_to(&url("https://example.com/only/")));
    }

    #[test]
    fn prefix_glob_matches() {
        let script = script(&["https://example.com/docs*"]);
        assert!(script.applies_to(&url("https://example.com/docs/intro")));
        assert!(!script.applies_to(&url("https://example.com/blog")));
    }
}
