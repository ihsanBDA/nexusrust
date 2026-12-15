//! Multi-account containers: one isolated identity per container.

use nexus_core::{ContainerId, ProxyMode};
use serde::{Deserialize, Serialize};

use crate::error::PrivacyError;

/// Longest accepted container name, in characters.
pub const MAX_CONTAINER_NAME_CHARS: usize = 48;

/// A container. Tabs in different containers never share cookies, storage or
/// cache, so the same site can be logged in twice at once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Container {
    /// Stable identifier.
    pub id: ContainerId,
    /// Display name.
    pub name: String,
    /// Accent colour, six hex digits without the hash.
    pub color: String,
    /// Optional icon name from the bundled icon set.
    pub icon: Option<String>,
    /// Proxy used by this container, overriding the global proxy.
    pub proxy: Option<ProxyMode>,
    /// User agent override, for sites that break on the default one.
    pub user_agent: Option<String>,
    /// Keep this container's tabs alive instead of suspending them.
    pub keep_alive: bool,
}

impl Container {
    /// Builds a container, validating the name and the colour.
    pub fn new(
        id: ContainerId,
        name: &str,
        color: &str,
        proxy: Option<ProxyMode>,
    ) -> Result<Self, PrivacyError> {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return Err(PrivacyError::InvalidContainer(
                "container name must not be empty".to_owned(),
            ));
        }
        if trimmed.chars().count() > MAX_CONTAINER_NAME_CHARS {
            return Err(PrivacyError::InvalidContainer(format!(
                "container name must be at most {MAX_CONTAINER_NAME_CHARS} characters"
            )));
        }
        if color.len() != 6 || !color.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(PrivacyError::InvalidContainer(format!(
                "colour must be 6 hex digits, got {color:?}"
            )));
        }
        Ok(Self {
            id,
            name: trimmed.to_owned(),
            color: color.to_ascii_lowercase(),
            icon: None,
            proxy,
            user_agent: None,
            keep_alive: false,
        })
    }
}

/// Container persistence.
pub trait ContainerStore: Send + Sync {
    /// All containers, in creation order.
    fn list(&self) -> Result<Vec<Container>, PrivacyError>;
    /// Inserts or replaces a container.
    fn upsert(&self, container: &Container) -> Result<(), PrivacyError>;
    /// Deletes a container and its partition.
    fn delete(&self, id: ContainerId) -> Result<(), PrivacyError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_trimmed_and_colour_lowercased() {
        let container = Container::new(ContainerId::new(1), "  Banking ", "AABBCC", None)
            .expect("valid container");
        assert_eq!(container.name, "Banking");
        assert_eq!(container.color, "aabbcc");
    }

    #[test]
    fn empty_name_is_rejected() {
        assert!(Container::new(ContainerId::new(1), " ", "aabbcc", None).is_err());
    }

    #[test]
    fn bad_colour_is_rejected() {
        assert!(Container::new(ContainerId::new(1), "Work", "abc", None).is_err());
        assert!(Container::new(ContainerId::new(1), "Work", "gggggg", None).is_err());
    }
}
