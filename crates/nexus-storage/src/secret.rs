//! A secret that does not print itself and is zeroed when dropped.

use zeroize::{Zeroize, ZeroizeOnDrop};

/// Password or key material.
///
/// `Debug` is redacted so a secret cannot reach a log through a `{:?}`. Use
/// [`SecretString::expose`] at the one place that needs the bytes.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps a secret.
    #[must_use]
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Borrows the secret. Do not store the reference.
    #[must_use]
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Whether the secret is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for SecretString {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretString(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_does_not_leak_the_value() {
        let secret = SecretString::new("hunter2");
        assert_eq!(format!("{secret:?}"), "SecretString(<redacted>)");
    }

    #[test]
    fn expose_returns_the_value() {
        assert_eq!(SecretString::new("hunter2").expose(), "hunter2");
    }
}
