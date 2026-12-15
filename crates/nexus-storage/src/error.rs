//! Storage failures.

/// Failure from local persistence.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum StorageError {
    /// No record with this id.
    #[error("not found: {0}")]
    NotFound(String),
    /// A record with the same unique key exists.
    #[error("duplicate: {0}")]
    Duplicate(String),
    /// The vault is locked; unlock it first.
    #[error("password vault is locked")]
    VaultLocked,
    /// The master password is wrong or the ciphertext is corrupt.
    #[error("vault crypto error: {0}")]
    Crypto(String),
    /// The database file cannot be read or written.
    #[error("io error: {0}")]
    Io(String),
    /// The database contents do not match the schema.
    #[error("corrupt database: {0}")]
    Corrupt(String),
    /// A schema migration failed.
    #[error("migration failed: {0}")]
    Migration(String),
}
