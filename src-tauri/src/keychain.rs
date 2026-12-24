//! Secrets live in Windows Credential Manager or the macOS Keychain only.

use mailcore::auth::ClientConfig;
use mailcore::{Error, Result};

const SERVICE: &str = if cfg!(test) { "gmail-app-test" } else { "gmail-app" };
const CLIENT: &str = "oauth-client";
// LATER(accounts): one entry per address.
const TOKEN: &str = "refresh-token";

fn failed(e: keyring::Error) -> Error {
    Error::invalid(format!("Could not use the system keychain: {e}"))
}

fn read(name: &str) -> Result<Option<String>> {
    match keyring::Entry::new(SERVICE, name).and_then(|e| e.get_password()) {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(failed(e)),
    }
}

fn write(name: &str, value: &str) -> Result<()> {
    keyring::Entry::new(SERVICE, name)
        .and_then(|e| e.set_password(value))
        .map_err(failed)
}

pub fn client() -> Result<Option<ClientConfig>> {
    Ok(read(CLIENT)?.and_then(|text| serde_json::from_str(&text).ok()))
}

pub fn save_client(config: &ClientConfig) -> Result<()> {
    write(CLIENT, &serde_json::to_string(config).expect("plain text fields"))
}

pub fn refresh_token() -> Result<Option<String>> {
    read(TOKEN)
}

pub fn save_refresh_token(token: &str) -> Result<()> {
    write(TOKEN, token)
}

pub fn forget_refresh_token() -> Result<()> {
    match keyring::Entry::new(SERVICE, TOKEN).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(failed(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real system keychain, under a separate name.
    #[test]
    fn a_token_is_kept_and_forgotten() {
        save_refresh_token("sample").unwrap();
        assert_eq!(refresh_token().unwrap().as_deref(), Some("sample"));
        forget_refresh_token().unwrap();
        assert_eq!(refresh_token().unwrap(), None);
        forget_refresh_token().unwrap();
    }
}
