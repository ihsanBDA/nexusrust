//! Typed identifiers.
//!
//! Every identifier is a newtype over `u64` so a tab id can never be passed
//! where a container id is expected. Allocation is explicit: nothing in this
//! crate invents an id implicitly.

use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{IdError, IdParseError};

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident, $prefix:literal, $kind:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(transparent)]
        pub struct $name(u64);

        impl $name {
            /// Wraps a raw value. Prefer [`IdAllocator`] for new identifiers.
            #[must_use]
            pub const fn new(raw: u64) -> Self {
                Self(raw)
            }

            /// The raw value, for storage keys and wire formats.
            #[must_use]
            pub const fn get(self) -> u64 {
                self.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(f, "{}{}", $prefix, self.0)
            }
        }

        impl FromStr for $name {
            type Err = IdParseError;

            fn from_str(input: &str) -> Result<Self, Self::Err> {
                let digits = input
                    .strip_prefix($prefix)
                    .ok_or_else(|| IdParseError::new($kind, input))?;
                digits
                    .parse::<u64>()
                    .map(Self)
                    .map_err(|_| IdParseError::new($kind, input))
            }
        }
    };
}

id_type!(
    /// A browser tab, which owns at most one web view.
    TabId,
    "tab-",
    "tab"
);
id_type!(
    /// A user profile: its own history, bookmarks, vault and container set.
    ProfileId,
    "prof-",
    "profile"
);
id_type!(
    /// A multi-account container, i.e. an isolated storage partition.
    ContainerId,
    "cont-",
    "container"
);
id_type!(
    /// A tab group / tab island.
    GroupId,
    "grp-",
    "group"
);
id_type!(
    /// A download tracked by the download manager.
    DownloadId,
    "dl-",
    "download"
);
id_type!(
    /// A bookmark or bookmark folder.
    BookmarkId,
    "bm-",
    "bookmark"
);
id_type!(
    /// A stored credential.
    CredentialId,
    "cred-",
    "credential"
);
id_type!(
    /// One history visit (a url visited at a time).
    VisitId,
    "vis-",
    "visit"
);
id_type!(
    /// A loaded plugin or translated WebExtension.
    PluginId,
    "ext-",
    "plugin"
);

/// Hands out monotonically increasing raw ids and reports exhaustion instead
/// of wrapping. Each subsystem owns one allocator.
#[derive(Debug, Clone)]
pub struct IdAllocator {
    next: Option<u64>,
}

impl IdAllocator {
    /// Starts at `next`; ids below it are never handed out.
    #[must_use]
    pub const fn starting_at(next: u64) -> Self {
        Self { next: Some(next) }
    }

    /// Returns the next id, or [`IdError::Exhausted`] once `u64::MAX` is used.
    pub fn allocate(&mut self) -> Result<u64, IdError> {
        let id = self.next.ok_or(IdError::Exhausted)?;
        self.next = id.checked_add(1);
        Ok(id)
    }
}

impl Default for IdAllocator {
    fn default() -> Self {
        Self::starting_at(1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_and_parse_round_trip() {
        let id = TabId::new(42);
        assert_eq!(id.to_string(), "tab-42");
        assert_eq!("tab-42".parse::<TabId>(), Ok(id));
    }

    #[test]
    fn parse_rejects_wrong_prefix() {
        assert!("prof-1".parse::<TabId>().is_err());
    }

    #[test]
    fn parse_rejects_non_numeric_suffix() {
        assert!("tab-abc".parse::<TabId>().is_err());
    }

    #[test]
    fn allocator_reports_exhaustion_instead_of_wrapping() {
        let mut ids = IdAllocator::starting_at(u64::MAX);
        assert_eq!(ids.allocate(), Ok(u64::MAX));
        assert_eq!(ids.allocate(), Err(IdError::Exhausted));
    }
}
