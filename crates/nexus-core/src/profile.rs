//! User profiles. A profile owns its history, bookmarks, vault and container
//! set; nothing is shared between profiles.

use serde::{Deserialize, Serialize};

use crate::error::ProfileError;
use crate::ids::ProfileId;

/// Longest accepted profile name, in characters.
pub const MAX_PROFILE_NAME_CHARS: usize = 64;

/// One user profile.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Profile {
    /// Stable identifier.
    pub id: ProfileId,
    /// Display name, trimmed and non-empty.
    pub name: String,
    /// Accent colour used by the tab strip, `#rrggbb` without the hash.
    pub accent: String,
    /// Container used by new tabs in this profile.
    pub default_container: Option<crate::ids::ContainerId>,
}

impl Profile {
    /// Builds a profile, rejecting an empty or oversized name and a malformed
    /// accent colour.
    pub fn new(
        id: ProfileId,
        name: &str,
        accent: &str,
        default_container: Option<crate::ids::ContainerId>,
    ) -> Result<Self, ProfileError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(ProfileError::InvalidName(
                "profile name must not be empty".to_owned(),
            ));
        }
        if trimmed.chars().count() > MAX_PROFILE_NAME_CHARS {
            return Err(ProfileError::InvalidName(format!(
                "profile name must be at most {MAX_PROFILE_NAME_CHARS} characters"
            )));
        }
        if !is_hex_colour(accent) {
            return Err(ProfileError::InvalidName(format!(
                "accent must be 6 hex digits, got {accent:?}"
            )));
        }
        Ok(Self {
            id,
            name: trimmed.to_owned(),
            accent: accent.to_ascii_lowercase(),
            default_container,
        })
    }
}

fn is_hex_colour(value: &str) -> bool {
    value.len() == 6 && value.chars().all(|c| c.is_ascii_hexdigit())
}

/// Profile persistence, implemented by `nexus-storage`.
pub trait ProfileStore: Send + Sync {
    /// All profiles, in creation order.
    fn list(&self) -> Result<Vec<Profile>, ProfileError>;
    /// Inserts or replaces a profile.
    fn upsert(&self, profile: &Profile) -> Result<(), ProfileError>;
    /// Deletes a profile and everything it owns.
    fn delete(&self, id: ProfileId) -> Result<(), ProfileError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_trimmed() {
        let profile =
            Profile::new(ProfileId::new(1), "  Work  ", "aabbcc", None).expect("valid profile");
        assert_eq!(profile.name, "Work");
    }

    #[test]
    fn empty_name_is_rejected() {
        assert!(Profile::new(ProfileId::new(1), "   ", "aabbcc", None).is_err());
    }

    #[test]
    fn oversized_name_is_rejected() {
        let name = "x".repeat(MAX_PROFILE_NAME_CHARS + 1);
        assert!(Profile::new(ProfileId::new(1), &name, "aabbcc", None).is_err());
    }

    #[test]
    fn malformed_accent_is_rejected() {
        assert!(Profile::new(ProfileId::new(1), "Work", "#aabbcc", None).is_err());
        assert!(Profile::new(ProfileId::new(1), "Work", "aabbc", None).is_err());
    }
}
