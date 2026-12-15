//! Privacy failures.

use nexus_core::ContainerId;

/// Failure from the privacy layer.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PrivacyError {
    /// No container has this id.
    #[error("container not found: {0}")]
    ContainerNotFound(ContainerId),
    /// A container name or colour is invalid.
    #[error("invalid container: {0}")]
    InvalidContainer(String),
    /// The partition still has live views; close them first.
    #[error("partition still in use: {0}")]
    PartitionInUse(String),
    /// The partition key is not one this browser issued.
    #[error("unknown partition: {0}")]
    UnknownPartition(String),
    /// A policy could not be applied.
    #[error("policy error: {0}")]
    Policy(String),
    /// The container store failed. Carried as text so this crate does not
    /// depend on the storage crate.
    #[error("container storage: {0}")]
    Storage(String),
}
