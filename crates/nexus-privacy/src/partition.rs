//! Storage partition keys.
//!
//! A partition key is the only thing the engine receives. Two tabs share
//! cookies if and only if they share a partition key, so the key function is
//! the isolation boundary and is tested directly.

use nexus_core::{ContainerId, ProfileId};
use serde::{Deserialize, Serialize};

use crate::error::PrivacyError;

/// Opaque partition key handed to the engine.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct PartitionId(String);

impl PartitionId {
    /// The key as the engine stores it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PartitionId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Partition key for a tab.
///
/// A private tab gets a key that can never collide with a persistent one, so
/// private data cannot be read back after the private session ends.
#[must_use]
pub fn partition_key(profile: ProfileId, container: ContainerId, private: bool) -> PartitionId {
    if private {
        PartitionId(format!("p{}-private", profile.get()))
    } else {
        PartitionId(format!("p{}-c{}", profile.get(), container.get()))
    }
}

/// Lifecycle of the on-disk data behind a partition.
pub trait PartitionManager: Send + Sync {
    /// Key for a tab.
    fn partition_for(
        &self,
        profile: ProfileId,
        container: ContainerId,
        private: bool,
    ) -> PartitionId {
        partition_key(profile, container, private)
    }
    /// Deletes cookies and site data, keeping the partition.
    fn clear(&self, partition: &PartitionId) -> Result<(), PrivacyError>;
    /// Deletes the partition entirely. Fails while a view still uses it.
    fn destroy(&self, partition: &PartitionId) -> Result<(), PrivacyError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_container_and_profile_gives_the_same_key() {
        assert_eq!(
            partition_key(ProfileId::new(1), ContainerId::new(7), false),
            partition_key(ProfileId::new(1), ContainerId::new(7), false)
        );
    }

    #[test]
    fn containers_never_share_a_partition() {
        assert_ne!(
            partition_key(ProfileId::new(1), ContainerId::new(1), false),
            partition_key(ProfileId::new(1), ContainerId::new(2), false)
        );
    }

    #[test]
    fn profiles_never_share_a_partition() {
        assert_ne!(
            partition_key(ProfileId::new(1), ContainerId::new(1), false),
            partition_key(ProfileId::new(2), ContainerId::new(1), false)
        );
    }

    #[test]
    fn private_partition_never_collides_with_a_persistent_one() {
        let private = partition_key(ProfileId::new(1), ContainerId::new(1), true);
        assert_eq!(private.as_str(), "p1-private");
        assert_ne!(
            private,
            partition_key(ProfileId::new(1), ContainerId::new(1), false)
        );
    }
}
