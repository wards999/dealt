//! Everything the interface can ask for.

use crate::state::App;
use crate::{keychain, IMAGE_BASE};
use futures::stream::{self, StreamExt};
use mailcore::address::Address;
use mailcore::auth::{self, ClientConfig, SignIn};
use mailcore::client::{Action, Client, Label, LabelColor, Page, View};
use mailcore::compose::{Draft, File, Mode, Template, MAX_ATTACHMENTS};
use mailcore::message::Thread;
use mailcore::mock::MockTransport;
use mailcore::transport::{http_client, Endpoints, GmailTransport};
use mailcore::{files::safe_name, html, Error, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// How long a sent message can be called back.
const UNDO_SECONDS: u64 = 8;
const SIGN_IN_LIMIT: Duration = Duration::from_secs(600);

type Shared<'a> = State<'a, Arc<App>>;

#[derive(Serialize)]
pub struct Account {
    email: String,
    send_as: Vec<Address>,
    sample: bool,
}

#[derive(Serialize)]
pub struct Status {
    account: Option<Account>,
    has_client: bool,
    /// There is a saved sign-in, which may just have been out of reach.
    has_sign_in: bool,
}

fn account(app: &App) -> Option<Account> {
    let client = app.client().ok()?;
    Some(Account {
        email: client.me.email.clone(),
        send_as: client.me.send_as.clone(),
        sample: app.sample.load(Ordering::SeqCst),
    })
}

/// Forgets a sign-in that Google no longer accepts.
fn check<T>(app: &App, result: Result<T>) -> Result<T> {
    if let Err(Error::SignedOut(_)) = &result {
        app.set_client(None, false);
    }
    result
}

async fn open_mailbox(app: &App, config: ClientConfig, refresh: String, access: Option<(String, Instant)>) -> Result<()> {
    let transport = GmailTransport::new(config, refresh, access, Endpoints::default())?;
    app.set_client(Some(Client::connect(Box::new(transport)).await?), false);
    Ok(())
}

async fn open_sample_mailbox(app: &App) -> Result<()> {
    app.set_client(Some(Client::connect(Box::new(MockTransport::new())).await?), true);
    Ok(())
}

/// Called when the page loads: uses the saved sign-in if there is one.
#[tauri::command]
pub async fn start(app: Shared<'_>) -> Result<Status> {
    if app.client().is_err() {
        if std::env::args().any(|a| a == "--sample") {
            open_sample_mailbox(&app).await?;
        } else if let (Some(config), Some(refresh)) = (keychain::client()?, keychain::refresh_token()?) {
            open_mailbox(&app, config, refresh, None).await?;
        }
    }
    status(app).await
}

#[tauri::command]
pub async fn status(app: Shared<'_>) -> Result<Status> {
    Ok(Status {
        account: account(&app),
        has_client: keychain::client()?.is_some(),
        has_sign_in: keychain::refresh_token()?.is_some(),
    })
}

#[tauri::command]
pub async fn open_sample(app: Shared<'_>) -> Result<Status> {
    open_sample_mailbox(&app).await?;
    status(app).await
}

#[tauri::command]
pub async fn choose_client_file(window: WebviewWindow) -> Result<bool> {
    let picked = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("Choose the client file from Google")
        .add_filter("Google client file", &["json"])
        .blocking_pick_file();
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(false);
    };
    let size = std::fs::metadata(&path).map_or(0, |m| m.len());
    if size > 100_000 {
        return Err(Error::invalid("That is not the client file from Google"));
    }
    let text = std::fs::read_to_string(&path).map_err(|e| Error::invalid(format!("Could not read the file: {e}")))?;
    keychain::save_client(&ClientConfig::from_google_json(&text)?)?;
    Ok(true)
}

#[tauri::command]
pub async fn sign_in(app: Shared<'_>, window: WebviewWindow) -> Result<Status> {
    let config = keychain::client()?.ok_or_else(|| Error::invalid("Choose the client file from Google first"))?;
    let http = http_client()?;
    let attempt = SignIn::start().await?;
    open::that_detached(attempt.url(&config)).map_err(|e| Error::invalid(format!("Could not open the browser: {e}")))?;
    let tokens = tokio::select! {
        tokens = attempt.finish(&http, auth::TOKEN_URL, &config, SIGN_IN_LIMIT) => tokens?,
        _ = app.stop_sign_in.notified() => return Err(Error::invalid("The sign-in was cancelled")),
    };
    let refresh = tokens.refresh_token.expect("finish checks this");
    open_mailbox(&app, config, refresh.clone(), Some((tokens.access_token, tokens.expires))).await?;
    keychain::save_refresh_token(&refresh)?;
    let _ = window.set_focus();
    status(app).await
}

#[tauri::command]
pub async fn cancel_sign_in(app: Shared<'_>) -> Result<()> {
    app.stop_sign_in.notify_waiters();
    Ok(())
}

/// Returns a warning when Google could not be told.
#[tauri::command]
pub async fn sign_out(app: Shared<'_>) -> Result<Option<String>> {
    if !app.outbox.is_idle() {
        return Err(Error::invalid("A message is still being sent. Try again in a few seconds."));
    }
    let mut warning = None;
    if !app.sample.load(Ordering::SeqCst) {
        if let Some(token) = keychain::refresh_token()? {
            if auth::revoke(&http_client()?, &token).await.is_err() {
                warning = Some(
                    "Signed out here, but Google could not be told. You can remove the app’s access at myaccount.google.com/connections.".into(),
                );
            }
            keychain::forget_refresh_token()?;
        }
    }
    app.set_client(None, false);
    Ok(warning)
}

#[tauri::command]
pub async fn list(app: Shared<'_>, view: View, search: String, page: Option<String>) -> Result<Page> {
    check(&app, app.client()?.list(view, &search, page).await)
}

#[tauri::command]
pub async fn labels(app: Shared<'_>) -> Result<Vec<Label>> {
    check(&app, app.client()?.labels().await)
}

#[tauri::command]
pub async fn set_label_color(app: Shared<'_>, id: String, color: Option<LabelColor>) -> Result<Label> {
    check(&app, app.client()?.set_label_color(&id, color).await)
}

#[tauri::command]
pub async fn unread_count(app: Shared<'_>) -> Result<u64> {
    check(&app, app.client()?.unread_count().await)
}

#[tauri::command]
pub async fn open_thread(app: Shared<'_>, id: String, in_trash: bool) -> Result<Thread> {
    check(&app, app.client()?.thread(&id, in_trash).await)
}

#[derive(Serialize)]
pub struct Body {
    document: String,
    blocked_images: usize,
}

fn render(app: &Arc<App>, client: &Arc<Client>, m: Arc<mailcore::message::Message>, raw: &str, allow: bool) -> Body {
    let (app, client) = (app.clone(), client.clone());
    let page = html::render(raw, IMAGE_BASE, allow, move |image| app.register(&client, &m, image));
    Body { document: page.document, blocked_images: page.blocked_images }
}

#[tauri::command]
pub async fn message_body(app: Shared<'_>, id: String, allow_images: bool) -> Result<Body> {
    let client = app.client()?;
    let (m, raw) = check(&app, client.body(&id).await)?;
    Ok(render(&app, &client, m, &raw, allow_images))
}

#[tauri::command]
pub async fn quoted_body(app: Shared<'_>, id: String, mode: Mode) -> Result<Body> {
    let client = app.client()?;
    let (m, raw) = check(&app, client.quoted(mode, &id).await)?;
    Ok(render(&app, &client, m, &raw, false))
}

#[derive(Deserialize)]
pub struct Target {
    id: String,
    last_message_id: String,
}

/// Applies an action to conversations and returns the IDs that failed, so the
/// interface can put exactly those back.
#[derive(Serialize)]
pub struct ActionResult {
    failed: Vec<String>,
    error: Option<Error>,
}

#[tauri::command]
pub async fn act(app: Shared<'_>, action: Action, targets: Vec<Target>) -> Result<ActionResult> {
    let client = app.client()?;
    let calls: Vec<_> = targets
        .into_iter()
        .map(|t| {
            let (client, action) = (client.clone(), action.clone());
            async move {
                let result = client.act(&action, &t.id, &t.last_message_id).await;
                (t.id, result)
            }
        })
        .collect();
    let results: Vec<(String, Result<()>)> = stream::iter(calls)
        .buffer_unordered(6)
        .collect()
        .await;
    let mut out = ActionResult { failed: Vec::new(), error: None };
    for (id, result) in results {
        if let Err(e) = check(&app, result) {
            out.failed.push(id);
            out.error = Some(e);
        }
    }
    Ok(out)
}

#[tauri::command]
pub async fn save_attachment(app: Shared<'_>, window: WebviewWindow, message_id: String, part_id: String) -> Result<Option<String>> {
    let client = app.client()?;
    let m = check(&app, client.message(&message_id).await)?;
    let name = m.attachments.iter().find(|a| a.part_id == part_id).map(|a| safe_name(&a.filename));
    let name = name.ok_or_else(|| Error::invalid("That attachment is no longer there"))?;
    let picked = window.dialog().file().set_parent(&window).set_file_name(&name).blocking_save_file();
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let (_, data) = check(&app, client.attachment(&message_id, &part_id).await)?;
    std::fs::write(&path, data).map_err(|e| Error::invalid(format!("Could not save the file: {e}")))?;
    mark_as_downloaded(&path);
    Ok(path.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// Makes Windows warn before opening a program or macro that came by mail.
#[cfg(windows)]
fn mark_as_downloaded(path: &Path) {
    let mut stream = path.as_os_str().to_owned();
    stream.push(":Zone.Identifier");
    // Fails on drives without this feature, where there is nothing to mark.
    let _ = std::fs::write(stream, "[ZoneTransfer]\r\nZoneId=3\r\n");
}

// LATER(macOS): set com.apple.quarantine, once it can be tested on a Mac.
#[cfg(not(windows))]
fn mark_as_downloaded(_path: &Path) {}

#[derive(Serialize)]
pub struct Attached {
    id: u64,
    name: String,
    size: usize,
}

/// The interface never handles paths: it gets a number for each picked file.
#[tauri::command]
pub async fn attach_files(app: Shared<'_>, window: WebviewWindow) -> Result<Vec<Attached>> {
    let picked = window.dialog().file().set_parent(&window).blocking_pick_files().unwrap_or_default();
    let mut out = Vec::new();
    for path in picked.into_iter().filter_map(|p| p.into_path().ok()) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let failed = |e: std::io::Error| Error::invalid(format!("Could not read “{name}”: {e}"));
        if std::fs::metadata(&path).map_err(failed)?.len() > MAX_ATTACHMENTS as u64 {
            return Err(Error::invalid(format!("“{name}” is over Gmail's limit of 25 MB")));
        }
        let data = std::fs::read(&path).map_err(failed)?;
        let mime = mime_guess::from_path(&path).first_or_octet_stream().to_string();
        let size = data.len();
        let id = app.add_file(File { name: name.clone(), mime, data });
        out.push(Attached { id, name, size });
    }
    Ok(out)
}

#[tauri::command]
pub async fn drop_files(app: Shared<'_>, ids: Vec<u64>) -> Result<()> {
    app.drop_files(&ids);
    Ok(())
}

#[tauri::command]
pub async fn template(app: Shared<'_>, mode: Mode, source_id: Option<String>) -> Result<Template> {
    check(&app, app.client()?.template(mode, source_id.as_deref()).await)
}

#[tauri::command]
pub async fn set_writing(app: Shared<'_>, writing: bool) -> Result<()> {
    app.writing.store(writing, Ordering::SeqCst);
    Ok(())
}

#[derive(Serialize)]
pub struct Held {
    id: u64,
    seconds: u64,
}

#[derive(Clone, Serialize)]
struct SendResult {
    id: u64,
    error: Option<Error>,
}

/// Holds the message for a few seconds, then sends it. The outcome arrives as a
/// `send-result` event.
#[tauri::command]
pub async fn send(app: Shared<'_>, handle: AppHandle, draft: Draft, files: Vec<u64>) -> Result<Held> {
    let client = app.client()?;
    let message = check(&app, client.prepare(&draft, app.files(&files)?).await)?;
    let id = app.outbox.hold(message);
    let app = app.inner().clone();
    tauri::async_runtime::spawn(async move {
        let mut closing = app.closing.subscribe();
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(UNDO_SECONDS)) => {}
            _ = closing.wait_for(|c| *c) => {}
        }
        let Some(message) = app.outbox.take(id) else { return };
        let error = check(&app, client.send(message).await).err();
        app.outbox.sent();
        let failed = error.is_some();
        let _ = handle.emit("send-result", SendResult { id, error });
        crate::after_send(&handle, &app, failed);
    });
    Ok(Held { id, seconds: UNDO_SECONDS })
}

#[tauri::command]
pub async fn undo_send(app: Shared<'_>, id: u64) -> Result<bool> {
    Ok(app.outbox.undo(id))
}

/// Column widths, the only thing the app keeps in a file.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    side: Option<u32>,
    list: Option<u32>,
}

fn layout_file(handle: &AppHandle) -> Result<PathBuf> {
    let folder = handle.path().app_config_dir().map_err(|e| Error::invalid(e.to_string()))?;
    Ok(folder.join("layout.json"))
}

/// A missing or damaged file means the standard widths.
#[tauri::command]
pub async fn load_layout(handle: AppHandle) -> Result<Layout> {
    let text = std::fs::read_to_string(layout_file(&handle)?).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

#[tauri::command]
pub async fn save_layout(handle: AppHandle, layout: Layout) -> Result<()> {
    let file = layout_file(&handle)?;
    let failed = |e: std::io::Error| Error::invalid(format!("Could not save the layout: {e}"));
    std::fs::create_dir_all(file.parent().expect("the file is in a folder")).map_err(failed)?;
    std::fs::write(file, serde_json::json!(layout).to_string()).map_err(failed)
}
