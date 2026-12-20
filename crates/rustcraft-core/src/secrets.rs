//! API key storage: environment variables first, then the OS keychain.
//!
//! Keys are never written to RustCraft's configuration files. A provider's
//! key comes from its configured environment variable when set, otherwise
//! from the platform credential store (Windows Credential Manager, macOS
//! Keychain, Secret Service on Linux) under the `RustCraft` service.

use thiserror::Error;

/// Service name used for every keychain entry.
const SERVICE: &str = "RustCraft";

/// Errors from the platform credential store.
#[derive(Debug, Error)]
pub enum SecretError {
    #[error("the OS keychain is unavailable: {0}")]
    Keychain(String),
}

/// Resolve a provider's API key: the environment variable wins, then the
/// OS keychain entry stored under the provider id.
pub fn provider_key(provider_id: &str, api_key_env: Option<&str>) -> Option<String> {
    let env_value = api_key_env.and_then(|variable| std::env::var(variable).ok());
    let keychain_value = keychain_entry(provider_id)
        .ok()
        .and_then(|entry| entry.get_password().ok());
    resolve(env_value, keychain_value)
}

/// Store a provider key in the OS keychain.
pub fn set_provider_key(provider_id: &str, key: &str) -> Result<(), SecretError> {
    keychain_entry(provider_id)?
        .set_password(key)
        .map_err(|err| SecretError::Keychain(err.to_string()))
}

/// Remove a provider key from the OS keychain (missing entries are fine).
pub fn delete_provider_key(provider_id: &str) -> Result<(), SecretError> {
    match keychain_entry(provider_id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(err) => Err(SecretError::Keychain(err.to_string())),
    }
}

fn keychain_entry(provider_id: &str) -> Result<keyring::Entry, SecretError> {
    keyring::Entry::new(SERVICE, provider_id).map_err(|err| SecretError::Keychain(err.to_string()))
}

/// Pick the first non-empty key, preferring the environment variable.
fn resolve(env_value: Option<String>, keychain_value: Option<String>) -> Option<String> {
    env_value
        .into_iter()
        .chain(keychain_value)
        .map(|value| value.trim().to_string())
        .find(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_var_wins_over_keychain() {
        assert_eq!(
            resolve(Some("from-env".into()), Some("from-keychain".into())),
            Some("from-env".into())
        );
    }

    #[test]
    fn keychain_is_the_fallback() {
        assert_eq!(
            resolve(None, Some("from-keychain".into())),
            Some("from-keychain".into())
        );
        assert_eq!(
            resolve(Some("   ".into()), Some("from-keychain".into())),
            Some("from-keychain".into())
        );
    }

    #[test]
    fn no_key_resolves_to_none() {
        assert_eq!(resolve(None, None), None);
        assert_eq!(resolve(Some("".into()), Some("  ".into())), None);
    }
}
