//! Cookie scoping: total cookie protection and private sessions.

use serde::{Deserialize, Serialize};

use crate::partition::PartitionId;

/// Where a cookie is stored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum JarScope {
    /// First-party cookie, stored in the site's own jar.
    Site {
        /// Site host, lowercased.
        site: String,
    },
    /// Third-party cookie, stored in a jar partitioned by top-level site.
    Partitioned {
        /// Site that embedded the request.
        top_level: String,
        /// The tab's partition, keeping containers apart.
        partition: PartitionId,
    },
}

/// Cookie policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CookiePolicy {
    /// Partition third-party cookies instead of blocking them.
    pub total_cookie_protection: bool,
    /// Drop third-party cookies entirely.
    pub block_third_party: bool,
    /// Never write cookies to disk.
    pub private: bool,
}

impl CookiePolicy {
    /// Decides the jar for one cookie write.
    ///
    /// `top_level` is the page host, `target` the host that sets the cookie.
    #[must_use]
    pub fn scope(
        &self,
        top_level: &str,
        target: &str,
        partition: &PartitionId,
    ) -> Option<JarScope> {
        let top_level = top_level.to_ascii_lowercase();
        let target = target.to_ascii_lowercase();
        if top_level == target {
            return Some(JarScope::Site { site: target });
        }
        if self.block_third_party {
            return None;
        }
        if self.total_cookie_protection {
            return Some(JarScope::Partitioned {
                top_level,
                partition: partition.clone(),
            });
        }
        Some(JarScope::Site { site: target })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nexus_core::{ContainerId, ProfileId};

    fn partition() -> PartitionId {
        crate::partition::partition_key(ProfileId::new(1), ContainerId::new(1), false)
    }

    fn policy() -> CookiePolicy {
        CookiePolicy {
            total_cookie_protection: true,
            block_third_party: false,
            private: false,
        }
    }

    #[test]
    fn first_party_cookie_goes_to_the_site_jar() {
        assert_eq!(
            policy().scope("Example.COM", "example.com", &partition()),
            Some(JarScope::Site {
                site: "example.com".to_owned()
            })
        );
    }

    #[test]
    fn third_party_cookie_is_partitioned_by_top_level_site() {
        assert_eq!(
            policy().scope("shop.example", "tracker.example", &partition()),
            Some(JarScope::Partitioned {
                top_level: "shop.example".to_owned(),
                partition: partition(),
            })
        );
    }

    #[test]
    fn blocking_third_party_cookies_returns_none() {
        let policy = CookiePolicy {
            total_cookie_protection: true,
            block_third_party: true,
            private: false,
        };
        assert_eq!(
            policy.scope("shop.example", "tracker.example", &partition()),
            None
        );
    }

    #[test]
    fn unpartitioned_policy_stores_third_party_in_the_site_jar() {
        let policy = CookiePolicy {
            total_cookie_protection: false,
            block_third_party: false,
            private: false,
        };
        assert_eq!(
            policy.scope("shop.example", "tracker.example", &partition()),
            Some(JarScope::Site {
                site: "tracker.example".to_owned()
            })
        );
    }
}
