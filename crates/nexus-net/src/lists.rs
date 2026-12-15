//! Filter list loading.
//!
//! A starter list ships in the binary so filtering works on the first run, and
//! any `*.txt` file dropped into `<profile>/filters` is loaded next to it. Real
//! EasyList/EasyPrivacy files go there unchanged: the same rule syntax is used.
//!
//! The starter list is deliberately small and host-based. It is not a
//! replacement for EasyList; it is the floor, not the ceiling.

use std::path::Path;

use crate::error::NetError;
use crate::filter::{FilterEngine, FilterStats};

/// Name of the built-in list.
pub const STARTER_LIST_NAME: &str = "nexus-starter";

/// Small starter list: the ad and tracker hosts seen on most pages.
pub const STARTER_LIST: &str = "\
! Title: NexusRust starter list
! Small on purpose. Drop EasyList in <profile>/filters for full coverage.
||doubleclick.net^
||googlesyndication.com^
||googletagservices.com^
||googletagmanager.com^
||google-analytics.com^
||adservice.google.com^
||amazon-adsystem.com^
||adsrvr.org^
||adnxs.com^
||adform.net^
||adroll.com^
||adcolony.com^
||applovin.com^
||bidswitch.net^
||casalemedia.com^
||chartboost.com^
||criteo.com^
||criteo.net^
||connect.facebook.net^
||flashtalking.com^
||fullstory.com^
||gumgum.com^
||hotjar.com^
||indexww.com^
||inmobi.com^
||lijit.com^
||mixpanel.com^
||moatads.com^
||mopub.com^
||openx.net^
||outbrain.com^
||pubmatic.com^
||quantserve.com^
||rubiconproject.com^
||scorecardresearch.com^
||segment.com^
||segment.io^
||serving-sys.com^
||sharethrough.com^
||smartadserver.com^
||sovrn.com^
||spotxchange.com^
||springserve.com^
||taboola.com^
||teads.tv^
||triplelift.com^
||unityads.unity3d.com^
||vungle.com^
||yieldmo.com^
";

/// Loads the starter list into `filter`.
pub fn load_starter(filter: &mut dyn FilterEngine) -> Result<usize, NetError> {
    filter.load_list(STARTER_LIST_NAME, STARTER_LIST)
}

/// Loads every `*.txt` list in `dir`, sorted by name so startup is
/// deterministic.
///
/// A missing directory is not an error: on the first run it does not exist
/// yet, and the starter list still applies.
pub fn load_dir(dir: &Path, filter: &mut dyn FilterEngine) -> Result<FilterStats, NetError> {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(filter.stats()),
        Err(err) => {
            return Err(NetError::Io(format!(
                "cannot read the filter directory {}: {err}",
                dir.display()
            )));
        }
    };

    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|err| {
            NetError::Io(format!(
                "cannot list the filter directory {}: {err}",
                dir.display()
            ))
        })?;
        let path = entry.path();
        let is_list = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("txt"));
        if !is_list || !path.is_file() {
            continue;
        }
        files.push(path);
    }
    files.sort();

    for path in files {
        let name = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .ok_or_else(|| {
                NetError::FilterList(format!("list without a name: {}", path.display()))
            })?;
        let text = std::fs::read_to_string(&path).map_err(|err| {
            NetError::FilterList(format!("cannot read {}: {err}", path.display()))
        })?;
        filter.load_list(name, &text)?;
    }
    Ok(filter.stats())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adblock::AdblockFilter;
    use crate::filter::FilterVerdict;
    use crate::request::RequestMeta;
    use nexus_core::BlockReason;
    use url::Url;

    fn request(raw: &str) -> RequestMeta {
        RequestMeta::document(Url::parse(raw).expect("url"))
    }

    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "nexus-filters-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ))
    }

    #[test]
    fn the_starter_list_blocks_known_ad_hosts() {
        let mut filter = AdblockFilter::new();
        let rules = load_starter(&mut filter).expect("starter loads");
        assert!(rules > 40, "starter list should hold a useful host set");
        assert_eq!(
            filter.check(&request("https://ads.doubleclick.net/pixel")),
            FilterVerdict::Block(BlockReason::Ad)
        );
        assert_eq!(
            filter.check(&request("https://example.com/index.html")),
            FilterVerdict::Allow
        );
    }

    #[test]
    fn directory_lists_are_loaded_and_block() {
        let dir = scratch_dir("load");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("extra.txt"), "||tracker.test^\n").expect("write list");
        std::fs::write(dir.join("notes.md"), "||ignored.test^\n").expect("write other");

        let mut filter = AdblockFilter::new();
        let stats = load_dir(&dir, &mut filter).expect("load dir");
        assert_eq!(stats.lists, 1);
        assert_eq!(
            filter.check(&request("https://cdn.tracker.test/x.js")),
            FilterVerdict::Block(BlockReason::Ad)
        );
        assert_eq!(
            filter.check(&request("https://ignored.test/x.js")),
            FilterVerdict::Allow
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_directory_is_not_an_error() {
        let mut filter = AdblockFilter::new();
        let stats = load_dir(&scratch_dir("missing"), &mut filter).expect("missing dir is fine");
        assert_eq!(stats.lists, 0);
    }
}
