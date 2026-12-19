//! API key vault for DSH.
//!
//! Keys live in the OS keychain (Secret Service on Linux, Credential Manager
//! on Windows, Keychain on macOS). DSH never writes a key to a file or a log,
//! and only hands a key out for its own provider's domain (see
//! [`host_allowed`]).

pub mod backup;

use std::collections::HashMap;
use std::fmt;
use std::sync::Mutex;
use zeroize::Zeroize;
pub use zeroize::Zeroizing;

/// Keychain "service" name every DSH key is stored under.
pub const SERVICE: &str = "io.github.quietbytehq.dsh";

/// Why a vault operation failed. Never contains the key itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VaultError {
    /// The key does not look like an API key.
    InvalidKey(&'static str),
    /// The OS keychain refused or is not available.
    Keychain(String),
}

impl fmt::Display for VaultError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VaultError::InvalidKey(why) => write!(f, "that key doesn't look right: {why}"),
            VaultError::Keychain(why) => write!(f, "the system keychain is not available: {why}"),
        }
    }
}

impl std::error::Error for VaultError {}

enum Backend {
    System,
    Memory(Mutex<HashMap<String, Zeroizing<String>>>),
}

/// The key store.
pub struct Vault {
    backend: Backend,
}

impl Vault {
    /// The OS keychain.
    pub fn system() -> Self {
        Vault {
            backend: Backend::System,
        }
    }

    /// An in-memory store that forgets everything on exit. For tests and for
    /// machines without a keychain, where keys must then be re-entered each run.
    pub fn memory() -> Self {
        Vault {
            backend: Backend::Memory(Mutex::new(HashMap::new())),
        }
    }

    /// Store `key` for `provider`, replacing any older key.
    pub fn set(&self, provider: &str, key: &str) -> Result<(), VaultError> {
        let key = validate_key(key)?;
        match &self.backend {
            Backend::Memory(m) => {
                m.lock()
                    .unwrap()
                    .insert(provider.to_string(), Zeroizing::new(key.to_string()));
                Ok(())
            }
            Backend::System => system::set(provider, key),
        }
    }

    /// The key for `provider`, if there is one. The returned string is wiped
    /// from memory when it is dropped.
    pub fn get(&self, provider: &str) -> Result<Option<Zeroizing<String>>, VaultError> {
        match &self.backend {
            Backend::Memory(m) => Ok(m.lock().unwrap().get(provider).cloned()),
            Backend::System => system::get(provider).map(|k| k.map(Zeroizing::new)),
        }
    }

    /// Delete the key for `provider`. Deleting a missing key is not an error.
    pub fn remove(&self, provider: &str) -> Result<(), VaultError> {
        match &self.backend {
            Backend::Memory(m) => {
                m.lock().unwrap().remove(provider);
                Ok(())
            }
            Backend::System => system::remove(provider),
        }
    }

    /// The masked key for display, or an empty string when there is none.
    pub fn hint(&self, provider: &str) -> String {
        match self.get(provider) {
            Ok(Some(k)) => mask(k.as_str()),
            _ => String::new(),
        }
    }
}

#[cfg(any(target_os = "linux", windows, target_os = "macos"))]
mod system {
    use super::{VaultError, SERVICE};

    fn entry(provider: &str) -> Result<keyring::Entry, VaultError> {
        keyring::Entry::new(SERVICE, provider).map_err(|e| VaultError::Keychain(e.to_string()))
    }

    pub fn set(provider: &str, key: &str) -> Result<(), VaultError> {
        entry(provider)?
            .set_password(key)
            .map_err(|e| VaultError::Keychain(e.to_string()))
    }

    pub fn get(provider: &str) -> Result<Option<String>, VaultError> {
        match entry(provider)?.get_password() {
            Ok(k) => Ok(Some(k)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(VaultError::Keychain(e.to_string())),
        }
    }

    pub fn remove(provider: &str) -> Result<(), VaultError> {
        match entry(provider)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(VaultError::Keychain(e.to_string())),
        }
    }
}

#[cfg(not(any(target_os = "linux", windows, target_os = "macos")))]
mod system {
    use super::VaultError;
    const NONE: &str = "no keychain on this system";
    pub fn set(_: &str, _: &str) -> Result<(), VaultError> {
        Err(VaultError::Keychain(NONE.into()))
    }
    pub fn get(_: &str) -> Result<Option<String>, VaultError> {
        Ok(None)
    }
    pub fn remove(_: &str) -> Result<(), VaultError> {
        Ok(())
    }
}

/// Trim a pasted key and reject anything that cannot be an API key.
pub fn validate_key(key: &str) -> Result<&str, VaultError> {
    let key = key.trim();
    if key.len() < 10 {
        return Err(VaultError::InvalidKey("it is too short"));
    }
    if key.len() > 512 {
        return Err(VaultError::InvalidKey("it is too long"));
    }
    if !key.chars().all(|c| c.is_ascii_graphic()) {
        return Err(VaultError::InvalidKey(
            "it contains spaces or unusual characters",
        ));
    }
    Ok(key)
}

/// Returns true if a key registered for `provider_host` may be sent to `target_host`.
///
/// Only the exact host or its subdomains match, so a key for `api.deepseek.com`
/// can never be sent to `api.deepseek.com.evil.example`.
pub fn host_allowed(provider_host: &str, target_host: &str) -> bool {
    let p = provider_host.trim_end_matches('.').to_ascii_lowercase();
    let t = target_host.trim_end_matches('.').to_ascii_lowercase();
    !p.is_empty() && (t == p || t.ends_with(&format!(".{p}")))
}

/// Mask a key for display: `sk-…a9F2`.
pub fn mask(key: &str) -> String {
    let mut chars: Vec<char> = key.chars().collect();
    let out = if chars.len() <= 8 {
        "…".to_string()
    } else {
        let head: String = chars[..3].iter().collect();
        let tail: String = chars[chars.len() - 4..].iter().collect();
        format!("{head}…{tail}")
    };
    chars.zeroize();
    out
}

/// Remove every occurrence of `key` from `text`. Used on error messages from
/// providers before they reach the browser, in case one echoes the key back.
pub fn redact(text: &str, key: &str) -> String {
    if key.len() < 6 {
        return text.to_string();
    }
    text.replace(key, &mask(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_lock() {
        assert!(host_allowed("api.deepseek.com", "api.deepseek.com"));
        assert!(host_allowed("openrouter.ai", "api.openrouter.ai"));
        assert!(!host_allowed(
            "api.deepseek.com",
            "api.deepseek.com.evil.example"
        ));
        assert!(!host_allowed(
            "api.deepseek.com",
            "evilapi.deepseek.com.example"
        ));
        assert!(!host_allowed("", "anything.example"));
    }

    #[test]
    fn masking() {
        assert_eq!(mask("sk-1234567890a9F2"), "sk-…a9F2");
        assert_eq!(mask("short"), "…");
    }

    #[test]
    fn validation() {
        assert_eq!(
            validate_key("  sk-abcdefghijk \n").unwrap(),
            "sk-abcdefghijk"
        );
        assert!(validate_key("short").is_err());
        assert!(validate_key("sk-abc def ghij").is_err());
    }

    #[test]
    fn memory_vault() {
        let v = Vault::memory();
        assert!(v.get("deepseek").unwrap().is_none());
        v.set("deepseek", "sk-1234567890a9F2").unwrap();
        assert_eq!(v.hint("deepseek"), "sk-…a9F2");
        v.remove("deepseek").unwrap();
        assert_eq!(v.hint("deepseek"), "");
    }

    #[test]
    fn redaction() {
        let k = "sk-1234567890a9F2";
        assert_eq!(redact(&format!("bad key {k}"), k), "bad key sk-…a9F2");
    }
}
