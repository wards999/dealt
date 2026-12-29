//! Sign-in for a desktop app: the system browser, PKCE, and a one-time listener
//! on this computer that receives the answer.
//! <https://developers.google.com/identity/protocols/oauth2/native-app>
//! <https://learn.microsoft.com/en-us/entra/identity-platform/v2-oauth2-auth-code-flow>

use crate::compose::random_token;
use crate::transport::network;
use crate::{Error, Result};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

/// Read, search, send, label, archive and trash. The narrowest single scope for
/// this version; it cannot delete mail permanently.
pub const SCOPE: &str = "https://www.googleapis.com/auth/gmail.modify";
pub const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";

/// Who the user signs in with.
pub struct Service {
    pub name: &'static str,
    auth_url: &'static str,
    /// The address of this computer that the service accepts with any port.
    host: &'static str,
    scope: &'static str,
    /// The part of `scope` nothing works without, and what the user knows it as.
    needs: (&'static str, &'static str),
    extra: &'static [(&'static str, &'static str)],
}

pub const GOOGLE: Service = Service {
    name: "Google",
    auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
    host: "127.0.0.1",
    scope: SCOPE,
    needs: (SCOPE, "Gmail"),
    extra: &[("access_type", "offline"), ("prompt", "consent")],
};

/// Personal accounts only. Reading, sending and sorting mail, and the names and
/// colors of categories.
pub const MICROSOFT: Service = Service {
    name: "Microsoft",
    auth_url: "https://login.microsoftonline.com/consumers/oauth2/v2.0/authorize",
    host: "localhost",
    scope: "https://graph.microsoft.com/Mail.ReadWrite https://graph.microsoft.com/Mail.Send https://graph.microsoft.com/MailboxSettings.ReadWrite https://graph.microsoft.com/User.Read offline_access",
    needs: ("Mail.ReadWrite", "mail"),
    extra: &[("prompt", "select_account")],
};
pub const MICROSOFT_TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";

/// The user's own registration of this app with the service.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientConfig {
    pub client_id: String,
    pub client_secret: Option<String>,
}

impl ClientConfig {
    /// Microsoft gives desktop apps no secret, only an ID.
    pub fn from_microsoft_id(text: &str) -> Result<Self> {
        let id = text.trim();
        let parts: Vec<usize> = id.split('-').map(|p| if p.bytes().all(|b| b.is_ascii_hexdigit()) { p.len() } else { 0 }).collect();
        if parts != [8, 4, 4, 4, 12] {
            return Err(Error::invalid(
                "That is not an application ID. It looks like 12345678-1234-1234-1234-123456789abc",
            ));
        }
        Ok(ClientConfig { client_id: id.into(), client_secret: None })
    }

    /// Reads the file the Google Cloud console offers for download.
    pub fn from_google_json(text: &str) -> Result<Self> {
        let v: Value = serde_json::from_str(text)
            .map_err(|_| Error::invalid("That is not the client file from Google (it should be a .json file)"))?;
        if v.get("web").is_some() {
            return Err(Error::invalid(
                "That client is for a web application. Create one of the type “Desktop app” instead",
            ));
        }
        let c = &v["installed"];
        let id = c["client_id"].as_str().filter(|id| id.ends_with(".apps.googleusercontent.com"));
        Ok(ClientConfig {
            client_id: id
                .ok_or_else(|| Error::invalid("That file does not hold a Google desktop client"))?
                .into(),
            client_secret: c["client_secret"].as_str().map(String::from),
        })
    }
}

pub struct Tokens {
    pub access_token: String,
    pub expires: Instant,
    pub refresh_token: Option<String>,
    pub scope: String,
}

/// One sign-in attempt.
pub struct SignIn {
    service: &'static Service,
    listener: TcpListener,
    redirect_uri: String,
    state: String,
    verifier: String,
}

impl SignIn {
    pub async fn start(service: &'static Service) -> Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .map_err(|e| Error::invalid(format!("Could not start the sign-in listener: {e}")))?;
        let port = listener
            .local_addr()
            .map_err(|e| Error::invalid(e.to_string()))?
            .port();
        Ok(SignIn {
            service,
            listener,
            redirect_uri: format!("http://{}:{port}", service.host),
            state: random_token(),
            verifier: random_token() + &random_token(),
        })
    }

    /// The page to open in the system browser.
    pub fn url(&self, config: &ClientConfig) -> String {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        let params = [
            ("client_id", config.client_id.as_str()),
            ("redirect_uri", &self.redirect_uri),
            ("response_type", "code"),
            ("scope", self.service.scope),
            ("state", &self.state),
            ("code_challenge", &challenge),
            ("code_challenge_method", "S256"),
        ];
        url::Url::parse_with_params(self.service.auth_url, params.iter().chain(self.service.extra))
        .expect("the address is valid")
        .into()
    }

    /// Waits for the browser to come back with a code.
    async fn code(&self, limit: Duration) -> Result<String> {
        let (tx, mut rx) = mpsc::channel(1);
        let accept = async {
            loop {
                if let Ok((stream, _)) = self.listener.accept().await {
                    // Browsers open spare connections, so never wait on just one.
                    tokio::spawn(answer(stream, self.service.name, self.state.clone(), tx.clone()));
                }
            }
        };
        tokio::select! {
            _ = accept => unreachable!(),
            result = rx.recv() => result.expect("the sender outlives the loop"),
            _ = tokio::time::sleep(limit) => {
                Err(Error::invalid("The sign-in was not finished in time. Please try again."))
            }
        }
    }

    pub async fn finish(self, http: &reqwest::Client, token_url: &str, config: &ClientConfig, limit: Duration) -> Result<Tokens> {
        let code = self.code(limit).await?;
        let mut form = vec![
            ("grant_type", "authorization_code"),
            ("code", &code),
            ("client_id", &config.client_id),
            ("code_verifier", &self.verifier),
            ("redirect_uri", &self.redirect_uri),
        ];
        if let Some(secret) = &config.client_secret {
            form.push(("client_secret", secret));
        }
        let tokens = request_tokens(self.service, http, token_url, &form).await?;
        // Google lets people untick permissions on the consent page.
        // Microsoft names them with or without the address in front.
        let Service { name, needs: (scope, known_as), .. } = self.service;
        let granted = |s: &str| s.rsplit('/').next().is_some_and(|s| Some(s) == scope.rsplit('/').next());
        if !tokens.scope.split_whitespace().any(granted) {
            return Err(Error::invalid(format!(
                "{name} did not grant access to {known_as}. Sign in again and allow the {known_as} permission.",
            )));
        }
        if tokens.refresh_token.is_none() {
            return Err(Error::invalid(format!("{name} did not return a lasting sign-in. Please try again.")));
        }
        Ok(tokens)
    }
}

/// Handles one browser request. Anything without the right `state` is refused
/// and does not end the sign-in.
async fn answer(mut stream: TcpStream, service: &'static str, state: String, tx: mpsc::Sender<Result<String>>) {
    let mut buffer = Vec::new();
    let read = async {
        let mut chunk = [0u8; 2048];
        while !buffer.windows(4).any(|w| w == b"\r\n\r\n") && buffer.len() < 16 * 1024 {
            match stream.read(&mut chunk).await {
                Ok(n) if n > 0 => buffer.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
    };
    let _ = tokio::time::timeout(Duration::from_secs(10), read).await;
    let request = String::from_utf8_lossy(&buffer);
    let target = request
        .strip_prefix("GET ")
        .and_then(|r| r.split_whitespace().next())
        .unwrap_or("");
    let params: HashMap<String, String> = url::Url::parse("http://127.0.0.1")
        .and_then(|base| base.join(target))
        .map(|u| u.query_pairs().into_owned().collect())
        .unwrap_or_default();

    let ours = params.get("state") == Some(&state);
    let result = match (params.get("code"), params.get("error")) {
        _ if !ours => None,
        (Some(code), _) => Some(Ok(code.clone())),
        (_, Some(e)) if e == "access_denied" => Some(Err(Error::invalid("The sign-in was cancelled"))),
        (_, Some(e)) => Some(Err(Error::invalid(format!(
            "{service} refused the sign-in: {}",
            params.get("error_description").unwrap_or(e)
        )))),
        _ => None,
    };
    let (status, text) = match &result {
        Some(Ok(_)) => ("200 OK", "Signed in. You can close this tab and go back to the app."),
        Some(Err(_)) => ("200 OK", "The sign-in did not finish. You can close this tab and go back to the app."),
        None => ("404 Not Found", "Nothing here."),
    };
    let page = format!("<!doctype html><meta charset=utf-8><title>Signing in</title><p style=\"font:18px system-ui;margin:3em\">{text}</p>");
    let _ = stream
        .write_all(
            format!(
                "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
                 Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{page}",
                page.len()
            )
            .as_bytes(),
        )
        .await;
    let _ = stream.shutdown().await;
    if let Some(result) = result {
        let _ = tx.send(result).await;
    }
}

pub async fn refresh(service: &Service, http: &reqwest::Client, token_url: &str, config: &ClientConfig, refresh_token: &str) -> Result<Tokens> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("refresh_token", refresh_token),
        ("client_id", &config.client_id),
    ];
    if let Some(secret) = &config.client_secret {
        form.push(("client_secret", secret));
    }
    request_tokens(service, http, token_url, &form).await
}

async fn request_tokens(service: &Service, http: &reqwest::Client, url: &str, form: &[(&str, &str)]) -> Result<Tokens> {
    #[derive(Deserialize)]
    struct Reply {
        access_token: Option<String>,
        expires_in: Option<u64>,
        refresh_token: Option<String>,
        scope: Option<String>,
        error: Option<String>,
        error_description: Option<String>,
    }
    let response = http
        .post(url)
        .form(form)
        .timeout(Duration::from_secs(30))
        .send()
        .await
        .map_err(network)?;
    let status = response.status();
    let body = response.bytes().await.map_err(network)?;
    let Ok(reply) = serde_json::from_slice::<Reply>(&body) else {
        return Err(Error::Network(format!("{}'s sign-in service answered {status}", service.name)));
    };
    match (reply.access_token, reply.error.as_deref()) {
        (Some(access_token), None) => Ok(Tokens {
            access_token,
            expires: Instant::now() + Duration::from_secs(reply.expires_in.unwrap_or(3600)),
            refresh_token: reply.refresh_token,
            scope: reply.scope.unwrap_or_default(),
        }),
        (_, Some("invalid_grant")) => Err(Error::SignedOut(format!(
            "Your {} sign-in has expired or was withdrawn. Please sign in again.",
            service.name
        ))),
        (_, Some("invalid_client" | "unauthorized_client" | "deleted_client")) => Err(Error::SignedOut(format!(
            "{} does not accept this app's registration any more. Set it up again and sign in.",
            service.name
        ))),
        (_, error) => Err(Error::Api(
            reply.error_description.or(error.map(String::from)).unwrap_or_else(|| status.to_string()),
        )),
    }
}

/// Ends the app's access at Google's side.
pub async fn revoke(http: &reqwest::Client, refresh_token: &str) -> Result<()> {
    http.post(REVOKE_URL)
        .form(&[("token", refresh_token)])
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map(|_| ())
        .map_err(network)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn config() -> ClientConfig {
        ClientConfig { client_id: "id".into(), client_secret: Some("secret".into()) }
    }

    /// A tiny web server that gives fixed answers, one per connection, and
    /// returns the requests it saw. Status 0 hangs up without answering.
    pub async fn serve(replies: Vec<(u16, &'static str)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut seen = Vec::new();
            for (status, body) in replies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut data = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let length = text.to_lowercase().lines().find_map(|l| l.strip_prefix("content-length: ")?.parse::<usize>().ok());
                        if data.len() >= end + 4 + length.unwrap_or(0) {
                            break;
                        }
                    }
                    let n = stream.read(&mut chunk).await.unwrap();
                    data.extend_from_slice(&chunk[..n]);
                }
                seen.push(String::from_utf8_lossy(&data).into_owned());
                if status != 0 {
                    let reply = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    stream.write_all(reply.as_bytes()).await.unwrap();
                }
            }
            seen
        });
        (url, task)
    }

    fn param(url: &str, name: &str) -> String {
        url::Url::parse(url).unwrap().query_pairs().find(|(k, _)| k == name).unwrap().1.into_owned()
    }

    #[test]
    fn reads_the_client_file() {
        let ok = r#"{"installed":{"client_id":"1.apps.googleusercontent.com","client_secret":"s"}}"#;
        assert_eq!(ClientConfig::from_google_json(ok).unwrap().client_secret.as_deref(), Some("s"));
        for bad in ["", "{}", r#"{"web":{"client_id":"1.apps.googleusercontent.com"}}"#, r#"{"installed":{"client_id":"x"}}"#] {
            assert!(ClientConfig::from_google_json(bad).is_err());
        }
    }

    #[tokio::test]
    async fn signs_in_through_the_loopback_page() {
        let reply = r#"{"access_token":"a","expires_in":3599,"refresh_token":"r","scope":"https://www.googleapis.com/auth/gmail.modify"}"#;
        let (token_url, seen) = serve(vec![(200, reply)]).await;
        let sign_in = SignIn::start(&GOOGLE).await.unwrap();
        let page = sign_in.url(&config());
        let (redirect, state) = (param(&page, "redirect_uri"), param(&page, "state"));
        let challenge = param(&page, "code_challenge");
        let http = reqwest::Client::new();

        let browser = async {
            // A silent connection, a stray request and a forged answer first.
            let _idle = TcpStream::connect(redirect.trim_start_matches("http://")).await.unwrap();
            assert_eq!(http.get(format!("{redirect}/favicon.ico")).send().await.unwrap().status(), 404);
            assert_eq!(http.get(format!("{redirect}/?code=forged&state=wrong")).send().await.unwrap().status(), 404);
            let page = http.get(format!("{redirect}/?state={state}&code=4%2Freal")).send().await.unwrap();
            assert!(page.text().await.unwrap().contains("Signed in"));
        };
        let config = config();
        let (tokens, _) = tokio::join!(sign_in.finish(&http, &token_url, &config, Duration::from_secs(5)), browser);
        assert_eq!(tokens.unwrap().refresh_token.as_deref(), Some("r"));

        let request = seen.await.unwrap().remove(0);
        assert!(request.contains("code=4%2Freal") && !request.contains("forged"));
        let verifier = request.split("code_verifier=").nth(1).unwrap().split('&').next().unwrap().to_string();
        assert!((43..=128).contains(&verifier.len()));
        assert_eq!(URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())), challenge);
    }

    #[tokio::test]
    async fn a_refusal_or_missing_permission_is_an_error() {
        let http = reqwest::Client::new();
        let sign_in = SignIn::start(&GOOGLE).await.unwrap();
        let page = sign_in.url(&config());
        let back = format!("{}/?state={}&error=access_denied", param(&page, "redirect_uri"), param(&page, "state"));
        let config = config();
        let (result, _) = tokio::join!(sign_in.finish(&http, "http://127.0.0.1:1", &config, Duration::from_secs(5)), http.get(back).send());
        assert!(result.is_err());

        let (token_url, _seen) = serve(vec![(200, r#"{"access_token":"a","refresh_token":"r","scope":"openid"}"#)]).await;
        let sign_in = SignIn::start(&GOOGLE).await.unwrap();
        let page = sign_in.url(&config);
        let back = format!("{}/?state={}&code=1", param(&page, "redirect_uri"), param(&page, "state"));
        let (result, _) = tokio::join!(sign_in.finish(&http, &token_url, &config, Duration::from_secs(5)), http.get(back).send());
        assert!(matches!(result, Err(Error::Invalid(m)) if m.contains("allow the Gmail permission")));
    }

    #[tokio::test]
    async fn signs_in_with_microsoft_without_a_secret() {
        let config = ClientConfig::from_microsoft_id(" 0a1b2c3d-1111-2222-3333-0123456789ab\n").unwrap();
        for bad in ["", "x", "0a1b2c3d-1111-2222-3333", "0a1b2c3d-1111-2222-3333-0123456789zz"] {
            assert!(ClientConfig::from_microsoft_id(bad).is_err());
        }
        let http = reqwest::Client::new();
        for scope in ["Mail.ReadWrite", "https://graph.microsoft.com/Mail.ReadWrite"] {
            let reply: &str = format!(r#"{{"access_token":"a","refresh_token":"r","scope":"openid {scope}"}}"#).leak();
            let (token_url, seen) = serve(vec![(200, reply)]).await;
            let sign_in = SignIn::start(&MICROSOFT).await.unwrap();
            let page = sign_in.url(&config);
            assert!(page.starts_with("https://login.microsoftonline.com/consumers/"));
            let redirect = param(&page, "redirect_uri");
            assert!(redirect.starts_with("http://localhost:"), "only this name may have any port");
            let back = format!("{redirect}/?state={}&code=1", param(&page, "state"));
            let (tokens, _) = tokio::join!(sign_in.finish(&http, &token_url, &config, Duration::from_secs(5)), http.get(back).send());
            assert_eq!(tokens.unwrap().refresh_token.as_deref(), Some("r"));
            assert!(!seen.await.unwrap()[0].contains("client_secret"));
        }
        let sign_in = SignIn::start(&MICROSOFT).await.unwrap();
        let page = sign_in.url(&config);
        let back = format!("{}/?state={}&error=invalid_request&error_description=Not+set+up", param(&page, "redirect_uri"), param(&page, "state"));
        let (result, _) = tokio::join!(sign_in.finish(&http, "http://127.0.0.1:1", &config, Duration::from_secs(5)), http.get(back).send());
        assert!(matches!(result, Err(Error::Invalid(m)) if m == "Microsoft refused the sign-in: Not set up"));
    }

    #[tokio::test]
    async fn gives_up_after_the_limit() {
        let sign_in = SignIn::start(&GOOGLE).await.unwrap();
        let result = sign_in.finish(&reqwest::Client::new(), "http://127.0.0.1:1", &config(), Duration::from_millis(20)).await;
        assert!(result.is_err());
    }
}
