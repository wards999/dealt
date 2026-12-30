//! Everything the interface can ask for.

use crate::keychain::Saved;
use crate::state::{App, Closed, Mailbox, Previewed};
use crate::{keychain, IMAGE_BASE};
use futures::stream::{self, StreamExt};
use mailcore::address::Address;
use mailcore::auth::{self, ClientConfig, SignIn};
use mailcore::client::{Action, Client, Counts, Label, LabelColor, LabelKind, Page, Peek, View};
use mailcore::client::SavedDraft;
use mailcore::compose::{Draft, File, Mode, Stage, Template, MAX_ATTACHMENTS};
use mailcore::message::Thread;
use mailcore::mock::MockTransport;
use mailcore::transport::{http_client, Endpoints, GmailTransport};
use mailcore::triage::{Choices, Home, Place};
use mailcore::outlook::{GraphTransport, SHARED_ID};
use mailcore::{files, files::safe_name, html, update, Error, Result};
use mailcore::html::ImageRef;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

/// How long a sent message can be called back.
const UNDO_SECONDS: u64 = 8;
const SIGN_IN_LIMIT: Duration = Duration::from_secs(600);

type Shared<'a> = State<'a, Arc<App>>;

#[derive(Serialize)]
pub struct Account {
    /// Gmail or Outlook.
    service: &'static str,
    email: String,
    send_as: Vec<Address>,
    signatures: HashMap<String, String>,
    sample: bool,
    /// The service no longer accepts the sign-in.
    ended: bool,
}

#[derive(Serialize)]
pub struct Status {
    accounts: Vec<Account>,
    has_client: bool,
    /// There is a saved sign-in, which may just have been out of reach.
    has_sign_in: bool,
    /// Saved mailboxes that could not be opened.
    closed: Vec<Closed>,
    /// The address that opens first.
    first: Option<String>,
    /// The application ID for Outlook: the user's own or the one in the app.
    outlook_id: Option<String>,
}

fn accounts(app: &App) -> Vec<Account> {
    let sample = app.sample.load(Ordering::SeqCst);
    app.mailboxes()
        .into_iter()
        .map(|Mailbox { service, client, ended }| Account {
            service,
            email: client.me.email.clone(),
            send_as: client.me.send_as.clone(),
            signatures: client.me.signatures.clone(),
            sample,
            ended,
        })
        .collect()
}

async fn connect(service: &'static str, transport: impl mailcore::transport::Transport + 'static) -> Result<Mailbox> {
    Ok(Mailbox { service, client: Arc::new(Client::connect(Box::new(transport)).await?), ended: false })
}

/// Notes when the service no longer accepts a mailbox's sign-in.
fn check<T>(app: &App, mailbox: usize, result: Result<T>) -> Result<T> {
    if let Err(Error::SignedOut(_)) = &result {
        app.end_mailbox(mailbox);
    }
    result
}

async fn open_gmail(saved: &Saved, access: Option<(String, Instant)>) -> Result<Mailbox> {
    let transport = GmailTransport::new(saved.client.clone(), saved.refresh_token.clone(), access, Endpoints::default())?;
    connect("Gmail", transport).await
}

/// Also keeps the newest sign-in in `saved`, as Microsoft replaces it all the time.
async fn open_outlook(saved: &Arc<Mutex<Saved>>, access: Option<(String, Instant)>) -> Result<Mailbox> {
    let now = saved.lock().unwrap().clone();
    let (newest, old) = (saved.clone(), now.clone());
    // By its first sign-in: only what belongs to this one is replaced, and
    // nothing comes back after signing out.
    let last = Mutex::new(old.refresh_token);
    let renewed = move |token: &str| {
        let mut newest = newest.lock().unwrap();
        newest.refresh_token = token.into();
        let mut last = last.lock().unwrap();
        // If it cannot be saved, the one before it still works for a while.
        let _ = keychain::renew(&last, &newest);
        *last = token.into();
    };
    connect("Outlook", GraphTransport::new(now.client, now.refresh_token, access, Box::new(renewed))?).await
}

async fn open_with(saved: Saved) -> Result<Mailbox> {
    if saved.outlook { open_outlook(&Arc::new(Mutex::new(saved)), None).await } else { open_gmail(&saved, None).await }
}

const fn service(outlook: bool) -> &'static str {
    if outlook { "Outlook" } else { "Gmail" }
}

async fn open_saved(email: &str) -> Result<Mailbox> {
    open_with(keychain::account(email)?.ok_or_else(|| Error::SignedOut("Please sign in again.".into()))?).await
}

/// Opens every mailbox with a saved sign-in, apart from one that is `open`
/// already. One that fails does not keep the others closed.
async fn open_all(app: &App, open: Option<Mailbox>) -> Result<()> {
    let is_open = |email: &str| open.as_ref().is_some_and(|m| m.client.me.email.eq_ignore_ascii_case(email));
    let list = keychain::accounts()?;
    let results = futures::future::join_all(list.iter().map(|email| async {
        if is_open(email) { None } else { Some(open_saved(email).await) }
    }))
    .await;
    let (mut mailboxes, mut closed, mut open) = (Vec::new(), Vec::new(), open);
    for (email, result) in list.into_iter().zip(results) {
        match result {
            None => mailboxes.extend(open.take()),
            Some(Ok(m)) => mailboxes.push(m),
            Some(Err(error)) => closed.push(Closed { service: service(keychain::account(&email)?.is_some_and(|s| s.outlook)), email, error }),
        }
    }
    let none = if mailboxes.is_empty() { closed.first().map(|c| c.error.clone()) } else { None };
    if none.is_none() {
        app.set_mailboxes(mailboxes, false);
    }
    *app.closed.lock().unwrap() = closed;
    none.map_or(Ok(()), Err)
}

/// Earlier versions kept a single sign-in without its address.
async fn adopt_old_sign_in() -> Result<()> {
    if let Some(saved) = keychain::old_sign_in()? {
        let opened = open_gmail(&saved, None).await;
        if let Err(Error::SignedOut(_)) = &opened {
            keychain::forget_old_sign_in()?;
        }
        let email = opened?.client.me.email.clone();
        keychain::save_account(&email, &saved)?;
        keychain::forget_old_sign_in()?;
    }
    Ok(())
}

async fn open_sample_mailbox(app: &App) -> Result<()> {
    let gmail = connect("Gmail", MockTransport::new()).await?;
    let outlook = connect("Outlook", MockTransport::outlook()).await?;
    app.set_mailboxes(vec![gmail, outlook], true);
    Ok(())
}

/// Called when the page loads: uses the saved sign-in if there is one.
#[tauri::command]
pub async fn start(app: Shared<'_>) -> Result<Status> {
    if app.mailboxes().is_empty() {
        if std::env::args().any(|a| a == "--sample") {
            open_sample_mailbox(&app).await?;
        } else {
            keychain::move_from_old_name()?;
            let adopted = adopt_old_sign_in().await;
            open_all(&app, None).await?;
            if app.mailboxes().is_empty() {
                adopted?;
            }
        }
    }
    status(app).await
}

#[tauri::command]
pub async fn status(app: Shared<'_>) -> Result<Status> {
    let saved = keychain::accounts()?;
    let accounts = accounts(&app);
    let first = if app.sample.load(Ordering::SeqCst) {
        app.sample_first.lock().unwrap().clone().or(accounts.first().map(|a| a.email.clone()))
    } else {
        saved.first().cloned()
    };
    Ok(Status {
        accounts,
        has_client: keychain::client()?.is_some(),
        has_sign_in: !saved.is_empty() || keychain::old_sign_in()?.is_some(),
        closed: app.closed.lock().unwrap().clone(),
        first,
        outlook_id: outlook_id()?,
    })
}

fn outlook_id() -> Result<Option<String>> {
    Ok(keychain::outlook_id()?.or(SHARED_ID.map(String::from)))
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

/// Adds a mailbox, or signs in again to one that is there. The user does it in
/// the browser. `id` is an application ID for Outlook that was just made; it is
/// kept once it works.
#[tauri::command]
pub async fn sign_in(app: Shared<'_>, window: WebviewWindow, email: Option<String>, outlook: Option<bool>, id: Option<String>) -> Result<Status> {
    // Signing in again needs the client that mailbox was added with.
    let own = email.as_deref().map(keychain::account).transpose()?.flatten();
    let outlook = own.as_ref().map_or(outlook == Some(true), |s| s.outlook);
    let client = match own {
        Some(s) => s.client,
        None if outlook => {
            let id = id.clone().map_or_else(outlook_id, |id| Ok(Some(id)))?;
            ClientConfig::from_microsoft_id(&id.ok_or_else(|| Error::invalid("Outlook needs an application ID first"))?)?
        }
        None => keychain::client()?.ok_or_else(|| Error::invalid("Choose the client file from Google first"))?,
    };
    let (service, token_url) = if outlook { (&auth::MICROSOFT, auth::MICROSOFT_TOKEN_URL) } else { (&auth::GOOGLE, auth::TOKEN_URL) };
    let http = http_client()?;
    let attempt = SignIn::start(service).await?;
    open::that_detached(attempt.url(&client)).map_err(|e| Error::invalid(format!("Could not open the browser: {e}")))?;
    let tokens = tokio::select! {
        tokens = attempt.finish(&http, token_url, &client, SIGN_IN_LIMIT) => tokens?,
        _ = app.stop_sign_in.notified() => return Err(Error::invalid("The sign-in was cancelled")),
    };
    let saved = Arc::new(Mutex::new(Saved { outlook, client, refresh_token: tokens.refresh_token.expect("finish checks this") }));
    let access = Some((tokens.access_token, tokens.expires));
    let mailbox = if outlook {
        open_outlook(&saved, access).await?
    } else {
        let saved = saved.lock().unwrap().clone();
        open_gmail(&saved, access).await?
    };
    let address = &mailbox.client.me.email;
    // A Microsoft account can go by a Gmail address, and mailboxes are kept by address.
    if keychain::account(address)?.is_some_and(|s| s.outlook != outlook) {
        return Err(Error::invalid(format!("{address} is already here with {}. The app can have each address only once.", self::service(!outlook))));
    }
    keychain::save_account(address, &saved.lock().unwrap())?;
    if let (true, Some(id)) = (outlook, id) {
        keychain::save_outlook_id(&id)?;
    }
    if app.sample.load(Ordering::SeqCst) || app.mailboxes().iter().all(|m| m.ended) {
        open_all(&app, Some(mailbox)).await?;
    } else {
        app.add_mailbox(mailbox);
    }
    let _ = window.set_focus();
    status(app).await
}

#[tauri::command]
pub async fn cancel_sign_in(app: Shared<'_>) -> Result<()> {
    app.stop_sign_in.notify_waiters();
    Ok(())
}

/// Tries again to open a mailbox that has a saved sign-in.
#[tauri::command]
pub async fn reopen(app: Shared<'_>, email: String) -> Result<Status> {
    app.add_mailbox(open_saved(&email).await?);
    status(app).await
}

/// Which mailbox is shown when the app starts.
#[tauri::command]
pub async fn open_first(app: Shared<'_>, email: String) -> Result<Status> {
    if app.sample.load(Ordering::SeqCst) {
        *app.sample_first.lock().unwrap() = Some(email);
    } else {
        keychain::put_first(&email)?;
    }
    status(app).await
}

/// Signs out of one mailbox; without an address, leaves the sample mailboxes.
/// Returns what the user should know about the app's access, if anything.
#[tauri::command]
pub async fn sign_out(app: Shared<'_>, email: Option<String>) -> Result<Option<String>> {
    if !app.outbox.is_idle() {
        return Err(Error::invalid("A message is still being sent. Try again in a few seconds."));
    }
    let sample = app.sample.load(Ordering::SeqCst);
    let Some(email) = email else {
        if sample {
            app.set_mailboxes(Vec::new(), false);
        }
        return Ok(None);
    };
    let mut warning = None;
    if !sample {
        if let Some(saved) = keychain::account(&email)? {
            if saved.outlook {
                warning = Some("Signed out here. Microsoft still lists the app’s access. You can remove it at account.live.com/consent/Manage.".into());
            } else if auth::revoke(&http_client()?, &saved.refresh_token).await.is_err() {
                warning = Some(
                    "Signed out here, but Google could not be told. You can remove the app’s access at myaccount.google.com/connections.".into(),
                );
            }
        }
        keychain::forget_account(&email)?;
    }
    app.remove_mailbox(&email);
    if app.mailboxes().is_empty() {
        app.set_mailboxes(Vec::new(), false);
    }
    Ok(warning)
}

/// Opens one of the pages the app speaks of. Only these, by name.
#[tauri::command]
pub fn open_page(page: String) -> Result<()> {
    let url = match page.as_str() {
        "azure" => "https://azure.microsoft.com/free",
        "entra" => "https://entra.microsoft.com",
        "release" => "https://github.com/wards999/dealt/releases/latest",
        _ => return Err(Error::invalid("There is no such page")),
    };
    open::that_detached(url).map_err(|e| Error::invalid(format!("Could not open the browser. The address is {url} ({e})")))
}

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[tauri::command]
pub fn version() -> &'static str {
    VERSION
}

/// The newer version there is, if any.
#[tauri::command]
pub async fn check_update(app: Shared<'_>) -> Result<Option<String>> {
    let found = update::check(VERSION).await?;
    let version = found.as_ref().map(|u| u.version.clone());
    *app.update.lock().unwrap() = found;
    Ok(version)
}

/// Installs what `check_update` found and starts it. False if a message keeps
/// the app open: the new version then starts the next time.
#[tauri::command]
pub async fn install_update(app: Shared<'_>, handle: AppHandle) -> Result<bool> {
    let found = app.update.lock().unwrap().take().ok_or_else(|| Error::invalid("Check for updates first"))?;
    let data = update::download(&found).await?;
    let done = tauri::async_runtime::spawn_blocking(move || crate::update::install(&data)).await;
    done.map_err(|e| Error::invalid(e.to_string()))??;
    let restart = crate::may_close(&handle);
    if restart {
        app.restart.store(true, Ordering::SeqCst);
        crate::finish(&handle);
    }
    Ok(restart)
}

#[tauri::command]
pub async fn list(app: Shared<'_>, mailbox: usize, view: View, search: String, page: Option<String>) -> Result<Page> {
    check(&app, mailbox, app.client(mailbox)?.list(view, &search, page).await)
}

#[tauri::command]
pub async fn peek(app: Shared<'_>, mailbox: usize, search: String, show: usize) -> Result<Peek> {
    check(&app, mailbox, app.client(mailbox)?.peek(&search, show).await)
}

#[tauri::command]
pub async fn inbox_ids(app: Shared<'_>, mailbox: usize) -> Result<Option<Vec<String>>> {
    check(&app, mailbox, app.client(mailbox)?.inbox_ids().await)
}

/// Runs `work` on what the user sorted by hand, reading the file if needed.
/// The sample mailbox starts afresh every time.
fn with_choices<T>(app: &App, handle: &AppHandle, work: impl FnOnce(&mut Choices) -> Result<T>) -> Result<T> {
    let file = config_file(handle, "sorting.json")?;
    let mut choices = app.choices.lock().unwrap();
    let choices = choices.get_or_insert_with(|| {
        let text = if app.sample.load(Ordering::SeqCst) { String::new() } else { std::fs::read_to_string(&file).unwrap_or_default() };
        serde_json::from_str(&text).unwrap_or_default()
    });
    work(choices)
}

fn change_choices<T>(app: &App, handle: &AppHandle, change: impl FnOnce(&mut Choices) -> T) -> Result<T> {
    if app.mailboxes().is_empty() {
        return Err(Error::SignedOut("Please sign in.".into()));
    }
    with_choices(app, handle, |choices| {
        let mut new = choices.clone();
        let before = change(&mut new);
        if !app.sample.load(Ordering::SeqCst) {
            write_config(handle, "sorting.json", &new)?;
        }
        *choices = new;
        Ok(before)
    })
}

#[tauri::command]
pub async fn home(app: Shared<'_>, mailbox: usize, handle: AppHandle) -> Result<Home> {
    let client = app.client(mailbox)?;
    let choices = with_choices(&app, &handle, |c| Ok(c.clone()))?;
    check(&app, mailbox, client.home(&choices).await)
}

/// Says by hand whether a conversation needs a reply. Returns the earlier choice.
#[tauri::command]
pub async fn sort_thread(app: Shared<'_>, handle: AppHandle, id: String, last: String, needs_reply: Option<bool>) -> Result<Option<bool>> {
    change_choices(&app, &handle, |c| c.set_thread(&id, &last, needs_reply))
}

/// Says by hand what kind of mail a sender sends. Returns the earlier choice.
#[tauri::command]
pub async fn sort_sender(app: Shared<'_>, handle: AppHandle, email: String, place: Option<Place>) -> Result<Option<Place>> {
    if matches!(place, Some(Place::Reply | Place::Waiting)) {
        return Err(Error::invalid("A sender cannot be put there"));
    }
    change_choices(&app, &handle, |c| c.set_sender(&email, place))
}

#[tauri::command]
pub async fn labels(app: Shared<'_>, mailbox: usize) -> Result<Vec<Label>> {
    check(&app, mailbox, app.client(mailbox)?.labels().await)
}

/// The IDs of the labels put on last, newest first.
#[tauri::command]
pub async fn used_labels(app: Shared<'_>, handle: AppHandle, mailbox: usize) -> Result<Vec<String>> {
    let email = app.client(mailbox)?.me.email.clone();
    with_choices(&app, &handle, |c| Ok(c.used_labels(&email)))
}

#[tauri::command]
pub async fn set_label_color(app: Shared<'_>, mailbox: usize, id: String, color: Option<LabelColor>) -> Result<Label> {
    check(&app, mailbox, app.client(mailbox)?.set_label_color(&id, color).await)
}

#[tauri::command]
pub async fn create_label(app: Shared<'_>, mailbox: usize, name: String, kind: Option<LabelKind>) -> Result<Label> {
    check(&app, mailbox, app.client(mailbox)?.create_label(&name, kind.unwrap_or_default()).await)
}

#[tauri::command]
pub async fn inbox_counts(app: Shared<'_>, mailbox: usize) -> Result<Counts> {
    check(&app, mailbox, app.client(mailbox)?.inbox_counts().await)
}

/// Shows on the taskbar or Dock how much is unread, and draws attention to new
/// mail. Not with a system notification: Windows would store the mail's text.
#[tauri::command]
pub async fn announce(window: WebviewWindow, unread: u64, arrived: bool) {
    let title = if unread > 0 { format!("({unread}) Dealt") } else { "Dealt".into() };
    let _ = window.set_title(&title);
    #[cfg(windows)]
    let _ = window.set_overlay_icon((unread > 0).then(unread_dot));
    #[cfg(not(windows))]
    let _ = window.set_badge_count((unread > 0).then_some(unread as i64));
    if arrived && !window.is_focused().unwrap_or(true) {
        let _ = window.request_user_attention(Some(tauri::UserAttentionType::Informational));
    }
}

#[cfg(windows)]
fn unread_dot() -> tauri::image::Image<'static> {
    const SIZE: u32 = 32;
    let middle = (SIZE as f32 - 1.0) / 2.0;
    let pixel = |i: u32| {
        let (x, y) = ((i % SIZE) as f32 - middle, (i / SIZE) as f32 - middle);
        let cover = (middle - x.hypot(y)).clamp(0.0, 1.0);
        [0xff, 0x5a, 0x3c, (cover * 255.0) as u8]
    };
    tauri::image::Image::new_owned((0..SIZE * SIZE).flat_map(pixel).collect(), SIZE, SIZE)
}

#[tauri::command]
pub async fn open_thread(app: Shared<'_>, mailbox: usize, id: String, in_trash: bool) -> Result<Thread> {
    check(&app, mailbox, app.client(mailbox)?.thread(&id, in_trash).await)
}

#[derive(Serialize)]
pub struct Body {
    document: String,
    remote_images: usize,
    trackers: usize,
    /// Whether the remote images are in the document.
    shown: bool,
    /// The user chose to always see this sender's images.
    always: bool,
    /// That choice counts for this message.
    trusted: bool,
    /// Pictures that came with the message: their address and attachment.
    photos: Vec<(String, String)>,
}

fn render(app: &Arc<App>, client: &Arc<Client>, m: Arc<mailcore::message::Message>, raw: &str, allow: bool) -> Body {
    let (app, client) = (app.clone(), client.clone());
    let photos = Arc::new(Mutex::new(Vec::new()));
    let found = photos.clone();
    let page = html::render(raw, IMAGE_BASE, allow, move |image| {
        let part = match &image {
            ImageRef::Inline(cid) => m.inline_part(cid).map(|a| a.part_id.clone()),
            ImageRef::Remote(_) => None,
        };
        let url = app.register(&client, &m, image)?;
        found.lock().unwrap().extend(part.map(|p| (url.clone(), p)));
        Some(url)
    });
    let photos = std::mem::take(&mut *photos.lock().unwrap());
    Body { document: page.document, remote_images: page.remote_images, trackers: page.trackers, shown: allow, always: false, trusted: false, photos }
}

#[tauri::command]
pub async fn message_body(app: Shared<'_>, handle: AppHandle, mailbox: usize, id: String, allow_images: bool) -> Result<Body> {
    let client = app.client(mailbox)?;
    let (m, raw) = check(&app, mailbox, client.body(&id).await)?;
    let always = match &m.from {
        Some(from) => with_choices(&app, &handle, |c| Ok(c.wants_pictures(&from.email)))?,
        None => false,
    };
    // A forged sender or spam does not profit from the choice.
    let trusted = m.confirmed && !m.has_label("SPAM");
    let page = render(&app, &client, m, &raw, allow_images || (always && trusted));
    Ok(Body { always, trusted, ..page })
}

/// Shows a sender's remote images from now on without asking, or no longer.
#[tauri::command]
pub async fn sender_images(app: Shared<'_>, handle: AppHandle, email: String, always: bool) -> Result<()> {
    change_choices(&app, &handle, |c| c.set_pictures(&email, always))
}

/// Everyone whose remote images show without asking.
#[tauri::command]
pub async fn safe_senders(app: Shared<'_>, handle: AppHandle) -> Result<Vec<String>> {
    with_choices(&app, &handle, |c| Ok(c.safe_senders()))
}

#[tauri::command]
pub async fn quoted_body(app: Shared<'_>, mailbox: usize, id: String, mode: Mode) -> Result<Body> {
    let client = app.client(mailbox)?;
    let (m, raw) = check(&app, mailbox, client.quoted(mode, &id).await)?;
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
pub async fn act(app: Shared<'_>, handle: AppHandle, mailbox: usize, action: Action, targets: Vec<Target>) -> Result<ActionResult> {
    let client = app.client(mailbox)?;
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
    if let Action::Label { add, .. } = &action {
        let used: Vec<String> = add.iter().filter(|id| *id != "INBOX").cloned().collect();
        if !used.is_empty() && results.iter().any(|(_, r)| r.is_ok()) {
            // Only decides which buttons come first, so it may fail.
            let _ = change_choices(&app, &handle, |c| c.use_labels(&client.me.email, &used));
        }
    }
    let mut out = ActionResult { failed: Vec::new(), error: None };
    for (id, result) in results {
        if let Err(e) = check(&app, mailbox, result) {
            out.failed.push(id);
            out.error = Some(e);
        }
    }
    Ok(out)
}

#[tauri::command]
pub async fn save_attachment(app: Shared<'_>, mailbox: usize, window: WebviewWindow, message_id: String, part_id: String) -> Result<Option<String>> {
    let client = app.client(mailbox)?;
    let m = check(&app, mailbox, client.message(&message_id).await)?;
    let name = m.attachments.iter().find(|a| a.part_id == part_id).map(|a| safe_name(&a.filename));
    let name = name.ok_or_else(|| Error::invalid("That attachment is no longer there"))?;
    let picked = window.dialog().file().set_parent(&window).set_file_name(&name).blocking_save_file();
    let Some(path) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let (_, data) = check(&app, mailbox, client.attachment(&message_id, &part_id).await)?;
    std::fs::write(&path, data).map_err(|e| Error::invalid(format!("Could not save the file: {e}")))?;
    mark_as_downloaded(&path);
    Ok(path.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// An address the page can show an attached picture from.
#[tauri::command]
pub async fn attachment_picture(app: Shared<'_>, mailbox: usize, message_id: String, part_id: String) -> Result<String> {
    let client = app.client(mailbox)?;
    let m = check(&app, mailbox, client.message(&message_id).await)?;
    app.register_part(&client, &m, &part_id).ok_or_else(|| Error::invalid("That attachment is no longer there"))
}

/// Saves every listed file into a folder the user picks. Returns how many.
#[tauri::command]
pub async fn save_all(app: Shared<'_>, mailbox: usize, window: WebviewWindow, message_id: String) -> Result<Option<(usize, String)>> {
    let client = app.client(mailbox)?;
    let m = check(&app, mailbox, client.message(&message_id).await)?;
    let picked = window.dialog().file().set_parent(&window).blocking_pick_folder();
    let Some(folder) = picked.and_then(|p| p.into_path().ok()) else {
        return Ok(None);
    };
    let mut count = 0;
    for a in m.attachments.iter().filter(|a| !a.inline) {
        let (_, data) = check(&app, mailbox, client.attachment(&message_id, &a.part_id).await)?;
        let name = files::free_name(&safe_name(&a.filename), |n| folder.join(n).exists());
        let path = folder.join(name);
        std::fs::write(&path, data).map_err(|e| Error::invalid(format!("Saved {count}, then: {e}")))?;
        mark_as_downloaded(&path);
        count += 1;
    }
    Ok(Some((count, folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy().into_owned())))
}

const OPENED: &str = "dealt-opened-";

/// Opening needs a real file. It goes in a folder of its own that is removed
/// when the app closes, or at the next start if a program still had it open.
#[tauri::command]
pub async fn open_attachment(app: Shared<'_>, mailbox: usize, message_id: String, part_id: String) -> Result<()> {
    let client = app.client(mailbox)?;
    let (a, data) = check(&app, mailbox, client.attachment(&message_id, &part_id).await)?;
    let name = safe_name(&a.filename);
    if !files::can_open(&name) {
        return Err(Error::invalid("Save this kind of file instead of opening it from mail"));
    }
    let folder = std::env::temp_dir().join(format!("{OPENED}{}", mailcore::compose::random_token()));
    let failed = |e: std::io::Error| Error::invalid(format!("Could not open the file: {e}"));
    std::fs::create_dir(&folder).map_err(failed)?;
    let path = folder.join(name);
    std::fs::write(&path, data).map_err(failed)?;
    mark_as_downloaded(&path);
    open::that_detached(&path).map_err(failed)
}

pub fn remove_opened_files() {
    for entry in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(OPENED) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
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
    /// Where the page can show it from, if it is a picture.
    url: Option<String>,
}

fn attach(app: &App, file: File) -> Attached {
    let shown = ["image/png", "image/jpeg", "image/gif", "image/webp", "image/bmp"].contains(&file.mime.as_str());
    let (name, size) = (file.name.clone(), file.data.len());
    let id = app.add_file(file);
    Attached { id, name, size, url: shown.then(|| format!("{IMAGE_BASE}{id}")) }
}

fn mime_of(name: &str) -> String {
    mime_guess::from_path(name).first_or_octet_stream().to_string()
}

fn too_big(name: &str) -> Error {
    Error::invalid(format!("“{name}” is over Gmail's limit of 25 MB"))
}

/// The interface never handles paths: it gets a number for each picked file.
#[tauri::command]
pub async fn attach_files(app: Shared<'_>, window: WebviewWindow, photos: bool) -> Result<Vec<Attached>> {
    let mut dialog = window.dialog().file().set_parent(&window);
    if photos {
        dialog = dialog.add_filter("Photos", &["png", "jpg", "jpeg", "gif", "webp", "bmp"]);
    }
    let picked = dialog.blocking_pick_files().unwrap_or_default();
    let mut out = Vec::new();
    for path in picked.into_iter().filter_map(|p| p.into_path().ok()) {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let failed = |e: std::io::Error| Error::invalid(format!("Could not read “{name}”: {e}"));
        if std::fs::metadata(&path).map_err(failed)?.len() > MAX_ATTACHMENTS as u64 {
            return Err(too_big(&name));
        }
        let data = std::fs::read(&path).map_err(failed)?;
        out.push(attach(&app, File { mime: mime_of(&name), name, data }));
    }
    Ok(out)
}

/// A file that was dropped or pasted: its bytes, with the name in a header.
#[tauri::command]
pub async fn add_file(app: Shared<'_>, request: tauri::ipc::Request<'_>) -> Result<Attached> {
    let name = request.headers().get("x-name").and_then(|n| n.to_str().ok()).unwrap_or("");
    let name = safe_name(&percent_encoding::percent_decode_str(name).decode_utf8_lossy());
    let tauri::ipc::InvokeBody::Raw(data) = request.body() else {
        return Err(Error::invalid("The file arrived damaged"));
    };
    if data.len() > MAX_ATTACHMENTS {
        return Err(too_big(&name));
    }
    Ok(attach(&app, File { mime: mime_of(&name), name, data: data.clone() }))
}

#[tauri::command]
pub async fn drop_files(app: Shared<'_>, ids: Vec<u64>) -> Result<()> {
    app.drop_files(&ids);
    Ok(())
}

#[tauri::command]
pub async fn template(app: Shared<'_>, mailbox: usize, mode: Mode, source_id: Option<String>) -> Result<Template> {
    check(&app, mailbox, app.client(mailbox)?.template(mode, source_id.as_deref()).await)
}

#[tauri::command]
pub async fn save_draft(app: Shared<'_>, mailbox: usize, draft: Draft, files: Vec<u64>, photos: Vec<u64>, draft_id: Option<String>) -> Result<SavedDraft> {
    let client = app.client(mailbox)?;
    let message = check(&app, mailbox, client.prepare(&draft, app.files(&files)?, app.photos(&photos)?, Stage::Saving).await)?;
    check(&app, mailbox, client.save_draft(message, draft_id.as_deref()).await)
}

#[tauri::command]
pub async fn delete_draft(app: Shared<'_>, mailbox: usize, draft_id: String) -> Result<()> {
    check(&app, mailbox, app.client(mailbox)?.delete_draft(&draft_id).await)
}

/// A draft from Gmail as the compose box needs it.
#[derive(Serialize)]
pub struct Continued {
    saved: SavedDraft,
    from: Option<String>,
    to: String,
    cc: String,
    bcc: String,
    subject: String,
    html: String,
    has_quote: bool,
    loses_formatting: bool,
    files: Vec<Attached>,
    photos: Vec<Attached>,
}

#[tauri::command]
pub async fn open_draft(app: Shared<'_>, mailbox: usize, message_id: String) -> Result<Continued> {
    let client = app.client(mailbox)?;
    let d = check(&app, mailbox, client.open_draft(&message_id).await)?;
    let mut addresses = HashMap::new();
    let mut photos = Vec::new();
    for p in d.photos {
        let photo = attach(&app, File { name: "photo".into(), mime: p.mime, data: p.data });
        if let Some(url) = &photo.url {
            addresses.insert(format!("cid:{}", p.cid), url.clone());
        }
        photos.push(photo);
    }
    let m = &d.message;
    let list = mailcore::address::format_list;
    let mine = |a: &&Address| client.me.send_as.iter().any(|s| s.same_mailbox(&a.email));
    Ok(Continued {
        from: m.from.as_ref().filter(mine).map(|a| a.email.clone()),
        to: list(&m.to),
        cc: list(&m.cc),
        bcc: list(&m.bcc),
        subject: m.subject.clone(),
        html: html::clean_editor(&d.html, move |src| addresses.get(src).cloned()),
        has_quote: d.has_quote,
        loses_formatting: d.loses_formatting,
        files: d.files.into_iter().map(|f| attach(&app, f)).collect(),
        photos,
        saved: d.saved,
    })
}

/// The page has stored what was being written, or could not.
#[tauri::command]
pub async fn finish_closing(handle: AppHandle, saved: bool) -> Result<()> {
    crate::finish_closing(&handle, saved);
    Ok(())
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

/// A finished message as it would go out, read back from the message itself.
#[derive(Serialize)]
pub struct Preview {
    id: u64,
    from: Option<Address>,
    to: Vec<Address>,
    cc: Vec<Address>,
    bcc: Vec<Address>,
    subject: String,
    /// Name and size.
    files: Vec<(String, u64)>,
}

/// Builds the message for the preview. Only what this returned can be sent.
#[tauri::command]
pub async fn preview(app: Shared<'_>, mailbox: usize, draft: Draft, files: Vec<u64>, photos: Vec<u64>) -> Result<Preview> {
    let client = app.client(mailbox)?;
    let message = check(&app, mailbox, client.prepare(&draft, app.files(&files)?, app.photos(&photos)?, Stage::Sending).await)?;
    let m = mailcore::message::parse_raw(&message.raw);
    let id = app.next();
    *app.previewed.lock().unwrap() = Some(Previewed { id, mailbox, client, message });
    Ok(Preview {
        id,
        from: m.from,
        to: m.to,
        cc: m.cc,
        bcc: m.bcc,
        subject: m.subject,
        files: m.attachments.into_iter().filter(|a| !a.inline).map(|a| (a.filename, a.size)).collect(),
    })
}

/// Holds the previewed message for a few seconds, then sends it. The outcome
/// arrives as a `send-result` event.
#[tauri::command]
pub async fn send(app: Shared<'_>, handle: AppHandle, id: u64, draft_id: Option<String>) -> Result<Held> {
    // Taken out, so that one preview sends once.
    let ready = app.previewed.lock().unwrap().take_if(|p| p.id == id);
    let Previewed { mailbox, client, message, .. } =
        ready.ok_or_else(|| Error::invalid("Not sent: this message has to be checked again first."))?;
    let id = app.outbox.hold(message);
    let app = app.inner().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(UNDO_SECONDS)).await;
        let Some(message) = app.outbox.take(id) else { return };
        let error = check(&app, mailbox, client.send(message).await).err();
        if let (None, Some(draft_id)) = (&error, draft_id) {
            // The message is out; a draft left behind is only untidy.
            let _ = client.delete_draft(&draft_id).await;
        }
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

/// Column widths.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    side: Option<u32>,
    list: Option<u32>,
}

fn config_file(handle: &AppHandle, name: &str) -> Result<PathBuf> {
    let folder = handle.path().app_config_dir().map_err(|e| Error::invalid(e.to_string()))?;
    Ok(folder.join(name))
}

fn write_config(handle: &AppHandle, name: &str, value: &impl Serialize) -> Result<()> {
    let file = config_file(handle, name)?;
    let failed = |e: std::io::Error| Error::invalid(format!("Could not save {name}: {e}"));
    std::fs::create_dir_all(file.parent().expect("the file is in a folder")).map_err(failed)?;
    std::fs::write(file, serde_json::json!(value).to_string()).map_err(failed)
}

/// A missing or damaged file means the standard widths.
#[tauri::command]
pub async fn load_layout(handle: AppHandle) -> Result<Layout> {
    let text = std::fs::read_to_string(config_file(&handle, "layout.json")?).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

#[tauri::command]
pub async fn save_layout(handle: AppHandle, layout: Layout) -> Result<()> {
    write_config(&handle, "layout.json", &layout)
}

/// How the app looks, by setting. The interface knows what each may be and
/// ignores anything else.
type Look = HashMap<String, String>;

#[tauri::command]
pub async fn load_look(handle: AppHandle) -> Result<Look> {
    let text = std::fs::read_to_string(config_file(&handle, "look.json")?).unwrap_or_default();
    Ok(serde_json::from_str(&text).unwrap_or_default())
}

#[tauri::command]
pub async fn save_look(handle: AppHandle, look: Look) -> Result<()> {
    write_config(&handle, "look.json", &look)
}

/// The part of the look that belongs to the window: its title bar, and the size
/// of everything in it.
#[tauri::command]
pub async fn apply_look(window: WebviewWindow, mode: String, zoom: f64) -> Result<()> {
    let theme = match mode.as_str() {
        "light" => Some(tauri::Theme::Light),
        "dark" => Some(tauri::Theme::Dark),
        _ => None,
    };
    let failed = |e: tauri::Error| Error::invalid(format!("Could not change the look: {e}"));
    window.set_theme(theme).map_err(failed)?;
    window.set_zoom(zoom.clamp(0.5, 2.0)).map_err(failed)
}
