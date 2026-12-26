//! Looks for a newer version of the app on GitHub, only when asked, and fetches
//! it. The file must match the SHA-256 that GitHub publishes for it.

use crate::{Error, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::time::Duration;

const RELEASES: &str = "https://api.github.com/repos/wards999/dealt/releases?per_page=20";
const FILES: &str = "https://github.com/wards999/dealt/releases/download/";
const MAX_FILE: usize = 200 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Update {
    pub version: String,
    url: String,
    sha256: String,
}

/// Another list of releases, to try the whole path without a real one.
fn test_feed() -> Option<String> {
    std::env::var("DEALT_UPDATE_FEED").ok()
}

fn numbers(version: &str) -> Option<[u64; 3]> {
    let parts: Vec<u64> = version.split('.').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    parts.try_into().ok()
}

/// What this computer's file is called in a release.
fn file_name(version: &str) -> String {
    let end = if cfg!(target_os = "macos") { "mac.dmg" } else { "windows.exe" };
    format!("Dealt-{version}-{end}")
}

/// The newest finished release above `current` with a file for this computer.
fn pick(releases: &Value, current: &str, files: &str) -> Result<Option<Update>> {
    let Some(list) = releases.as_array() else {
        let text = releases["message"].as_str().unwrap_or("an answer the app does not understand");
        return Err(Error::invalid(format!("GitHub said: {text}")));
    };
    let current = numbers(current).unwrap_or_default();
    let found = list.iter().filter(|r| r["draft"] == false && r["prerelease"] == false).filter_map(|r| {
        let version = r["tag_name"].as_str()?.strip_prefix('v')?;
        let number = numbers(version).filter(|n| *n > current)?;
        let name = file_name(version);
        let file = r["assets"].as_array()?.iter().find(|a| a["name"] == *name)?;
        let sha256 = file["digest"].as_str()?.strip_prefix("sha256:")?;
        let url = file["browser_download_url"].as_str().filter(|u| u.starts_with(files))?;
        let whole = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
        whole.then(|| (number, Update { version: version.into(), url: url.into(), sha256: sha256.to_lowercase() }))
    });
    Ok(found.max_by_key(|(number, _)| *number).map(|(_, update)| update))
}

fn matches(data: &[u8], sha256: &str) -> bool {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect::<String>() == sha256
}

fn failed(e: reqwest::Error) -> Error {
    match crate::transport::network(e) {
        Error::Network(text) => Error::invalid(format!("Could not reach GitHub: {text}")),
        other => other,
    }
}

fn http(limit: Duration) -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent("Dealt")
        .https_only(test_feed().is_none())
        .connect_timeout(Duration::from_secs(15))
        .timeout(limit)
        .build()
        .map_err(failed)
}

/// One request to GitHub, which learns nothing but that somebody asked.
pub async fn check(current: &str) -> Result<Option<Update>> {
    let feed = test_feed();
    let request = http(Duration::from_secs(30))?.get(feed.as_deref().unwrap_or(RELEASES));
    let answer = request.header("accept", "application/vnd.github+json").send().await.map_err(failed)?;
    let releases = answer.json().await.map_err(failed)?;
    pick(&releases, current, if feed.is_some() { "http" } else { FILES })
}

pub async fn download(update: &Update) -> Result<Vec<u8>> {
    let answer = http(Duration::from_secs(900))?.get(&update.url).send().await.map_err(failed)?;
    let mut answer = answer.error_for_status().map_err(failed)?;
    let mut data = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(failed)? {
        if data.len() + chunk.len() > MAX_FILE {
            return Err(Error::invalid("The download is far larger than it should be, so it was stopped."));
        }
        data.extend_from_slice(&chunk);
    }
    if !matches(&data, &update.sha256) {
        return Err(Error::invalid("The download is not the file GitHub published, so nothing was changed. Please try again later."));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn release(version: &str) -> Value {
        json!({ "tag_name": format!("v{version}"), "draft": false, "prerelease": false, "assets": [
            { "name": "notes.txt", "browser_download_url": format!("{FILES}x"), "digest": format!("sha256:{}", "0".repeat(64)) },
            { "name": file_name(version), "browser_download_url": format!("{FILES}v{version}/file"), "digest": format!("sha256:{}", "aB".repeat(32)) },
        ] })
    }

    fn found(releases: Value, current: &str) -> Option<String> {
        pick(&releases, current, FILES).unwrap().map(|u| u.version)
    }

    #[test]
    fn finds_the_newest_by_number() {
        let list = json!([release("0.1.9"), release("0.1.10"), release("0.1.2")]);
        assert_eq!(found(list.clone(), "0.1.9"), Some("0.1.10".into()));
        assert_eq!(found(list.clone(), "0.1.10"), None);
        assert_eq!(found(list, "0.2.0"), None);
        assert_eq!(found(json!([]), "0.1.0"), None);
        let update = pick(&json!([release("1.0.0")]), "0.1.0", FILES).unwrap().unwrap();
        assert_eq!((update.url, update.sha256), (format!("{FILES}v1.0.0/file"), "ab".repeat(32)));
    }

    #[test]
    fn passes_over_what_cannot_be_trusted() {
        let with = |path: &str, value: Value| {
            let mut r = release("9.0.0");
            *r.pointer_mut(path).unwrap() = value;
            found(json!([r, release("0.2.0")]), "0.1.0")
        };
        for (path, value) in [
            ("/draft", json!(true)),
            ("/prerelease", json!(true)),
            ("/tag_name", json!("9.0.0")),
            ("/tag_name", json!("v9.0.0-test")),
            ("/assets", json!([])),
            ("/assets/1/name", json!("Dealt-8.0.0-windows.exe")),
            ("/assets/1/digest", json!(null)),
            ("/assets/1/digest", json!("sha256:abc")),
            ("/assets/1/browser_download_url", json!("https://example.com/file")),
        ] {
            assert_eq!(with(path, value), Some("0.2.0".into()), "{path}");
        }
    }

    #[test]
    fn says_what_github_said() {
        let e = pick(&json!({ "message": "API rate limit exceeded" }), "0.1.0", FILES).unwrap_err();
        assert_eq!(e.to_string(), "GitHub said: API rate limit exceeded");
    }

    #[test]
    fn a_changed_file_does_not_match() {
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert!(matches(b"abc", abc));
        assert!(!matches(b"abd", abc));
    }
}
