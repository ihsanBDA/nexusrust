//! Encrypted password vault.
//!
//! The vault is locked until the master password unlocks it. Every method that
//! touches plaintext returns [`StorageError::VaultLocked`] while locked: there
//! is no implicit "unlocked by default".

use nexus_core::CredentialId;
use url::Url;

use crate::error::StorageError;
use crate::secret::SecretString;

/// A stored login.
#[derive(Debug, Clone)]
pub struct Credential {
    /// Identifier, assigned by [`PasswordVault::put`].
    pub id: Option<CredentialId>,
    /// Site the credential belongs to.
    pub origin: Url,
    /// Account name.
    pub username: String,
    /// Password.
    pub password: SecretString,
    /// Free-form note.
    pub notes: Option<SecretString>,
}

/// Metadata shown in the vault list, without the secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialSummary {
    /// Identifier.
    pub id: CredentialId,
    /// Site.
    pub origin: Url,
    /// Account name.
    pub username: String,
}

/// Encrypted credential storage.
///
/// Implementations derive the key from the master password with Argon2id and
/// encrypt with ChaCha20-Poly1305; the master password itself is never stored.
pub trait PasswordVault: Send + Sync {
    /// Derives the key and unlocks the vault.
    fn unlock(&mut self, master: &SecretString) -> Result<(), StorageError>;
    /// Drops the derived key and every decrypted buffer.
    fn lock(&mut self);
    /// Whether the vault is currently unlocked.
    fn is_unlocked(&self) -> bool;
    /// Stores a credential, returning its id.
    fn put(&mut self, credential: &Credential) -> Result<CredentialId, StorageError>;
    /// Reads a credential.
    fn get(&self, id: CredentialId) -> Result<Credential, StorageError>;
    /// Lists credentials without secrets.
    fn list(&self) -> Result<Vec<CredentialSummary>, StorageError>;
    /// Deletes a credential.
    fn delete(&mut self, id: CredentialId) -> Result<(), StorageError>;
}
