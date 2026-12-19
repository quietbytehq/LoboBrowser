//! Encrypted key backup and the optional PIN.
//!
//! A backup is a small JSON file holding the API keys encrypted with a
//! passphrase: Argon2id turns the passphrase into a 256-bit key, and
//! XChaCha20-Poly1305 encrypts the keys (and detects any change to the file).
//! The keys only exist in clear inside DSH; the browser just passes the
//! encrypted file along.
//!
//! The PIN is stored only as an Argon2id hash (PHC string).

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use zeroize::Zeroizing;

pub const FORMAT: &str = "lobster-key-backup";
/// Argon2id cost for backups: 64 MiB, 3 passes (OWASP's recommended minimum is lower).
const M_COST: u32 = 64 * 1024;
const T_COST: u32 = 3;
pub const MIN_PASSPHRASE: usize = 10;

#[derive(Debug, PartialEq, Eq)]
pub enum BackupError {
    /// Passphrase too short.
    WeakPassphrase,
    /// Not a Lobster key backup, or a newer format.
    NotABackup,
    /// Wrong passphrase, or the file was changed.
    WrongPassphrase,
    Crypto,
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            BackupError::WeakPassphrase => "the passphrase needs at least 10 characters",
            BackupError::NotABackup => "this is not a Lobster key backup file",
            BackupError::WrongPassphrase => "wrong passphrase, or the backup file was changed",
            BackupError::Crypto => "the backup could not be encrypted",
        })
    }
}

impl std::error::Error for BackupError {}

#[derive(Serialize, Deserialize)]
struct Kdf {
    alg: String,
    m: u32,
    t: u32,
    p: u32,
    salt: String,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    format: String,
    v: u32,
    kdf: Kdf,
    nonce: String,
    data: String,
}

fn derive(
    passphrase: &str,
    salt: &[u8],
    m: u32,
    t: u32,
    p: u32,
) -> Result<Zeroizing<[u8; 32]>, BackupError> {
    // Refuse silly costs from a crafted file (memory bomb or no protection).
    if !(8 * 1024..=1024 * 1024).contains(&m) || !(1..=10).contains(&t) || !(1..=4).contains(&p) {
        return Err(BackupError::NotABackup);
    }
    let params = Params::new(m, t, p, Some(32)).map_err(|_| BackupError::Crypto)?;
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|_| BackupError::Crypto)?;
    Ok(key)
}

fn random<const N: usize>() -> Result<[u8; N], BackupError> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|_| BackupError::Crypto)?;
    Ok(b)
}

/// Encrypt `keys` (provider id -> API key) with `passphrase`.
pub fn export(
    keys: &BTreeMap<String, Zeroizing<String>>,
    passphrase: &str,
) -> Result<String, BackupError> {
    if passphrase.chars().count() < MIN_PASSPHRASE {
        return Err(BackupError::WeakPassphrase);
    }
    let salt = random::<16>()?;
    let nonce = random::<24>()?;
    let key = derive(passphrase, &salt, M_COST, T_COST, 1)?;
    let plain: BTreeMap<&str, &str> = keys.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let plain = Zeroizing::new(serde_json::to_vec(&plain).map_err(|_| BackupError::Crypto)?);
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let data = cipher
        .encrypt(
            XNonce::from_slice(&nonce),
            FORMAT
                .as_bytes()
                .iter()
                .chain(plain.iter())
                .copied()
                .collect::<Vec<u8>>()
                .as_slice(),
        )
        .map_err(|_| BackupError::Crypto)?;
    let env = Envelope {
        format: FORMAT.into(),
        v: 1,
        kdf: Kdf {
            alg: "argon2id".into(),
            m: M_COST,
            t: T_COST,
            p: 1,
            salt: B64.encode(salt),
        },
        nonce: B64.encode(nonce),
        data: B64.encode(data),
    };
    serde_json::to_string_pretty(&env).map_err(|_| BackupError::Crypto)
}

/// Decrypt a backup made by [`export`].
pub fn import(
    file: &str,
    passphrase: &str,
) -> Result<BTreeMap<String, Zeroizing<String>>, BackupError> {
    let env: Envelope = serde_json::from_str(file).map_err(|_| BackupError::NotABackup)?;
    if env.format != FORMAT || env.v != 1 || env.kdf.alg != "argon2id" {
        return Err(BackupError::NotABackup);
    }
    let salt = B64
        .decode(&env.kdf.salt)
        .map_err(|_| BackupError::NotABackup)?;
    let nonce = B64
        .decode(&env.nonce)
        .map_err(|_| BackupError::NotABackup)?;
    let data = B64.decode(&env.data).map_err(|_| BackupError::NotABackup)?;
    if nonce.len() != 24 || salt.len() < 16 {
        return Err(BackupError::NotABackup);
    }
    let key = derive(passphrase, &salt, env.kdf.m, env.kdf.t, env.kdf.p)?;
    let cipher = XChaCha20Poly1305::new(key.as_ref().into());
    let plain = Zeroizing::new(
        cipher
            .decrypt(XNonce::from_slice(&nonce), data.as_slice())
            .map_err(|_| BackupError::WrongPassphrase)?,
    );
    let body = plain
        .strip_prefix(FORMAT.as_bytes())
        .ok_or(BackupError::NotABackup)?;
    let map: BTreeMap<String, String> =
        serde_json::from_slice(body).map_err(|_| BackupError::NotABackup)?;
    Ok(map
        .into_iter()
        .map(|(k, v)| (k, Zeroizing::new(v)))
        .collect())
}

/// PIN rules: 4 to 32 characters.
pub fn pin_ok(pin: &str) -> bool {
    (4..=32).contains(&pin.chars().count())
}

/// Hash a PIN for storage (Argon2id, PHC string with its own salt).
pub fn hash_pin(pin: &str) -> Result<String, BackupError> {
    let salt = SaltString::encode_b64(&random::<16>()?).map_err(|_| BackupError::Crypto)?;
    let params = Params::new(19 * 1024, 2, 1, None).map_err(|_| BackupError::Crypto)?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(pin.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|_| BackupError::Crypto)
}

/// Check a PIN against a stored hash.
pub fn verify_pin(pin: &str, stored: &str) -> bool {
    PasswordHash::new(stored)
        .map(|h| {
            Argon2::default()
                .verify_password(pin.as_bytes(), &h)
                .is_ok()
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> BTreeMap<String, Zeroizing<String>> {
        [
            ("deepseek", "sk-test-1234567890abcdef"),
            ("openai", "sk-proj-abcdefghij0123456789"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), Zeroizing::new(v.to_string())))
        .collect()
    }

    #[test]
    fn backup_round_trip() {
        let file = export(&keys(), "correct horse battery").unwrap();
        assert!(!file.contains("sk-test"), "keys must not appear in clear");
        let back = import(&file, "correct horse battery").unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back["deepseek"].as_str(), "sk-test-1234567890abcdef");
    }

    #[test]
    fn wrong_passphrase_and_tampering_are_refused() {
        let file = export(&keys(), "correct horse battery").unwrap();
        assert_eq!(
            import(&file, "wrong horse battery").unwrap_err(),
            BackupError::WrongPassphrase
        );
        let mut env: serde_json::Value = serde_json::from_str(&file).unwrap();
        let mut data = B64.decode(env["data"].as_str().unwrap()).unwrap();
        data[5] ^= 1;
        env["data"] = B64.encode(data).into();
        assert_eq!(
            import(&env.to_string(), "correct horse battery").unwrap_err(),
            BackupError::WrongPassphrase
        );
    }

    #[test]
    fn weak_passphrase_and_junk_are_refused() {
        assert_eq!(
            export(&keys(), "short").unwrap_err(),
            BackupError::WeakPassphrase
        );
        assert_eq!(
            import("{}", "whatever passphrase").unwrap_err(),
            BackupError::NotABackup
        );
        let file = export(&keys(), "correct horse battery").unwrap();
        let bomb = file.replace("\"m\": 65536", "\"m\": 99999999");
        assert_eq!(
            import(&bomb, "correct horse battery").unwrap_err(),
            BackupError::NotABackup
        );
    }

    #[test]
    fn pin_hash_verifies() {
        let h = hash_pin("4711").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_pin("4711", &h));
        assert!(!verify_pin("4712", &h));
        assert!(pin_ok("1234") && !pin_ok("123"));
    }
}
