//! Outlook mail, through Microsoft Graph. So far only what the sign-in check needs.

use crate::auth::{refresh, ClientConfig, SignIn, MICROSOFT, MICROSOFT_TOKEN_URL};
use crate::transport::network;
use crate::{Error, Result};
use serde::Deserialize;
use std::time::Duration;

pub const API: &str = "https://graph.microsoft.com";

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub display_name: String,
    #[serde(default)]
    pub total_item_count: u64,
    #[serde(default)]
    pub unread_item_count: u64,
}

/// Finishes a sign-in, renews it once and lists the folders: everything that has
/// to work before mail can be read. Reads no mail.
pub async fn check(http: &reqwest::Client, attempt: SignIn, config: &ClientConfig, limit: Duration) -> Result<Vec<Folder>> {
    let tokens = attempt.finish(http, MICROSOFT_TOKEN_URL, config, limit).await?;
    let lasting = tokens.refresh_token.expect("finish checks this");
    let again = refresh(&MICROSOFT, http, MICROSOFT_TOKEN_URL, config, &lasting).await?;
    folders(http, API, &again.access_token).await
}

/// The general errors speak of Google; these are about Microsoft.
pub fn explain(e: Error) -> String {
    match e {
        Error::Network(m) => format!("Could not reach Microsoft ({m})"),
        Error::Api(m) => format!("Microsoft refused: {m}"),
        other => other.to_string(),
    }
}

/// The top folders, at most the first hundred.
pub async fn folders(http: &reqwest::Client, api: &str, access_token: &str) -> Result<Vec<Folder>> {
    #[derive(Deserialize)]
    struct Reply {
        value: Vec<Folder>,
    }
    let response = http
        .get(format!("{api}/v1.0/me/mailFolders?$top=100"))
        .bearer_auth(access_token)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(network)?;
    let status = response.status();
    let body = response.bytes().await.map_err(network)?;
    if !status.is_success() {
        let v: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        let message = v["error"]["message"].as_str().filter(|m| !m.is_empty()).map(String::from);
        return Err(Error::Api(message.unwrap_or_else(|| status.to_string())));
    }
    let reply: Reply = serde_json::from_slice(&body).map_err(|_| Error::Api("Outlook's answer could not be read".into()))?;
    Ok(reply.value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::tests::serve;

    #[tokio::test]
    async fn lists_folders_and_passes_on_a_refusal() {
        let good = r#"{"value":[{"id":"A","displayName":"Inbox","totalItemCount":7,"unreadItemCount":2},{"id":"B","displayName":"Åland"}]}"#;
        let bad = r#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#;
        let (url, seen) = serve(vec![(200, good), (403, bad), (502, "oops")]).await;
        let http = reqwest::Client::new();
        let list = folders(&http, &url, "secret").await.unwrap();
        assert_eq!(list[0], Folder { display_name: "Inbox".into(), total_item_count: 7, unread_item_count: 2 });
        assert_eq!((list[1].display_name.as_str(), list[1].total_item_count), ("Åland", 0));
        assert_eq!(folders(&http, &url, "x").await, Err(Error::Api("Access is denied.".into())));
        assert!(folders(&http, &url, "x").await.is_err());
        assert!(seen.await.unwrap()[0].to_lowercase().contains("authorization: bearer secret"));
    }
}
