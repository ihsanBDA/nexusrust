//! Encrypted password vault.
//!
//! One encrypted document on disk:
//!
//! ```json
//! { "version": 1, "salt": "…", "m_cost": 19456, "t_cost": 2, "p_cost": 1,
//!   "nonce": "…", "ciphertext": "…" }
//! ```
//!
//! Argon2id derives a 32-byte key from the master password; XChaCha20-Poly1305
//! seals the credential list with it. The password itself is never written and
//! never kept: only the derived key is, and only while unlocked.
//!
//! Every write uses a fresh nonce and a temporary file plus rename, so a crash
//! cannot leave a half-written vault.

use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, OsRng};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use nexus_core::CredentialId;
use rand_core::RngCore as _;
use serde::{Deserialize, Serialize};
use url::Url;
use zeroize::Zeroizing;

use crate::error::StorageError;
use crate::secret::SecretString;
use crate::vault::{Credential, CredentialSummary, PasswordVault};

/// Vault schema version.
const VERSION: u32 = 1;
/// Argon2id memory cost in KiB: 19 MiB is the OWASP baseline.
const M_COST: u32 = 19_456;
/// Argon2id iterations.
const T_COST: u32 = 2;
/// Argon2id lanes.
const P_COST: u32 = 1;
/// Salt length in bytes.
const SALT_LEN: usize = 16;

/// Vault file as stored.
#[derive(Debug, Serialize, Deserialize)]
struct Envelope {
    version: u32,
    salt: String,
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
    nonce: String,
    ciphertext: String,
}

/// One credential as encrypted.
#[derive(Debug, Serialize, Deserialize)]
struct StoredCredential {
    id: u64,
    origin: String,
    username: String,
    password: String,
    notes: Option<String>,
}

/// File-backed encrypted vault.
pub struct EncryptedVault {
    path: std::path::PathBuf,
    key: Option<Zeroizing<[u8; 32]>>,
    next_id: u64,
}

impl std::fmt::Debug for EncryptedVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EncryptedVault")
            .field("path", &self.path)
            .field("unlocked", &self.key.is_some())
            .finish_non_exhaustive()
    }
}

impl EncryptedVault {
    /// A vault at an explicit path. Locked until [`PasswordVault::unlock`].
    #[must_use]
    pub fn new(path: impl Into<std::path::PathBuf>) -> Self {
        Self {
            path: path.into(),
            key: None,
            next_id: 1,
        }
    }

    /// A vault inside a profile directory.
    #[must_use]
    pub fn in_profile(profile: &std::path::Path) -> Self {
        Self::new(profile.join("vault.json"))
    }

    /// Path of the backing file.
    #[must_use]
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    fn key_bytes(&self) -> Result<&[u8; 32], StorageError> {
        self.key.as_deref().ok_or(StorageError::VaultLocked)
    }

    fn read_envelope(&self) -> Result<Option<Envelope>, StorageError> {
        let text = match std::fs::read_to_string(&self.path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(err) => {
                return Err(StorageError::Io(format!(
                    "cannot read {}: {err}",
                    self.path.display()
                )));
            }
        };
        let envelope: Envelope = serde_json::from_str(&text).map_err(|err| {
            StorageError::Corrupt(format!("{} is not a vault: {err}", self.path.display()))
        })?;
        if envelope.version != VERSION {
            return Err(StorageError::Migration(format!(
                "vault version {} is not supported",
                envelope.version
            )));
        }
        Ok(Some(envelope))
    }

    fn cipher(&self) -> Result<XChaCha20Poly1305, StorageError> {
        let key = self.key_bytes()?;
        Ok(XChaCha20Poly1305::new(Key::from_slice(key)))
    }

    /// Opens the document with an explicit key, so `unlock` can prove the
    /// password is right before the key is kept.
    fn decrypt_with(
        key: &[u8; 32],
        envelope: &Envelope,
    ) -> Result<(Vec<StoredCredential>, u64), StorageError> {
        let nonce = decode(&envelope.nonce)?;
        if nonce.len() != 24 {
            return Err(StorageError::Corrupt(
                "vault nonce has the wrong size".to_owned(),
            ));
        }
        let ciphertext = decode(&envelope.ciphertext)?;
        let plaintext = XChaCha20Poly1305::new(Key::from_slice(key))
            .decrypt(XNonce::from_slice(&nonce), ciphertext.as_ref())
            .map_err(|_| {
                StorageError::Crypto("wrong master password, or the vault was modified".to_owned())
            })?;
        let document: Document = serde_json::from_slice(&plaintext)
            .map_err(|err| StorageError::Corrupt(format!("vault contents are not valid: {err}")))?;
        Ok((document.credentials, document.next_id))
    }

    fn decrypt(&self, envelope: &Envelope) -> Result<(Vec<StoredCredential>, u64), StorageError> {
        let key = *self.key_bytes()?;
        Self::decrypt_with(&key, envelope)
    }

    /// Seals the document. `salt` is `None` on a re-encrypt, which keeps the
    /// existing salt: the key was derived from it.
    fn encrypt(
        &self,
        salt: Option<&str>,
        credentials: &[StoredCredential],
        next_id: u64,
    ) -> Result<Envelope, StorageError> {
        let salt = match salt {
            Some(salt) => salt.to_owned(),
            None => match self.read_envelope()? {
                Some(envelope) => envelope.salt,
                None => {
                    return Err(StorageError::Corrupt(
                        "cannot encrypt a vault that has no salt yet".to_owned(),
                    ));
                }
            },
        };
        let document = Document {
            credentials: credentials
                .iter()
                .map(|credential| StoredCredential {
                    id: credential.id,
                    origin: credential.origin.clone(),
                    username: credential.username.clone(),
                    password: credential.password.clone(),
                    notes: credential.notes.clone(),
                })
                .collect(),
            next_id,
        };
        let plaintext = serde_json::to_vec(&document)
            .map_err(|err| StorageError::Crypto(format!("cannot encode the vault: {err}")))?;
        let nonce = XChaCha20Poly1305::generate_nonce(&mut OsRng);
        let ciphertext = self
            .cipher()?
            .encrypt(&nonce, plaintext.as_slice())
            .map_err(|_| StorageError::Crypto("cannot encrypt the vault".to_owned()))?;
        Ok(Envelope {
            version: VERSION,
            salt,
            m_cost: M_COST,
            t_cost: T_COST,
            p_cost: P_COST,
            nonce: encode(&nonce),
            ciphertext: encode(&ciphertext),
        })
    }

    fn write(&self, envelope: &Envelope) -> Result<(), StorageError> {
        if let Some(parent) = self.path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|err| {
                StorageError::Io(format!("cannot create {}: {err}", parent.display()))
            })?;
        }
        let json = serde_json::to_string_pretty(envelope)
            .map_err(|err| StorageError::Crypto(format!("cannot encode the vault: {err}")))?;
        let temporary = self.path.with_extension("json.tmp");
        std::fs::write(&temporary, json).map_err(|err| {
            StorageError::Io(format!("cannot write {}: {err}", temporary.display()))
        })?;
        std::fs::rename(&temporary, &self.path).map_err(|err| {
            StorageError::Io(format!("cannot replace {}: {err}", self.path.display()))
        })
    }

    fn current(&self) -> Result<(Vec<StoredCredential>, u64), StorageError> {
        // A locked vault answers nothing, not even "empty".
        self.key_bytes()?;
        match self.read_envelope()? {
            Some(envelope) => {
                let (credentials, next_id) = self.decrypt(&envelope)?;
                Ok((credentials, next_id.max(self.next_id)))
            }
            None => Ok((Vec::new(), 1)),
        }
    }
}

#[derive(Debug)]
struct Document {
    credentials: Vec<StoredCredential>,
    next_id: u64,
}

impl Serialize for Document {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let mut state = serializer.serialize_struct("Document", 2)?;
        state.serialize_field("credentials", &self.credentials)?;
        state.serialize_field("next_id", &self.next_id)?;
        state.end()
    }
}

impl<'de> Deserialize<'de> for Document {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        struct Helper {
            credentials: Vec<StoredCredential>,
            #[serde(default = "one")]
            next_id: u64,
        }
        fn one() -> u64 {
            1
        }
        let helper = Helper::deserialize(deserializer)?;
        Ok(Self {
            credentials: helper.credentials,
            next_id: helper.next_id,
        })
    }
}

impl PasswordVault for EncryptedVault {
    fn unlock(&mut self, master: &SecretString) -> Result<(), StorageError> {
        if master.is_empty() {
            return Err(StorageError::Crypto(
                "the master password must not be empty".to_owned(),
            ));
        }
        let Some(envelope) = self.read_envelope()? else {
            // A new vault gets a fresh salt and an empty document, so the file
            // exists with the salt the next unlock will need.
            let salt = random_bytes(SALT_LEN);
            let key = argon2id(master, &salt)?;
            self.key = Some(key);
            let salt_text = encode(&salt);
            let empty = self.encrypt(Some(&salt_text), &[], 1)?;
            self.write(&empty)?;
            self.next_id = 1;
            return Ok(());
        };

        let key = derive_key(master, &envelope)?;
        // Prove the key opens the document before keeping it: a wrong password
        // must fail here, not at the first read.
        let (credentials, next_id) = Self::decrypt_with(&key, &envelope)?;
        drop(credentials);
        self.key = Some(key);
        self.next_id = next_id;
        Ok(())
    }

    fn lock(&mut self) {
        self.key = None;
        self.next_id = 1;
    }

    fn is_unlocked(&self) -> bool {
        self.key.is_some()
    }

    fn put(&mut self, credential: &Credential) -> Result<CredentialId, StorageError> {
        let (mut credentials, next_id) = self.current()?;
        let id = credential
            .id
            .map_or_else(|| next_id.max(self.next_id), CredentialId::get);
        let stored = StoredCredential {
            id,
            origin: credential.origin.as_str().to_owned(),
            username: credential.username.clone(),
            password: credential.password.expose().to_owned(),
            notes: credential
                .notes
                .as_ref()
                .map(|notes| notes.expose().to_owned()),
        };
        // Replacing an existing credential keeps its id and its place.
        match credentials.iter_mut().find(|existing| existing.id == id) {
            Some(existing) => *existing = stored,
            None => credentials.push(stored),
        }
        let next = id.saturating_add(1).max(next_id);
        let envelope = self.encrypt(None, &credentials, next)?;
        self.write(&envelope)?;
        self.next_id = next;
        Ok(CredentialId::new(id))
    }

    fn get(&self, id: CredentialId) -> Result<Credential, StorageError> {
        let (credentials, _) = self.current()?;
        let stored = credentials
            .into_iter()
            .find(|credential| credential.id == id.get())
            .ok_or_else(|| StorageError::NotFound(format!("credential {id}")))?;
        Ok(Credential {
            id: Some(CredentialId::new(stored.id)),
            origin: parse_origin(&stored.origin)?,
            username: stored.username,
            password: SecretString::new(stored.password),
            notes: stored.notes.map(SecretString::new),
        })
    }

    fn list(&self) -> Result<Vec<CredentialSummary>, StorageError> {
        let (credentials, _) = self.current()?;
        credentials
            .into_iter()
            .map(|stored| {
                Ok(CredentialSummary {
                    id: CredentialId::new(stored.id),
                    origin: parse_origin(&stored.origin)?,
                    username: stored.username,
                })
            })
            .collect()
    }

    fn delete(&mut self, id: CredentialId) -> Result<(), StorageError> {
        let (mut credentials, next_id) = self.current()?;
        let before = credentials.len();
        credentials.retain(|credential| credential.id != id.get());
        if credentials.len() == before {
            return Err(StorageError::NotFound(format!("credential {id}")));
        }
        let envelope = self.encrypt(None, &credentials, next_id)?;
        self.write(&envelope)?;
        Ok(())
    }
}

fn parse_origin(raw: &str) -> Result<Url, StorageError> {
    Url::parse(raw).map_err(|err| StorageError::Corrupt(format!("stored origin {raw:?}: {err}")))
}

fn derive_key(
    master: &SecretString,
    envelope: &Envelope,
) -> Result<Zeroizing<[u8; 32]>, StorageError> {
    let salt = decode(&envelope.salt)?;
    if salt.len() != SALT_LEN {
        return Err(StorageError::Corrupt(
            "vault salt has the wrong size".to_owned(),
        ));
    }
    argon2id_with(
        master,
        &salt,
        envelope.m_cost,
        envelope.t_cost,
        envelope.p_cost,
    )
}

fn argon2id(master: &SecretString, salt: &[u8]) -> Result<Zeroizing<[u8; 32]>, StorageError> {
    argon2id_with(master, salt, M_COST, T_COST, P_COST)
}

fn argon2id_with(
    master: &SecretString,
    salt: &[u8],
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
) -> Result<Zeroizing<[u8; 32]>, StorageError> {
    use argon2::{Algorithm, Argon2, Params, Version};
    let params = Params::new(m_cost, t_cost, p_cost, Some(32))
        .map_err(|err| StorageError::Crypto(format!("argon2 parameters: {err}")))?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut key = Zeroizing::new([0_u8; 32]);
    argon
        .hash_password_into(master.expose().as_bytes(), salt, key.as_mut())
        .map_err(|err| StorageError::Crypto(format!("cannot derive the vault key: {err}")))?;
    Ok(key)
}

fn encode(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn decode(text: &str) -> Result<Vec<u8>, StorageError> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|err| StorageError::Corrupt(format!("vault field is not base64: {err}")))
}

fn random_bytes(len: usize) -> Vec<u8> {
    let mut bytes = vec![0_u8; len];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vault(tag: &str) -> EncryptedVault {
        let path = std::env::temp_dir().join(format!(
            "nexus-vault-{tag}-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_nanos())
                .unwrap_or_default()
        ));
        EncryptedVault::new(path)
    }

    fn credential(username: &str, password: &str) -> Credential {
        Credential {
            id: None,
            origin: Url::parse("https://mail.example/").expect("origin"),
            username: username.to_owned(),
            password: SecretString::new(password),
            notes: None,
        }
    }

    #[test]
    fn a_locked_vault_refuses_every_read() {
        let vault = vault("locked");
        assert!(!vault.is_unlocked());
        assert_eq!(vault.list(), Err(StorageError::VaultLocked));
        assert_eq!(
            vault.get(CredentialId::new(1)).err(),
            Some(StorageError::VaultLocked)
        );
    }

    #[test]
    fn credentials_round_trip_and_stay_encrypted_on_disk() {
        let mut vault = vault("roundtrip");
        let master = SecretString::new("correct horse battery staple");
        vault.unlock(&master).expect("unlock");
        assert!(vault.is_unlocked());

        let id = vault
            .put(&credential("ada@example", "s3cret-value"))
            .expect("put");
        let stored = vault.get(id).expect("get");
        assert_eq!(stored.username, "ada@example");
        assert_eq!(stored.password.expose(), "s3cret-value");

        let on_disk = std::fs::read_to_string(vault.path()).expect("read vault file");
        assert!(!on_disk.contains("s3cret-value"));
        assert!(!on_disk.contains("ada@example"));
        assert!(on_disk.contains("ciphertext"));
        let _ = std::fs::remove_file(vault.path());
    }

    #[test]
    fn a_reopened_vault_needs_the_same_password() {
        let mut vault = vault("reopen");
        let path = vault.path().to_path_buf();
        let master = SecretString::new("master-pass");
        vault.unlock(&master).expect("unlock");
        let id = vault.put(&credential("ada", "pw-1")).expect("put");

        let mut reopened = EncryptedVault::new(&path);
        assert_eq!(
            reopened.unlock(&SecretString::new("wrong-pass")),
            Err(StorageError::Crypto(
                "wrong master password, or the vault was modified".to_owned()
            ))
        );
        assert!(!reopened.is_unlocked());

        reopened.unlock(&master).expect("unlock again");
        assert_eq!(reopened.get(id).expect("get").username, "ada");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn lock_forgets_the_key() {
        let mut vault = vault("lock");
        vault
            .unlock(&SecretString::new("master-pass"))
            .expect("unlock");
        let id = vault.put(&credential("ada", "pw")).expect("put");
        vault.lock();
        assert!(!vault.is_unlocked());
        assert_eq!(vault.get(id).err(), Some(StorageError::VaultLocked));
        let _ = std::fs::remove_file(vault.path());
    }

    #[test]
    fn list_has_no_secrets_and_delete_removes_one() {
        let mut vault = vault("list");
        vault
            .unlock(&SecretString::new("master-pass"))
            .expect("unlock");
        let first = vault.put(&credential("ada", "pw-1")).expect("put");
        let second = vault.put(&credential("grace", "pw-2")).expect("put");
        let summaries = vault.list().expect("list");
        assert_eq!(summaries.len(), 2);
        assert_eq!(summaries[0].username, "ada");

        vault.delete(first).expect("delete");
        let remaining = vault.list().expect("list");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].id, second);
        assert!(vault.delete(first).is_err());
        let _ = std::fs::remove_file(vault.path());
    }

    #[test]
    fn put_replaces_an_existing_id_without_growing_the_list() {
        let mut vault = vault("replace");
        vault
            .unlock(&SecretString::new("master-pass"))
            .expect("unlock");
        let id = vault.put(&credential("ada", "old")).expect("put");
        let mut updated = credential("ada", "new");
        updated.id = Some(id);
        vault.put(&updated).expect("replace");

        let summaries = vault.list().expect("list");
        assert_eq!(summaries.len(), 1);
        assert_eq!(vault.get(id).expect("get").password.expose(), "new");
        let _ = std::fs::remove_file(vault.path());
    }

    #[test]
    fn an_empty_master_password_is_refused() {
        let mut vault = vault("empty");
        assert!(vault.unlock(&SecretString::new("")).is_err());
        assert!(!vault.is_unlocked());
    }

    #[test]
    fn a_tampered_ciphertext_is_detected() {
        let mut vault = vault("tamper");
        let path = vault.path().to_path_buf();
        vault
            .unlock(&SecretString::new("master-pass"))
            .expect("unlock");
        vault.put(&credential("ada", "pw")).expect("put");

        let mut envelope = vault.read_envelope().expect("read").expect("envelope");
        let mut bytes = decode(&envelope.ciphertext).expect("decode");
        bytes[0] ^= 0xff;
        envelope.ciphertext = encode(&bytes);
        vault.write(&envelope).expect("write");

        let mut reopened = EncryptedVault::new(&path);
        assert!(matches!(
            reopened.unlock(&SecretString::new("master-pass")),
            Err(StorageError::Crypto(_))
        ));
        let _ = std::fs::remove_file(&path);
    }
}
