#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
//! Privacy boundary: multi-account containers, storage partitions, cookie
//! scoping and fingerprint protection.
//!
//! The rules are pure functions wherever possible, so container isolation is
//! tested without touching a web engine.

pub mod container;
pub mod cookie;
pub mod default_fingerprint;
pub mod error;
pub mod fingerprint;
pub mod partition;

pub use container::{Container, ContainerStore};
pub use cookie::{CookiePolicy, JarScope};
pub use default_fingerprint::DefaultFingerprintPolicy;
pub use error::PrivacyError;
pub use fingerprint::{FingerprintPolicy, FingerprintProfile, fingerprint_seed};
pub use partition::{PartitionId, PartitionManager, partition_key};
