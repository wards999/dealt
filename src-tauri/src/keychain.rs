//! Secrets live in Windows Credential Manager or the macOS Keychain only.

use mailcore::auth::ClientConfig;
use mailcore::{Error, Result};
use serde::{Deserialize, Serialize};

const SERVICE: &str = if cfg!(test) { "dealt-test" } else { "dealt" };
/// What the app was called before.
const OLD_SERVICE: &str = if cfg!(test) { "gmail-app-test" } else { "gmail-app" };
const CLIENT: &str = "oauth-client";
/// The addresses signed in to; the first one opens first.
const ACCOUNTS: &str = "accounts";
/// Before there could be several mailboxes, the only one's.
const TOKEN: &str = "refresh-token";
/// The application ID for Outlook. No secret, but it belongs with the rest.
const OUTLOOK: &str = "outlook-client";

fn failed(e: keyring::Error) -> Error {
    Error::invalid(format!("Could not use the system keychain: {e}"))
}

/// Windows allows 1,280 characters in one entry, and Microsoft's sign-ins can be
/// longer. Those are cut up into further entries.
const LIMIT: usize = if cfg!(windows) { 1200 } else { usize::MAX };
/// Starts an entry that only says where its parts are.
const PARTS: &str = "\u{1}parts ";

fn read_entry(name: &str) -> Result<Option<String>> {
    match keyring::Entry::new(SERVICE, name).and_then(|e| e.get_password()) {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(failed(e)),
    }
}

fn write_entry(name: &str, value: &str) -> Result<()> {
    keyring::Entry::new(SERVICE, name).and_then(|e| e.set_password(value)).map_err(failed)
}

/// The names of the parts an entry is made of, if it is.
fn parts(name: &str, value: Option<&str>) -> Vec<String> {
    let set = value.and_then(|v| v.strip_prefix(PARTS)).and_then(|v| v.split_once(' '));
    let Some((set, Ok(count))) = set.map(|(set, n)| (set, n.parse::<usize>())) else { return Vec::new() };
    (0..count).map(|i| format!("{name}#{set}{i}")).collect()
}

fn read(name: &str) -> Result<Option<String>> {
    let value = read_entry(name)?;
    let parts = parts(name, value.as_deref());
    if parts.is_empty() {
        return Ok(value);
    }
    // As good as not there if a part is missing.
    parts.iter().map(|p| read_entry(p)).collect()
}

fn write(name: &str, value: &str) -> Result<()> {
    let before = parts(name, read_entry(name)?.as_deref());
    let letters: Vec<char> = value.chars().collect();
    if letters.len() <= LIMIT {
        write_entry(name, value)?;
    } else {
        // Beside the old parts, so that being cut short leaves the old value whole.
        let set = if before.first().is_some_and(|p| p.ends_with("#a0")) { "b" } else { "a" };
        let chunks: Vec<String> = letters.chunks(LIMIT).map(|c| c.iter().collect()).collect();
        for (i, chunk) in chunks.iter().enumerate() {
            write_entry(&format!("{name}#{set}{i}"), chunk)?;
        }
        write_entry(name, &format!("{PARTS}{set} {}", chunks.len()))?;
    }
    before.iter().try_for_each(|p| forget_entry(p))
}

/// Moves what is saved under the app's old name. Nothing is removed there until
/// all of it is saved here, and nothing saved here is replaced.
pub fn move_from_old_name() -> Result<()> {
    let old = |name: &str| keyring::Entry::new(OLD_SERVICE, name).map_err(failed);
    let get = |name: &str| match old(name)?.get_password() {
        Ok(value) => Ok(Some(value)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(failed(e)),
    };
    let list = get(ACCOUNTS)?;
    let emails: Vec<String> = list.as_deref().and_then(|t| serde_json::from_str(t).ok()).unwrap_or_default();
    let mut names: Vec<String> = emails.iter().map(|e| entry(e)).collect();
    // The list goes last: without it a move that was cut short starts again.
    names.extend([CLIENT, TOKEN, OUTLOOK, ACCOUNTS].map(String::from));
    let mut found = Vec::new();
    for name in names {
        if let Some(value) = get(&name)? {
            if read(&name)?.is_none() {
                write(&name, &value)?;
            }
            found.push(name);
        }
    }
    for name in found {
        old(&name)?.delete_credential().map_err(failed)?;
    }
    Ok(())
}

pub fn client() -> Result<Option<ClientConfig>> {
    Ok(read(CLIENT)?.and_then(|text| serde_json::from_str(&text).ok()))
}

pub fn save_client(config: &ClientConfig) -> Result<()> {
    write(CLIENT, &serde_json::to_string(config).expect("plain text fields"))
}

fn forget(name: &str) -> Result<()> {
    let parts = parts(name, read_entry(name)?.as_deref());
    forget_entry(name)?;
    parts.iter().try_for_each(|p| forget_entry(p))
}

fn forget_entry(name: &str) -> Result<()> {
    match keyring::Entry::new(SERVICE, name).and_then(|e| e.delete_credential()) {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(failed(e)),
    }
}

pub fn outlook_id() -> Result<Option<String>> {
    read(OUTLOOK)
}

pub fn save_outlook_id(id: &str) -> Result<()> {
    write(OUTLOOK, id)
}

/// One mailbox's sign-in. It keeps its own client, because Google's free kind
/// works only for the account that made it.
#[derive(Clone, Serialize, Deserialize)]
pub struct Saved {
    /// Not Gmail. Older versions only knew that.
    #[serde(default)]
    pub outlook: bool,
    pub client: ClientConfig,
    pub refresh_token: String,
}

fn entry(email: &str) -> String {
    format!("account:{}", email.to_lowercase())
}

pub fn accounts() -> Result<Vec<String>> {
    Ok(read(ACCOUNTS)?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default())
}

fn save_accounts(list: &[String]) -> Result<()> {
    write(ACCOUNTS, &serde_json::json!(list).to_string())
}

pub fn account(email: &str) -> Result<Option<Saved>> {
    Ok(read(&entry(email))?.and_then(|text| serde_json::from_str(&text).ok()))
}

pub fn save_account(email: &str, saved: &Saved) -> Result<()> {
    write(&entry(email), &serde_json::to_string(saved).expect("plain text fields"))?;
    let mut list = accounts()?;
    if !list.iter().any(|a| a.eq_ignore_ascii_case(email)) {
        list.push(email.into());
        save_accounts(&list)?;
    }
    Ok(())
}

/// Replaces a sign-in that is still the saved one.
pub fn renew(old_token: &str, saved: &Saved) -> Result<()> {
    for email in accounts()? {
        if account(&email)?.is_some_and(|s| s.outlook == saved.outlook && s.refresh_token == old_token) {
            write(&entry(&email), &serde_json::to_string(saved).expect("plain text fields"))?;
        }
    }
    Ok(())
}

pub fn forget_account(email: &str) -> Result<()> {
    forget(&entry(email))?;
    let mut list = accounts()?;
    list.retain(|a| !a.eq_ignore_ascii_case(email));
    save_accounts(&list)
}

/// This mailbox opens first from now on.
pub fn put_first(email: &str) -> Result<()> {
    let mut list = accounts()?;
    list.sort_by_key(|a| !a.eq_ignore_ascii_case(email));
    save_accounts(&list)
}

/// The sign-in an earlier version saved, before it knew whose it was.
pub fn old_sign_in() -> Result<Option<Saved>> {
    Ok(match (client()?, read(TOKEN)?) {
        (Some(client), Some(refresh_token)) => Some(Saved { outlook: false, client, refresh_token }),
        _ => None,
    })
}

pub fn forget_old_sign_in() -> Result<()> {
    forget(TOKEN)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uses the real system keychain, under a separate name.
    #[test]
    fn each_mailbox_keeps_its_own_sign_in() {
        let client = |id: &str| ClientConfig { client_id: id.into(), client_secret: Some("s".into()) };
        let save = |email: &str, token: &str| save_account(email, &Saved { outlook: false, client: client(email), refresh_token: token.into() }).unwrap();
        let token = |email: &str| account(email).unwrap().map(|s| s.refresh_token);
        for a in accounts().unwrap() {
            forget_account(&a).unwrap();
        }
        save("Ann@x.test", "1");
        save("bob@x.test", "2");
        save("ann@x.test", "3");
        assert_eq!(accounts().unwrap(), ["Ann@x.test", "bob@x.test"], "signing in again adds nothing");
        assert_eq!((token("ANN@x.test"), token("bob@x.test")), (Some("3".into()), Some("2".into())));
        assert_eq!(account("bob@x.test").unwrap().unwrap().client.client_id, "bob@x.test");
        put_first("bob@x.test").unwrap();
        assert_eq!(accounts().unwrap(), ["bob@x.test", "Ann@x.test"]);
        forget_account("ann@x.test").unwrap();
        assert_eq!((accounts().unwrap(), token("Ann@x.test")), (vec!["bob@x.test".to_string()], None));
        forget_account("bob@x.test").unwrap();
        forget_account("bob@x.test").unwrap();

        // Longer than Windows takes, twice, then short again.
        for token in ["é1".repeat(2000), "é2".repeat(1500), "3".into()] {
            let saved = Saved { outlook: true, client: client("o"), refresh_token: token.clone() };
            save_account("long@x.test", &saved).unwrap();
            let read = account("long@x.test").unwrap().unwrap();
            assert!(read.outlook && read.refresh_token == token);
        }
        for part in ["a0", "a1", "a2", "a3", "b0", "b1", "b2"] {
            assert_eq!(read_entry(&format!("account:long@x.test#{part}")).unwrap(), None);
        }
        let new = Saved { outlook: true, client: client("o"), refresh_token: "4".repeat(3000) };
        renew("other", &new).unwrap();
        assert_eq!(token("long@x.test"), Some("3".into()));
        renew("3", &new).unwrap();
        assert_eq!(token("long@x.test"), Some("4".repeat(3000)));
        forget_account("long@x.test").unwrap();
        renew("3", &new).unwrap();
        assert_eq!(token("long@x.test"), None, "does not come back after signing out");
        assert_eq!(read_entry("account:long@x.test#a0").unwrap(), None);

        write(TOKEN, "old").unwrap();
        save_client(&client("c")).unwrap();
        assert_eq!(old_sign_in().unwrap().unwrap().refresh_token, "old");
        forget_old_sign_in().unwrap();
        assert!(old_sign_in().unwrap().is_none());
        for name in [CLIENT, ACCOUNTS] {
            forget(name).unwrap();
        }

        let old = |name: &str| keyring::Entry::new(OLD_SERVICE, name).unwrap();
        let saved = serde_json::to_string(&Saved { outlook: false, client: client("c"), refresh_token: "moved".into() }).unwrap();
        old(ACCOUNTS).set_password(r#"["Cat@x.test"]"#).unwrap();
        old(&entry("cat@x.test")).set_password(&saved).unwrap();
        old(OUTLOOK).set_password("id").unwrap();
        move_from_old_name().unwrap();
        move_from_old_name().unwrap();
        assert_eq!((accounts().unwrap(), token("cat@x.test")), (vec!["Cat@x.test".to_string()], Some("moved".into())));
        assert_eq!(outlook_id().unwrap(), Some("id".into()));
        assert!(old(ACCOUNTS).get_password().is_err() && old(&entry("cat@x.test")).get_password().is_err());
        forget_account("cat@x.test").unwrap();
        for name in [OUTLOOK, ACCOUNTS] {
            forget(name).unwrap();
        }
    }
}
