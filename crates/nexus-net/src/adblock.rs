//! `adblock-rust` implementation of [`FilterEngine`].
//!
//! `adblock-rust` builds an immutable index, so adding or removing a list means
//! building a new engine: the filter texts are kept and replayed. That is fine
//! at startup and on a settings change, and it never happens per request.
//!
//! Network rules only. Cosmetic rules (element hiding, scriptlets) do not affect
//! a network verdict; they are applied as page CSS/JS in a later phase.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use adblock::engine::Engine;
use adblock::lists::{FilterSet, ParseOptions};
use adblock::request::Request as AdblockRequest;
use nexus_core::{BlockReason, ResourceKind};
use url::Url;

use crate::error::NetError;
use crate::filter::{FilterEngine, FilterStats, FilterVerdict};
use crate::request::RequestMeta;

/// Filter engine backed by `adblock-rust`.
#[derive(Default)]
pub struct AdblockFilter {
    engine: Engine,
    /// Filter texts by list name, replayed when the engine is rebuilt.
    lists: BTreeMap<String, String>,
    rules: u64,
    blocked: AtomicU64,
}

impl AdblockFilter {
    /// An engine with no lists: everything is allowed.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Number of loaded lists.
    #[must_use]
    pub fn list_names(&self) -> Vec<&str> {
        self.lists.keys().map(String::as_str).collect()
    }
}

impl FilterEngine for AdblockFilter {
    fn load_list(&mut self, name: &str, text: &str) -> Result<usize, NetError> {
        if name.trim().is_empty() {
            return Err(NetError::FilterList(
                "a filter list needs a name".to_owned(),
            ));
        }
        // An empty list is a removal, not a rule set: startup may call this with
        // a list the user disabled.
        if text.trim().is_empty() {
            self.lists.remove(name);
            self.rebuild();
            return Ok(0);
        }
        let added = count_rules(text);
        self.lists.insert(name.to_owned(), text.to_owned());
        self.rebuild();
        Ok(added)
    }

    fn remove_list(&mut self, name: &str) {
        if self.lists.remove(name).is_some() {
            self.rebuild();
        }
    }

    fn check(&self, request: &RequestMeta) -> FilterVerdict {
        // `adblock-rust` cannot match a URL without a host (`data:`, `blob:`),
        // and those cannot be advertised against anyway.
        let Some(host) = request.url.host_str() else {
            return FilterVerdict::Allow;
        };
        if host.is_empty() {
            return FilterVerdict::Allow;
        }
        if self.lists.is_empty() {
            return FilterVerdict::Allow;
        }

        let source = request
            .initiator
            .as_ref()
            .map_or_else(|| request.url.as_str(), Url::as_str);
        let kind = request_kind(request.kind);
        let Ok(adblock_request) =
            AdblockRequest::new(request.url.as_str(), source, kind, request.method.as_str())
        else {
            return FilterVerdict::Allow;
        };

        let result = self.engine.check_network_request(&adblock_request);
        if !result.should_block() {
            return FilterVerdict::Allow;
        }
        self.blocked.fetch_add(1, Ordering::Relaxed);
        // `$redirect` rules carry a resource id, not a URL: serving it needs the
        // bundled adblock resources. Until those ship, the request is dropped
        // instead of being fetched from the tracker it was meant to replace.
        FilterVerdict::Block(BlockReason::Ad)
    }

    fn stats(&self) -> FilterStats {
        FilterStats {
            blocked: self.blocked.load(Ordering::Relaxed),
            rules: self.rules,
            lists: u32::try_from(self.lists.len()).unwrap_or(u32::MAX),
        }
    }
}

// `adblock-rust`'s `Engine` has no `Debug`; the useful state is the counters.
impl std::fmt::Debug for AdblockFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdblockFilter")
            .field("lists", &self.lists.len())
            .field("rules", &self.rules)
            .finish_non_exhaustive()
    }
}

impl AdblockFilter {
    fn rebuild(&mut self) {
        let mut set = FilterSet::new(false);
        for text in self.lists.values() {
            set.add_filter_list(text.clone(), ParseOptions::default());
        }
        self.engine = Engine::new_with_filter_set(set);
        self.rules = self
            .lists
            .values()
            .map(|text| count_rules(text) as u64)
            .sum();
    }
}

/// Lines that `adblock-rust` may turn into a rule: no blanks, no `!` comments,
/// no `[Adblock Plus 2.0]` header.
fn count_rules(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let line = line.trim();
            !line.is_empty() && !line.starts_with('!') && !line.starts_with('[')
        })
        .count()
}

/// `adblock-rust` request type names.
const fn request_kind(kind: ResourceKind) -> &'static str {
    match kind {
        ResourceKind::Document => "document",
        ResourceKind::Script => "script",
        ResourceKind::Stylesheet => "stylesheet",
        ResourceKind::Image => "image",
        ResourceKind::Font => "font",
        ResourceKind::Media => "media",
        ResourceKind::Xhr => "xmlhttprequest",
        ResourceKind::Other => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIST: &str = r"
! Title: test list
[Adblock Plus 2.0]
||doubleclick.net^
||tracker.example^$third-party
@@||cdn.example/pixel.png
";

    fn request(url: &str, source: Option<&str>, kind: ResourceKind) -> RequestMeta {
        let mut request = RequestMeta::document(Url::parse(url).expect("url"));
        request.kind = kind;
        request.initiator = source.map(|raw| Url::parse(raw).expect("source"));
        request
    }

    fn filter() -> AdblockFilter {
        let mut filter = AdblockFilter::new();
        let added = filter.load_list("test", LIST).expect("list loads");
        // Three rules; the comment and the header are not rules.
        assert_eq!(added, 3);
        filter
    }

    #[test]
    fn blocks_a_listed_host() {
        let filter = filter();
        let verdict = filter.check(&request(
            "https://ads.doubleclick.net/a.js",
            None,
            ResourceKind::Script,
        ));
        assert_eq!(verdict, FilterVerdict::Block(BlockReason::Ad));
        assert_eq!(filter.stats().blocked, 1);
    }

    #[test]
    fn allows_an_unlisted_host() {
        let filter = filter();
        let verdict = filter.check(&request(
            "https://example.com/a.js",
            None,
            ResourceKind::Script,
        ));
        assert_eq!(verdict, FilterVerdict::Allow);
        assert_eq!(filter.stats().blocked, 0);
    }

    #[test]
    fn a_third_party_rule_needs_a_different_initiator() {
        let filter = filter();
        let third_party = filter.check(&request(
            "https://tracker.example/p.gif",
            Some("https://shop.example/"),
            ResourceKind::Image,
        ));
        assert_eq!(third_party, FilterVerdict::Block(BlockReason::Ad));
        let first_party = filter.check(&request(
            "https://tracker.example/p.gif",
            Some("https://tracker.example/"),
            ResourceKind::Image,
        ));
        assert_eq!(first_party, FilterVerdict::Allow);
    }

    #[test]
    fn an_exception_rule_wins() {
        let filter = filter();
        let verdict = filter.check(&request(
            "https://cdn.example/pixel.png",
            Some("https://shop.example/"),
            ResourceKind::Image,
        ));
        assert_eq!(verdict, FilterVerdict::Allow);
    }

    #[test]
    fn removing_a_list_unblocks_and_an_empty_list_is_a_removal() {
        let mut filter = filter();
        assert_eq!(filter.list_names(), vec!["test"]);
        filter.remove_list("test");
        assert_eq!(filter.list_names(), Vec::<&str>::new());
        let verdict = filter.check(&request(
            "https://ads.doubleclick.net/a.js",
            None,
            ResourceKind::Script,
        ));
        assert_eq!(verdict, FilterVerdict::Allow);

        filter.load_list("test", LIST).expect("reload");
        filter.load_list("test", "").expect("empty removes");
        assert_eq!(filter.stats().lists, 0);
        assert_eq!(filter.stats().rules, 0);
    }

    #[test]
    fn a_nameless_list_is_refused() {
        let mut filter = AdblockFilter::new();
        assert!(filter.load_list("  ", LIST).is_err());
    }

    #[test]
    fn urls_without_a_host_are_never_blocked() {
        let filter = filter();
        // A data: URL has no host, so no rule can match it.
        let mut request = RequestMeta::document(Url::parse("https://example.com/").expect("url"));
        request.url = Url::parse("data:text/plain,hi").expect("data url");
        assert_eq!(filter.check(&request), FilterVerdict::Allow);
    }

    #[test]
    fn rules_and_lists_are_counted() {
        let filter = filter();
        let stats = filter.stats();
        assert_eq!(stats.lists, 1);
        assert_eq!(stats.rules, 3);
    }
}
