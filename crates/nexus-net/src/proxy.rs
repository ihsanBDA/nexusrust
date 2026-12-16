//! Proxy routing: per container, per private tab, or global.

use nexus_core::{ContainerId, ProxyMode};

use crate::error::NetError;

/// Which traffic a proxy decision applies to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyScope {
    /// Container of the tab, `None` for the global default.
    pub container: Option<ContainerId>,
    /// Private tabs may be forced through Tor regardless of the container.
    pub private: bool,
}

impl ProxyScope {
    /// Global default scope.
    #[must_use]
    pub const fn global() -> Self {
        Self {
            container: None,
            private: false,
        }
    }
}

/// Concrete router: one global mode, per-container overrides and an optional
/// private-tab mode that wins over the container.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProxyRouterTable {
    global: ProxyMode,
    containers: std::collections::BTreeMap<ContainerId, ProxyMode>,
    private: Option<ProxyMode>,
}

impl ProxyRouterTable {
    /// A router with only a global mode.
    #[must_use]
    pub fn new(global: ProxyMode) -> Self {
        Self {
            global,
            containers: std::collections::BTreeMap::new(),
            private: None,
        }
    }

    /// Forces every private tab through `mode`.
    pub fn set_private(&mut self, mode: ProxyMode) {
        self.private = Some(mode);
    }
}

impl ProxyRouter for ProxyRouterTable {
    fn route(&self, scope: &ProxyScope) -> Result<ProxyMode, NetError> {
        if scope.private
            && let Some(mode) = &self.private
        {
            return Ok(mode.clone());
        }
        if let Some(container) = scope.container
            && let Some(mode) = self.containers.get(&container)
        {
            return Ok(mode.clone());
        }
        Ok(self.global.clone())
    }

    fn set_global(&mut self, mode: ProxyMode) {
        self.global = mode;
    }

    fn set_container(&mut self, container: ContainerId, mode: Option<ProxyMode>) {
        match mode {
            Some(mode) => {
                self.containers.insert(container, mode);
            }
            None => {
                self.containers.remove(&container);
            }
        }
    }
}

/// Resolves the proxy for a scope.
///
/// Implementations never fall back to direct silently when a proxy was
/// requested: a broken Tor or SOCKS5 configuration returns
/// [`NetError::ProxyUnavailable`] and the UI shows the tab as offline.
pub trait ProxyRouter: Send + Sync {
    /// Proxy for this scope.
    fn route(&self, scope: &ProxyScope) -> Result<ProxyMode, NetError>;
    /// Sets the global proxy.
    fn set_global(&mut self, mode: ProxyMode);
    /// Sets a container-specific proxy, or clears it with `None`.
    fn set_container(&mut self, container: ContainerId, mode: Option<ProxyMode>);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_mode_wins_over_container_and_global() {
        let container = ContainerId::new(1);
        let mut router = ProxyRouterTable::new(ProxyMode::Direct);
        router.set_container(
            container,
            Some(ProxyMode::Http {
                url: "127.0.0.1:8080".to_owned(),
            }),
        );
        router.set_private(ProxyMode::Socks5 {
            url: "127.0.0.1:9050".to_owned(),
        });
        let private = ProxyScope {
            container: Some(container),
            private: true,
        };
        assert_eq!(
            router.route(&private),
            Ok(ProxyMode::Socks5 {
                url: "127.0.0.1:9050".to_owned()
            })
        );
        let regular = ProxyScope {
            container: Some(container),
            private: false,
        };
        assert_eq!(
            router.route(&regular),
            Ok(ProxyMode::Http {
                url: "127.0.0.1:8080".to_owned()
            })
        );
        assert_eq!(router.route(&ProxyScope::global()), Ok(ProxyMode::Direct));
    }

    #[test]
    fn clearing_a_container_falls_back_to_global() {
        let container = ContainerId::new(1);
        let mut router = ProxyRouterTable::new(ProxyMode::Tor);
        router.set_container(
            container,
            Some(ProxyMode::Http {
                url: "127.0.0.1:8080".to_owned(),
            }),
        );
        router.set_container(container, None);
        let scope = ProxyScope {
            container: Some(container),
            private: false,
        };
        assert_eq!(router.route(&scope), Ok(ProxyMode::Tor));
    }
}
