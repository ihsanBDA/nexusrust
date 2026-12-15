//! Fingerprint protection: a stable but per-container identity.
//!
//! The seed must be stable across restarts for one container (a site must not
//! see a new machine every launch) and different across containers. FNV-1a is
//! used instead of `DefaultHasher` because its output is fixed by the
//! algorithm, not by the Rust release.

use nexus_core::{ContainerId, ProfileId};
use serde::{Deserialize, Serialize};

/// The fake identity a container reports to scripts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FingerprintProfile {
    /// Add deterministic noise to canvas readback.
    pub canvas_noise: bool,
    /// Add deterministic noise to `AudioContext` readback.
    pub audio_noise: bool,
    /// Reported WebGL vendor.
    pub webgl_vendor: String,
    /// Reported WebGL renderer.
    pub webgl_renderer: String,
    /// Spoofed timezone, `None` keeps the system zone.
    pub timezone: Option<String>,
    /// Spoofed hardware concurrency.
    pub hardware_concurrency: Option<u8>,
    /// Seed for the noise functions.
    pub seed: u64,
}

/// Builds the profile and the injection script.
pub trait FingerprintPolicy: Send + Sync {
    /// Identity for a container.
    fn profile_for(&self, profile: ProfileId, container: ContainerId) -> FingerprintProfile;
    /// JavaScript injected at document start that applies the profile.
    fn script(&self, profile: &FingerprintProfile) -> String;
}

/// FNV-1a over the profile and container numbers.
#[must_use]
pub fn fingerprint_seed(profile: ProfileId, container: ContainerId) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in profile
        .get()
        .to_le_bytes()
        .iter()
        .chain(container.get().to_le_bytes().iter())
    {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seed_is_stable_for_a_container() {
        assert_eq!(
            fingerprint_seed(ProfileId::new(1), ContainerId::new(2)),
            fingerprint_seed(ProfileId::new(1), ContainerId::new(2))
        );
    }

    #[test]
    fn seed_differs_between_containers_and_profiles() {
        let base = fingerprint_seed(ProfileId::new(1), ContainerId::new(1));
        assert_ne!(
            base,
            fingerprint_seed(ProfileId::new(1), ContainerId::new(2))
        );
        assert_ne!(
            base,
            fingerprint_seed(ProfileId::new(2), ContainerId::new(1))
        );
    }

    #[test]
    fn seed_is_never_zero() {
        // A zero seed would make the noise generator fall back to its default.
        for profile in 0..8 {
            for container in 0..8 {
                assert_ne!(
                    fingerprint_seed(ProfileId::new(profile), ContainerId::new(container)),
                    0
                );
            }
        }
    }
}
