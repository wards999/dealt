//! How requests reach Gmail. The real one uses HTTPS; `mock` answers in memory.

use crate::auth::{self, ClientConfig};
use crate::budget::Budget;
use crate::compose::random_token;
use crate::{Error, Result};
use async_trait::async_trait;
use reqwest::Method;
use serde_json::Value;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

#[derive(Debug, Clone, PartialEq)]
pub enum Payload {
    Get,
    Post(Value),
    Patch(Value),
    /// A finished message to send. Never repeated once Gmail may have it.
    Send { metadata: Value, raw: Vec<u8> },
    /// A draft to store: a new one at `drafts`, or replacing `drafts/<id>`.
    Draft { metadata: Value, raw: Vec<u8> },
    Delete,
}

#[derive(Debug, Clone)]
pub struct Request {
    /// Below `users/me/`.
    pub path: String,
    pub query: Vec<(&'static str, String)>,
    pub payload: Payload,
}

#[async_trait]
pub trait Transport: Send + Sync {
    async fn call(&self, request: Request) -> Result<Vec<u8>>;
}

pub struct Endpoints {
    pub api: String,
    pub token: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Endpoints {
            api: "https://gmail.googleapis.com".into(),
            token: auth::TOKEN_URL.into(),
        }
    }
}

pub struct GmailTransport {
    http: reqwest::Client,
    endpoints: Endpoints,
    config: ClientConfig,
    refresh_token: String,
    access: Mutex<Option<(String, Instant)>>,
    retry_delay: Duration,
    budget: Budget,
}

pub fn http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // The access token must not follow a redirect somewhere else.
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(network)
}

pub(crate) fn network(e: reqwest::Error) -> Error {
    // `without_url` keeps search terms and tokens out of error text.
    let e = e.without_url();
    let mut text = e.to_string();
    let mut source = std::error::Error::source(&e);
    while let Some(s) = source {
        text = s.to_string();
        source = s.source();
    }
    Error::Network(text)
}

impl GmailTransport {
    pub fn new(
        config: ClientConfig,
        refresh_token: String,
        access: Option<(String, Instant)>,
        endpoints: Endpoints,
    ) -> Result<Self> {
        Ok(GmailTransport {
            http: http_client()?,
            endpoints,
            config,
            refresh_token,
            access: Mutex::new(access),
            retry_delay: Duration::from_secs(1),
            budget: Budget::new(Duration::from_secs(60)),
        })
    }

    /// The current access token, refreshed when it is about to run out or when
    /// Gmail has just rejected `rejected`. The lock means one refresh at a time.
    async fn token(&self, rejected: Option<&str>) -> Result<String> {
        let mut access = self.access.lock().await;
        if let Some((token, expires)) = access.as_ref() {
            if Some(token.as_str()) != rejected && Instant::now() + Duration::from_secs(60) < *expires {
                return Ok(token.clone());
            }
        }
        let fresh = auth::refresh(&auth::GOOGLE, &self.http, &self.endpoints.token, &self.config, &self.refresh_token).await?;
        *access = Some((fresh.access_token.clone(), fresh.expires));
        Ok(fresh.access_token)
    }

    fn build(&self, r: &Request, token: &str) -> reqwest::RequestBuilder {
        let api = &self.endpoints.api;
        match &r.payload {
            Payload::Get => self
                .http
                .get(format!("{api}/gmail/v1/users/me/{}", r.path))
                .query(&r.query)
                .timeout(Duration::from_secs(60)),
            Payload::Post(body) | Payload::Patch(body) => self
                .http
                .request(
                    if matches!(r.payload, Payload::Patch(_)) { Method::PATCH } else { Method::POST },
                    format!("{api}/gmail/v1/users/me/{}", r.path),
                )
                .query(&r.query)
                .json(body)
                .timeout(Duration::from_secs(30)),
            Payload::Delete => self
                .http
                .delete(format!("{api}/gmail/v1/users/me/{}", r.path))
                .timeout(Duration::from_secs(30)),
            Payload::Send { metadata, raw } | Payload::Draft { metadata, raw } => {
                let boundary = random_token();
                let mut body = format!(
                    "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{metadata}\r\n\
                     --{boundary}\r\nContent-Type: message/rfc822\r\n\r\n"
                )
                .into_bytes();
                body.extend_from_slice(raw);
                body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
                self.http
                    .request(
                        if r.path.starts_with("drafts/") { Method::PUT } else { Method::POST },
                        format!("{api}/upload/gmail/v1/users/me/{}", r.path),
                    )
                    .query(&[("uploadType", "multipart")])
                    .header("Content-Type", format!("multipart/related; boundary={boundary}"))
                    .body(body)
                    .timeout(Duration::from_secs(300))
            }
        }
        .bearer_auth(token)
    }
}

#[async_trait]
impl Transport for GmailTransport {
    async fn call(&self, request: Request) -> Result<Vec<u8>> {
        let sending = matches!(request.payload, Payload::Send { .. });
        // Repeating this could leave two copies of a draft.
        let creating = matches!(request.payload, Payload::Draft { .. }) && request.path == "drafts";
        let mut rejected: Option<String> = None;
        let mut tries = 0;
        let mut refused = 0;
        loop {
            let token = self.token(rejected.as_deref()).await?;
            tries += 1;
            let last = tries >= 4;
            let delay = self.retry_delay * 2u32.pow(tries - 1);

            self.budget.take(&request).await;
            let response = match self.build(&request, &token).send().await {
                Ok(r) => r,
                // Failing to connect means nothing was sent.
                Err(e) if sending && !e.is_connect() => {
                    let Error::Network(text) = network(e) else { unreachable!() };
                    return Err(Error::MaybeSent(text));
                }
                Err(e) if last || sending || creating => return Err(network(e)),
                Err(_) => {
                    tokio::time::sleep(delay).await;
                    continue;
                }
            };
            let status = response.status();
            let body = match response.bytes().await {
                Ok(b) => b.to_vec(),
                // Gmail had already accepted it.
                Err(_) if sending && status.is_success() => return Ok(b"{}".to_vec()),
                Err(e) if last || sending || creating => return Err(network(e)),
                Err(_) => continue,
            };
            if status.is_success() {
                return Ok(body);
            }
            let (reason, message) = api_error(&body);
            if status.as_u16() == 401 {
                if rejected.is_some() {
                    return Err(Error::SignedOut("Google rejected the sign-in. Please sign in again.".into()));
                }
                rejected = Some(token);
                continue;
            }
            // Refused before anything happened, so safe to repeat.
            let busy = status.as_u16() == 429
                || (status.as_u16() == 403 && (reason.to_ascii_lowercase().contains("ratelimit") || message.contains("per minute")));
            if busy {
                // Too much in one minute, so it can take that long to pass.
                refused += 1;
                if refused > 5 {
                    return Err(Error::invalid("Gmail allows an app only so much in one minute, and that is used up. Please try again in a minute."));
                }
                self.budget.close(self.retry_delay * 2u32.pow(refused));
                tries -= 1;
                continue;
            }
            if status.is_server_error() && sending {
                return Err(Error::MaybeSent(format!("Gmail answered {status}")));
            }
            if status.is_server_error() && !creating && !last {
                tokio::time::sleep(delay).await;
                continue;
            }
            return Err(Error::Api(if message.is_empty() { status.to_string() } else { message }));
        }
    }
}

fn api_error(body: &[u8]) -> (String, String) {
    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    let error = &v["error"];
    (
        error["errors"][0]["reason"].as_str().unwrap_or("").into(),
        error["message"].as_str().unwrap_or("").into(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::tests::{config, serve};
    use serde_json::json;

    async fn transport(replies: Vec<(u16, &'static str)>) -> (GmailTransport, tokio::task::JoinHandle<Vec<String>>) {
        let (url, seen) = serve(replies).await;
        let endpoints = Endpoints { api: url.clone(), token: format!("{url}/token") };
        let mut t = GmailTransport::new(config(), "refresh-1".into(), None, endpoints).unwrap();
        t.retry_delay = Duration::from_millis(1);
        (t, seen)
    }

    fn get() -> Request {
        Request { path: "threads".into(), query: vec![("q", "a b&c".into())], payload: Payload::Get }
    }

    const TOKEN: (u16, &str) = (200, r#"{"access_token":"access-1","expires_in":3600}"#);

    #[tokio::test]
    async fn refreshes_signs_and_escapes() {
        let (t, seen) = transport(vec![TOKEN, (200, "{}"), (200, "{}")]).await;
        t.call(get()).await.unwrap();
        t.call(get()).await.unwrap();
        let seen = seen.await.unwrap();
        assert!(seen[0].contains("refresh_token=refresh-1"));
        assert!(seen[1].starts_with("GET /gmail/v1/users/me/threads?q=a+b%26c"));
        assert!(seen[1].to_lowercase().contains("authorization: bearer access-1"));
    }

    #[tokio::test]
    async fn changes_go_out_with_the_right_method() {
        let (t, seen) = transport(vec![TOKEN, (200, "{}"), (200, "{}")]).await;
        for payload in [Payload::Post(json!({"a": 1})), Payload::Patch(json!({"color": null}))] {
            t.call(Request { path: "labels/Label_1".into(), query: vec![], payload }).await.unwrap();
        }
        let seen = seen.await.unwrap();
        assert!(seen[1].starts_with("POST /gmail/v1/users/me/labels/Label_1 ") && seen[1].ends_with(r#"{"a":1}"#));
        assert!(seen[2].starts_with("PATCH /gmail/v1/users/me/labels/Label_1 ") && seen[2].ends_with(r#"{"color":null}"#));
    }

    #[tokio::test]
    async fn drafts_are_created_once_and_replaced_in_place() {
        let draft = |path: &str| Request {
            path: path.into(), query: vec![], payload: Payload::Draft { metadata: json!({"message": {}}), raw: b"Subject: x\r\n\r\nhi".to_vec() },
        };
        let (t, seen) = transport(vec![TOKEN, (503, "{}"), (200, "{}")]).await;
        assert!(t.call(draft("drafts")).await.is_err(), "a second try could make a second draft");
        t.call(draft("drafts/d1")).await.unwrap();
        let seen = seen.await.unwrap();
        assert!(seen[1].starts_with("POST /upload/gmail/v1/users/me/drafts?uploadType=multipart"));
        assert!(seen[2].starts_with("PUT /upload/gmail/v1/users/me/drafts/d1?uploadType=multipart"));

        let (t, seen) = transport(vec![TOKEN, (200, "")]).await;
        t.call(Request { path: "drafts/d1".into(), query: vec![], payload: Payload::Delete }).await.unwrap();
        assert!(seen.await.unwrap()[1].starts_with("DELETE /gmail/v1/users/me/drafts/d1 "));
    }

    #[tokio::test]
    async fn a_rejected_token_is_replaced_once() {
        let (t, seen) = transport(vec![TOKEN, (401, "{}"), (200, r#"{"access_token":"access-2","expires_in":3600}"#), (200, "ok")]).await;
        assert_eq!(t.call(get()).await.unwrap(), b"ok");
        assert!(seen.await.unwrap()[3].contains("access-2"));

        let (t, _seen) = transport(vec![TOKEN, (401, "{}"), TOKEN, (401, "{}")]).await;
        assert!(matches!(t.call(get()).await, Err(Error::SignedOut(_))));
    }

    #[tokio::test]
    async fn an_expired_sign_in_is_reported() {
        let (t, _seen) = transport(vec![(400, r#"{"error":"invalid_grant"}"#)]).await;
        assert!(matches!(t.call(get()).await, Err(Error::SignedOut(_))));
    }

    #[tokio::test]
    async fn waits_and_retries_when_gmail_is_busy() {
        let busy = r#"{"error":{"message":"slow down","errors":[{"reason":"userRateLimitExceeded"}]}}"#;
        let (t, seen) = transport(vec![TOKEN, (403, busy), (503, "{}"), (200, "ok")]).await;
        assert_eq!(t.call(get()).await.unwrap(), b"ok");
        seen.await.unwrap();
        // As Gmail words it when the minute is used up.
        let minute = r#"{"error":{"message":"Quota exceeded for quota metric 'Total Query Cost' and limit 'Units per minute per user'"}}"#;
        let (t, _seen) = transport(vec![TOKEN, (403, minute), (403, minute), (429, "{}"), (429, "{}"), (403, minute), (200, "ok")]).await;
        assert_eq!(t.call(get()).await.unwrap(), b"ok");
        let (t, _seen) = transport(vec![TOKEN, (429, "{}"), (429, "{}"), (429, "{}"), (429, "{}"), (429, "{}"), (429, "{}")]).await;
        assert!(matches!(t.call(get()).await, Err(Error::Invalid(m)) if m.contains("in a minute")));
        let (t, _seen) = transport(vec![TOKEN, (403, r#"{"error":{"message":"not enabled"}}"#)]).await;
        assert_eq!(t.call(get()).await, Err(Error::Api("not enabled".into())));
    }

    #[tokio::test]
    async fn an_unclear_send_is_never_repeated() {
        let send = || Request {
            path: "messages/send".into(),
            query: vec![],
            payload: Payload::Send { metadata: json!({"threadId": "t1"}), raw: b"Subject: x\r\n\r\nhi".to_vec() },
        };
        // The server would answer a second attempt, so a retry would succeed.
        let (t, seen) = transport(vec![TOKEN, (503, "{}"), (200, "{}")]).await;
        assert!(matches!(t.call(send()).await, Err(Error::MaybeSent(_))));
        seen.abort();

        // Status 0 makes the test server hang up without an answer.
        let (t, _seen) = transport(vec![TOKEN, (0, ""), (200, "{}")]).await;
        assert!(matches!(t.call(send()).await, Err(Error::MaybeSent(_))));

        let (t, seen) = transport(vec![TOKEN, (429, "{}"), (200, "{}")]).await;
        t.call(send()).await.unwrap();
        let seen = seen.await.unwrap();
        assert!(seen[2].starts_with("POST /upload/gmail/v1/users/me/messages/send?uploadType=multipart"));
        assert!(seen[2].contains(r#"{"threadId":"t1"}"#) && seen[2].contains("message/rfc822\r\n\r\nSubject: x"));
    }
}
