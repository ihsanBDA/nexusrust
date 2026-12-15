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
