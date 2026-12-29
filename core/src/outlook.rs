//! Outlook mail, through Microsoft Graph. `client` speaks Gmail's language; this
//! translates each request into Graph's and the answer back, so that everything
//! above works the same for both.
//!
//! Outlook has no conversations to list, only messages that name theirs, and
//! folders in place of labels. A label here is a folder (`f_…`) or a category (`c_…`).
//! <https://learn.microsoft.com/en-us/graph/api/resources/message>

use crate::address::Address;
use crate::auth::{refresh, ClientConfig, MICROSOFT, MICROSOFT_TOKEN_URL};
use crate::client::LabelKind;
use crate::mock::payload_from_raw;
use crate::transport::{http_client, network, Payload, Request, Transport};
use crate::{Error, Result};
use async_trait::async_trait;
use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use chrono::{DateTime, SecondsFormat, Utc};
use futures::stream::{self, StreamExt, TryStreamExt};
use reqwest::Method;
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::{OnceCell, Semaphore};

const API: &str = "https://graph.microsoft.com";

/// The registration that comes with the app, so that nobody else needs their own.
/// An application ID is no secret. `None` until there is one.
pub const SHARED_ID: Option<&str> = None;

/// More at once is refused for one mailbox.
const AT_ONCE: usize = 4;
/// A request may have 4 MB, and base64 makes a message a third larger.
/// LATER: larger ones need an upload session for each file.
const MAX_MESSAGE: usize = 2_900_000;
/// Files kept from messages that were opened, in bytes.
const KEEP_FILES: usize = 60 * 1024 * 1024;
const KEEP_LISTS: usize = 60;

const LIGHT: &str = "id,conversationId,parentFolderId,receivedDateTime,isRead,isDraft,flag,categories,hasAttachments,internetMessageId,from";
const FULL: &str = "id,conversationId,parentFolderId,receivedDateTime,isRead,isDraft,flag,categories,hasAttachments,internetMessageId,from,toRecipients,ccRecipients,subject,bodyPreview,internetMessageHeaders";

/// Outlook's category colours, which have names only: preset0 and on.
const PRESETS: [&str; 25] = [
    "#e7a1a2", "#f9ba89", "#c8a77a", "#fcfa90", "#78d168", "#9fdcc9", "#c6d2b0", "#9db7e8", "#b5a1e2", "#daaec2", "#dad9dc", "#6b7994", "#bfbfbf",
    "#6f6f6f", "#4f4f4f", "#c11a25", "#e2620d", "#7f4c21", "#c79930", "#368f2b", "#329b7a", "#778b45", "#2858a5", "#5c3fa3", "#93446b",
];

struct Access {
    refresh_token: String,
    token: Option<(String, Instant)>,
}

/// The folders every mailbox has, by ID.
struct Places {
    inbox: String,
    sent: String,
    drafts: String,
    trash: String,
    spam: String,
    archive: String,
    /// Others that are not the user's own.
    hidden: Vec<String>,
}

#[derive(Default)]
struct Memory {
    /// What lists showed of each conversation. A change makes it be read again.
    seen: HashMap<String, BTreeMap<String, u64>>,
    /// Changes made here, by conversation.
    touched: HashMap<String, u64>,
    /// Where mail was before it went into the bin, by message.
    from: HashMap<String, String>,
    lists: VecDeque<(String, List)>,
    counter: u64,
    files: HashMap<(String, String), String>,
    folders: HashMap<String, String>,
}

/// A list being paged through.
#[derive(Clone)]
struct List {
    plan: Plan,
    shown: HashSet<String>,
    /// Read, but not given out yet.
    waiting: VecDeque<String>,
    at: At,
}

#[derive(Clone, PartialEq)]
enum At {
    Start,
    /// Continue here. By date, so that what left the list does not matter.
    Date(DateTime<Utc>),
    Link(String),
    End,
}

/// Which messages a list is about.
#[derive(Clone, Default)]
struct Plan {
    folder: Option<String>,
    skip: Vec<String>,
    unread: Option<bool>,
    starred: Option<bool>,
    files: bool,
    after: Option<DateTime<Utc>>,
    before: Option<DateTime<Utc>>,
    category: Option<String>,
    /// Words to search for, in Microsoft's search language.
    words: Vec<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Repeat {
    Freely,
    /// Would do it twice.
    Never,
    Sending,
}

enum Body<'a> {
    Empty,
    Json(&'a Value),
    Mime(&'a [u8]),
}

type Renewed = Box<dyn Fn(&str) + Send + Sync>;

pub struct GraphTransport {
    http: reqwest::Client,
    api: String,
    token_url: String,
    config: ClientConfig,
    access: tokio::sync::Mutex<Access>,
    /// Microsoft replaces the lasting sign-in with every use; the newest lasts longest.
    renewed: Renewed,
    slots: Semaphore,
    retry_delay: Duration,
    places: OnceCell<Places>,
    email: OnceLock<String>,
    memory: Mutex<Memory>,
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

/// IDs come back from the interface, which allows only some characters in them.
fn safe(id: &str) -> String {
    id.replace('+', "~p").replace('/', "~s")
}

fn original(id: &str) -> String {
    id.replace("~p", "+").replace("~s", "/")
}

fn category_id(name: &str) -> String {
    format!("c_{}", name.bytes().map(|b| format!("{b:02x}")).collect::<String>())
}

fn category_name(id: &str) -> Option<String> {
    let hex = id.strip_prefix("c_")?;
    let bytes: Option<Vec<u8>> = (0..hex.len()).step_by(2).map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok()).collect();
    String::from_utf8(bytes?).ok()
}

fn quoted(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

fn stamp(d: DateTime<Utc>) -> String {
    d.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn received(m: &Value) -> DateTime<Utc> {
    text(m, "receivedDateTime").parse().unwrap_or(DateTime::UNIX_EPOCH)
}

fn categories(m: &Value) -> Vec<String> {
    m["categories"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(String::from)).collect()
}

fn is_starred(m: &Value) -> bool {
    m["flag"]["flagStatus"] == "flagged"
}

fn sender(m: &Value) -> &str {
    text(&m["from"]["emailAddress"], "address")
}

/// Changes whenever something does that the app shows.
fn version(m: &Value) -> u64 {
    let mut h = DefaultHasher::new();
    (text(m, "parentFolderId"), m["isRead"].as_bool(), is_starred(m), categories(m), text(m, "receivedDateTime")).hash(&mut h);
    h.finish()
}

fn rgb(color: &str) -> Option<[i32; 3]> {
    let hex = color.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let part = |i: usize| i32::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([part(0)?, part(2)?, part(4)?])
}

fn nearest_preset(color: &str) -> String {
    let Some(want) = rgb(color) else { return "none".into() };
    let far = |c: &str| rgb(c).map_or(i32::MAX, |c| c.iter().zip(want).map(|(a, b)| (a - b).pow(2)).sum());
    let best = (0..PRESETS.len()).min_by_key(|i| far(PRESETS[*i])).unwrap_or(0);
    format!("preset{best}")
}

fn category_label(c: &Value) -> Value {
    let name = text(c, "displayName");
    let mut l = json!({"id": category_id(name), "name": name, "type": "user", "kind": LabelKind::Category});
    let preset = text(c, "color").to_ascii_lowercase();
    if let Some(color) = preset.strip_prefix("preset").and_then(|n| PRESETS.get(n.parse::<usize>().ok()?)) {
        let light = rgb(color).is_some_and(|[r, g, b]| r * 299 + g * 587 + b * 114 > 140_000);
        l["color"] = json!({"textColor": if light { "#000000" } else { "#ffffff" }, "backgroundColor": color});
    }
    l
}

fn folder_label(id: &str, name: &str) -> Value {
    json!({"id": format!("f_{}", safe(id)), "name": name, "type": "user", "kind": LabelKind::Folder})
}

/// Like Gmail, leaves files out of the message, to be asked for by `attachmentId`.
fn take_files(part: &mut Value, found: &mut Vec<(String, String)>) {
    for child in part["parts"].as_array_mut().into_iter().flatten() {
        take_files(child, found);
    }
    let body_text = text(part, "mimeType").starts_with("text/") && text(part, "filename").is_empty();
    if !body_text && part["body"]["data"].is_string() {
        let id = format!("part-{}", text(part, "partId").replace('.', "_"));
        let Value::String(data) = part["body"]["data"].take() else { return };
        found.push((id.clone(), data));
        part["body"] = json!({"size": part["body"]["size"], "attachmentId": id});
    }
}

/// The error text Microsoft gives, if any.
fn refusal(body: &[u8]) -> (String, String) {
    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    (text(&v["error"], "code").into(), text(&v["error"], "message").into())
}

impl Plan {
    /// Whether a message belongs, for what the server was not asked or cannot be.
    fn fits(&self, m: &Value) -> bool {
        let date = received(m);
        !self.skip.iter().any(|f| f == text(m, "parentFolderId"))
            && self.unread.is_none_or(|u| m["isRead"].as_bool() == Some(!u))
            && self.starred.is_none_or(|s| is_starred(m) == s)
            && (!self.files || m["hasAttachments"] == true)
            && self.after.is_none_or(|d| date > d)
            && self.before.is_none_or(|d| date < d)
            && self.category.as_ref().is_none_or(|c| categories(m).contains(c))
    }

    /// What is sorted by must come first in the filter.
    fn filter(&self, until: Option<DateTime<Utc>>) -> String {
        let mut all = vec![match until {
            Some(d) => format!("receivedDateTime le {}", stamp(d)),
            None => "receivedDateTime ge 1970-01-01T00:00:00Z".into(),
        }];
        all.extend(self.after.map(|d| format!("receivedDateTime gt {}", stamp(d))));
        all.extend(self.before.map(|d| format!("receivedDateTime lt {}", stamp(d))));
        all.extend(self.unread.map(|u| format!("isRead eq {}", !u)));
        all.extend(self.starred.filter(|s| *s).map(|_| "flag/flagStatus eq 'flagged'".into()));
        all.extend(self.files.then(|| "hasAttachments eq true".into()));
        all.extend(self.category.as_ref().map(|c| format!("categories/any(c:c eq {})", quoted(c))));
        all.join(" and ")
    }
}

/// Splits a search at spaces, but not inside quotes.
fn words(search: &str) -> Vec<String> {
    let (mut all, mut word, mut inside) = (Vec::new(), String::new(), false);
    for c in search.chars() {
        match c {
            '"' => inside = !inside,
            c if c.is_whitespace() && !inside => all.push(std::mem::take(&mut word)),
            c => word.push(c),
        }
    }
    all.push(word);
    all.retain(|w| !w.is_empty());
    all
}

impl GraphTransport {
    pub fn new(config: ClientConfig, refresh_token: String, access: Option<(String, Instant)>, renewed: Renewed) -> Result<Self> {
        Ok(GraphTransport {
            http: http_client()?,
            api: API.into(),
            token_url: MICROSOFT_TOKEN_URL.into(),
            config,
            access: tokio::sync::Mutex::new(Access { refresh_token, token: access }),
            renewed,
            slots: Semaphore::new(AT_ONCE),
            retry_delay: Duration::from_secs(1),
            places: OnceCell::new(),
            email: OnceLock::new(),
            memory: Mutex::default(),
        })
    }

    async fn token(&self, rejected: Option<&str>) -> Result<String> {
        let mut access = self.access.lock().await;
        if let Some((token, expires)) = &access.token {
            if Some(token.as_str()) != rejected && Instant::now() + Duration::from_secs(60) < *expires {
                return Ok(token.clone());
            }
        }
        let fresh = refresh(&MICROSOFT, &self.http, &self.token_url, &self.config, &access.refresh_token).await?;
        if let Some(newer) = fresh.refresh_token.filter(|t| *t != access.refresh_token) {
            (self.renewed)(&newer);
            access.refresh_token = newer;
        }
        access.token = Some((fresh.access_token.clone(), fresh.expires));
        Ok(fresh.access_token)
    }

    /// An address below the mailbox. IDs may hold any character.
    fn at(&self, path: &[&str], query: &[(&str, &str)]) -> String {
        let mut url = url::Url::parse(&self.api).expect("the address is valid");
        url.path_segments_mut().expect("it has a path").extend(["v1.0", "me"]).extend(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        // Forms write a space as a plus; Microsoft's filters do not.
        match url.as_str().split_once('?') {
            Some((path, query)) => format!("{path}?{}", query.replace('+', "%20")),
            None => url.into(),
        }
    }

    async fn ask(&self, method: Method, url: &str, body: Body<'_>, repeat: Repeat) -> Result<Vec<u8>> {
        // The sign-in must not go anywhere else, whatever a link in an answer says.
        if !url.starts_with(&format!("{}/", self.api)) {
            return Err(Error::Api("Outlook named an address the app does not trust".into()));
        }
        let sending = repeat == Repeat::Sending;
        let mut rejected: Option<String> = None;
        let (mut tries, mut refused) = (0, 0);
        loop {
            let token = self.token(rejected.as_deref()).await?;
            tries += 1;
            let last = tries >= 4 || repeat != Repeat::Freely;
            let delay = self.retry_delay * 2u32.pow(tries.min(5) - 1);
            let request = self.http.request(method.clone(), url).bearer_auth(&token).header("Prefer", "IdType=\"ImmutableId\"");
            let request = match &body {
                Body::Empty if method == Method::POST => request.header("Content-Length", "0"),
                Body::Empty => request,
                Body::Json(v) => request.json(v),
                Body::Mime(raw) => request.header("Content-Type", "text/plain").body(STANDARD.encode(raw)),
            };
            let slot = self.slots.acquire().await.expect("never closed");
            let answer = request.timeout(Duration::from_secs(if method == Method::GET { 60 } else { 120 })).send().await;
            let response = match answer {
                Ok(r) => r,
                Err(e) if sending && !e.is_connect() => return Err(maybe_sent(e)),
                Err(e) if last => return Err(network(e)),
                Err(_) => {
                    drop(slot);
                    tokio::time::sleep(delay).await;
                    continue;
                }
            };
            let status = response.status();
            let wait = response.headers().get("Retry-After").and_then(|v| v.to_str().ok()?.parse::<u64>().ok());
            let data = match response.bytes().await {
                Ok(b) => b.to_vec(),
                Err(_) if status.is_success() && sending => return Ok(Vec::new()),
                Err(e) if last => return Err(network(e)),
                Err(_) => continue,
            };
            drop(slot);
            if status.is_success() {
                return Ok(data);
            }
            let (code, message) = refusal(&data);
            if status.as_u16() == 401 {
                if rejected.is_some() {
                    return Err(Error::SignedOut("Microsoft rejected the sign-in. Please sign in again.".into()));
                }
                rejected = Some(token);
                tries -= 1;
                continue;
            }
            if status.as_u16() == 429 {
                refused += 1;
                if refused > 5 {
                    return Err(Error::invalid("Outlook allows an app only so much at a time, and that is used up. Please try again in a few minutes."));
                }
                tries -= 1;
                let own = self.retry_delay * 2u32.pow(refused);
                tokio::time::sleep(wait.map_or(own, |s| Duration::from_secs(s.min(60)))).await;
                continue;
            }
            if status.is_server_error() && sending {
                return Err(Error::MaybeSent(format!("Outlook answered {status}")));
            }
            if status.is_server_error() && !last {
                tokio::time::sleep(delay).await;
                continue;
            }
            // Said the same way as Gmail does, for `client`.
            let gone = status.as_u16() == 404 || code == "ErrorItemNotFound";
            return Err(Error::Api(match (gone, message.is_empty()) {
                (true, _) => "This mail or folder was not found. It may have been moved or deleted.".into(),
                (_, true) => status.to_string(),
                _ => message,
            }));
        }
    }

    async fn get(&self, url: &str) -> Result<Value> {
        let data = self.ask(Method::GET, url, Body::Empty, Repeat::Freely).await?;
        serde_json::from_slice(&data).map_err(|_| Error::Api("Outlook's answer could not be read".into()))
    }

    async fn change(&self, method: Method, path: &[&str], body: &Value, repeat: Repeat) -> Result<Value> {
        let data = self.ask(method, &self.at(path, &[]), Body::Json(body), repeat).await?;
        Ok(serde_json::from_slice(&data).unwrap_or_default())
    }

    /// All pages of a short list.
    async fn all(&self, url: String) -> Result<Vec<Value>> {
        let (mut found, mut next) = (Vec::new(), Some(url));
        for _ in 0..20 {
            let Some(url) = next.take() else { break };
            let mut v = self.get(&url).await?;
            next = v["@odata.nextLink"].as_str().map(String::from);
            if let Value::Array(list) = v["value"].take() {
                found.extend(list);
            }
        }
        Ok(found)
    }

    async fn places(&self) -> Result<&Places> {
        self.places
            .get_or_try_init(|| async {
                let find = |name: &'static str| async move {
                    match self.get(&self.at(&["mailFolders", name], &[("$select", "id")])).await {
                        Ok(v) => Ok(Some(text(&v, "id").to_string())),
                        Err(Error::Api(m)) if m.contains("not found") => Ok(None),
                        Err(e) => Err(e),
                    }
                };
                let names = ["inbox", "sentitems", "drafts", "deleteditems", "junkemail", "archive", "outbox", "conversationhistory", "syncissues", "clutter", "scheduled"];
                let mut ids: Vec<Option<String>> = stream::iter(names.map(find)).buffered(AT_ONCE).try_collect().await?;
                let mut need = |i: usize| ids[i].take().ok_or_else(|| Error::Api(format!("Outlook has no folder “{}”", names[i])));
                let (inbox, sent, drafts, trash, spam) = (need(0)?, need(1)?, need(2)?, need(3)?, need(4)?);
                let archive = match ids[5].take() {
                    Some(id) => id,
                    None => text(&self.change(Method::POST, &["mailFolders"], &json!({"displayName": "Archive"}), Repeat::Never).await?, "id").into(),
                };
                Ok(Places { inbox, sent, drafts, trash, spam, archive, hidden: ids.into_iter().flatten().collect() })
            })
            .await
    }

    /// The user's own folders with their full names, parents first.
    async fn folders(&self) -> Result<Vec<(String, String)>> {
        let places = self.places().await?;
        let known = [&places.inbox, &places.sent, &places.drafts, &places.trash, &places.spam, &places.archive];
        let wanted = [("$top", "100"), ("$select", "id,displayName,childFolderCount")];
        let mut found = Vec::new();
        let mut level = vec![(String::new(), self.all(self.at(&["mailFolders"], &wanted)).await?)];
        while let Some((parent, list)) = level.pop() {
            for f in list {
                let id = text(&f, "id").to_string();
                let system = known.contains(&&id);
                if places.hidden.contains(&id) {
                    continue;
                }
                let name = format!("{parent}{}", text(&f, "displayName"));
                if f["childFolderCount"].as_u64().unwrap_or(0) > 0 && id != places.trash && found.len() < 500 {
                    let inside = if system { String::new() } else { format!("{name}/") };
                    level.push((inside, self.all(self.at(&["mailFolders", &id, "childFolders"], &wanted)).await?));
                }
                if !system {
                    found.push((id, name));
                }
            }
        }
        self.memory.lock().unwrap().folders = found.iter().cloned().collect();
        Ok(found)
    }

    async fn plan(&self, r: &Request) -> Result<Plan> {
        let param = |name: &str| r.query.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str());
        let places = self.places().await?;
        let mut plan = Plan::default();
        if param("includeSpamTrash") != Some("true") {
            plan.skip = vec![places.trash.clone(), places.spam.clone()];
        }
        let folder = |name: &str| {
            Some(match name {
                "inbox" => &places.inbox,
                "sent" => &places.sent,
                "draft" | "drafts" => &places.drafts,
                "trash" | "bin" => &places.trash,
                "spam" | "junk" => &places.spam,
                "archive" => &places.archive,
                _ => return None,
            })
        };
        match param("labelIds") {
            None => {}
            Some("STARRED") => plan.starred = Some(true),
            Some("UNREAD") => plan.unread = Some(true),
            Some(l) if l.starts_with("f_") => plan.folder = Some(original(&l[2..])),
            Some(l) => match (category_name(l), folder(&l.to_ascii_lowercase())) {
                (Some(c), _) => plan.category = Some(c),
                (_, Some(f)) => plan.folder = Some(f.clone()),
                _ => return Err(Error::Api("Outlook does not have this label".into())),
            },
        }
        for word in words(param("q").unwrap_or("")) {
            let (not, w) = match word.strip_prefix('-') {
                Some(rest) if !rest.is_empty() => (true, rest),
                _ => (false, word.as_str()),
            };
            let (op, value) = w.split_once(':').filter(|(_, v)| !v.is_empty()).unwrap_or(("", w));
            let date = || value.parse::<i64>().ok().and_then(|s| DateTime::from_timestamp(s, 0)).or_else(|| {
                let day = chrono::NaiveDate::parse_from_str(&value.replace('/', "-"), "%Y-%m-%d").ok()?;
                Some(day.and_hms_opt(0, 0, 0)?.and_utc())
            });
            let bad_date = || Error::invalid(format!("“{value}” is not a date. Write it like 2026/12/31."));
            match (op.to_ascii_lowercase().as_str(), value.to_ascii_lowercase().as_str()) {
                ("is", "unread") => plan.unread = Some(!not),
                ("is", "read") => plan.unread = Some(not),
                ("is", "starred" | "flagged") => plan.starred = Some(!not),
                ("has", "attachment") if !not => plan.files = true,
                ("after" | "newer", _) if !not => plan.after = Some(date().ok_or_else(bad_date)?),
                ("before" | "older", _) if !not => plan.before = Some(date().ok_or_else(bad_date)?),
                ("in", "anywhere") if !not => plan.skip.clear(),
                ("in", "anywhere" | "chats") => {}
                ("in" | "label", name) => {
                    let place = match folder(name) {
                        Some(f) => Some(f.clone()),
                        None => {
                            // Gmail writes a label's spaces and slashes as hyphens here.
                            let plain = |n: &str| n.to_lowercase().replace([' ', '/'], "-");
                            let own = self.folders().await?;
                            own.into_iter().find(|(_, n)| plain(n) == plain(name)).map(|(id, _)| id)
                        }
                    };
                    match (place, not) {
                        (Some(f), false) => plan.folder = Some(f),
                        (Some(f), true) => plan.skip.push(f),
                        (None, false) => plan.category = Some(self.category_called(value).await?),
                        (None, true) => {}
                    }
                }
                (op, _) => {
                    let clean = |v: &str| v.replace(['"', '\\', '(', ')'], " ").trim().to_string();
                    let (value, op) = match op {
                        "from" | "to" | "cc" | "subject" => (clean(value), format!("{op}:")),
                        _ => (clean(w), String::new()),
                    };
                    if !value.is_empty() {
                        let value = if value.chars().all(char::is_alphanumeric) { value } else { format!("\"{value}\"") };
                        plan.words.push(format!("{}{op}{value}", if not { "NOT " } else { "" }));
                    }
                }
            }
        }
        // Asked for by name, so not to be left out.
        plan.skip.retain(|f| Some(f) != plan.folder.as_ref());
        Ok(plan)
    }

    async fn category_called(&self, name: &str) -> Result<String> {
        let plain = |n: &str| n.to_lowercase().replace([' ', '/'], "-");
        let all = self.all(self.at(&["outlook", "masterCategories"], &[])).await?;
        Ok(all.iter().map(|c| text(c, "displayName")).find(|n| plain(n) == plain(name)).unwrap_or(name).to_string())
    }

    /// Reads on in a list. Newest first either way.
    async fn read_on(&self, list: &mut List, size: usize) -> Result<()> {
        let plan = &list.plan;
        let mut path = vec!["messages"];
        if let Some(f) = &plan.folder {
            path = vec!["mailFolders", f, "messages"];
        }
        let top = (size * 2).clamp(20, 200);
        let count = top.to_string();
        let url = match &list.at {
            At::End => return Ok(()),
            At::Link(l) => l.clone(),
            _ if !plan.words.is_empty() => {
                let escaped = plan.words.join(" ").replace('\\', "\\\\").replace('"', "\\\"");
                self.at(&path, &[("$search", &format!("\"{escaped}\"")), ("$select", LIGHT), ("$top", &count)])
            }
            at => {
                let until = if let At::Date(d) = at { Some(*d) } else { None };
                self.at(&path, &[("$filter", &plan.filter(until)), ("$orderby", "receivedDateTime desc"), ("$select", LIGHT), ("$top", &count)])
            }
        };
        let page = self.get(&url).await?;
        let empty = Vec::new();
        let messages = page["value"].as_array().unwrap_or(&empty);
        let link = page["@odata.nextLink"].as_str().map(String::from);
        let oldest = messages.iter().map(received).min();
        let mut memory = self.memory.lock().unwrap();
        for m in messages.iter().filter(|m| plan.fits(m)) {
            let conversation = text(m, "conversationId").to_string();
            memory.seen.entry(conversation.clone()).or_default().insert(text(m, "id").into(), version(m));
            if list.shown.insert(conversation.clone()) {
                list.waiting.push_back(conversation);
            }
        }
        list.at = match (link, oldest) {
            (None, _) => At::End,
            (Some(l), _) if !plan.words.is_empty() => At::Link(l),
            // All of one moment: only the link gets past it.
            (Some(l), Some(d)) if list.at == At::Date(d) => At::Link(l),
            (Some(_), Some(d)) => At::Date(d),
            (Some(l), None) => At::Link(l),
        };
        Ok(())
    }

    async fn list(&self, r: &Request) -> Result<Value> {
        let param = |name: &str| r.query.iter().find(|(k, _)| *k == name).map(|(_, v)| v.as_str());
        let size = param("maxResults").and_then(|n| n.parse().ok()).unwrap_or(100);
        let mut list = match param("pageToken") {
            Some(t) => {
                let known = self.memory.lock().unwrap().lists.iter().find(|(name, _)| name == t).map(|(_, l)| l.clone());
                known.ok_or_else(|| Error::invalid("This list is out of date. Refresh it."))?
            }
            None => List { plan: self.plan(r).await?, shown: HashSet::new(), waiting: VecDeque::new(), at: At::Start },
        };
        for _ in 0..15 {
            if list.waiting.len() >= size || list.at == At::End {
                break;
            }
            self.read_on(&mut list, size).await?;
        }
        let found: Vec<String> = (0..size).map_while(|_| list.waiting.pop_front()).collect();
        let mut memory = self.memory.lock().unwrap();
        let threads: Vec<Value> = found
            .iter()
            .map(|c| {
                let mut h = DefaultHasher::new();
                (memory.seen.get(c), memory.touched.get(c)).hash(&mut h);
                json!({"id": safe(c), "historyId": h.finish().to_string()})
            })
            .collect();
        let mut v = json!({"threads": threads});
        if !list.waiting.is_empty() || list.at != At::End {
            memory.counter += 1;
            let name = format!("p{}", memory.counter);
            v["nextPageToken"] = json!(name);
            memory.lists.push_back((name, list));
            if memory.lists.len() > KEEP_LISTS {
                memory.lists.pop_front();
            }
        }
        Ok(v)
    }

    /// The messages of a conversation in all folders, oldest first.
    async fn conversation(&self, id: &str, fields: &str) -> Result<Vec<Value>> {
        let filter = format!("conversationId eq {}", quoted(id));
        let mut all = self.all(self.at(&["messages"], &[("$filter", &filter), ("$select", fields), ("$top", "100")])).await?;
        if all.is_empty() {
            return Err(Error::Api("This conversation was not found. It may have been deleted.".into()));
        }
        all.sort_by_key(received);
        Ok(all)
    }

    async fn one(&self, id: &str, fields: &str) -> Result<Value> {
        self.get(&self.at(&["messages", id], &[("$select", fields)])).await
    }

    fn is_me(&self, address: &str) -> bool {
        self.email.get().is_some_and(|e| e.eq_ignore_ascii_case(address))
    }

    /// In Gmail's shape, without the content.
    async fn outline(&self, m: &Value) -> Result<Value> {
        let places = self.places().await?;
        let folder = text(m, "parentFolderId");
        let mut labels: Vec<String> = Vec::new();
        let mut put = |yes: bool, label: &str| if yes { labels.push(label.into()) };
        let draft = m["isDraft"] == true;
        put(folder == places.inbox, "INBOX");
        put(folder == places.trash, "TRASH");
        put(folder == places.spam, "SPAM");
        put(draft, "DRAFT");
        // Anyone can write this address as the sender, so arrived mail does not count.
        let own = folder != places.inbox && folder != places.spam && self.is_me(sender(m));
        put(!draft && (folder == places.sent || own || m["alsoSent"] == true), "SENT");
        put(m["isRead"] == false, "UNREAD");
        put(is_starred(m), "STARRED");
        let system = [&places.inbox, &places.sent, &places.drafts, &places.trash, &places.spam, &places.archive];
        put(!system.iter().any(|f| *f == folder), &format!("f_{}", safe(folder)));
        labels.extend(categories(m).iter().map(|c| category_id(c)));

        let people = |key: &str| {
            let list = match &m[key] {
                Value::Array(list) => list.iter().collect(),
                one => vec![one],
            };
            let shown = |p: &&Value| {
                let a = &p["emailAddress"];
                let email = text(a, "address");
                (!email.is_empty()).then(|| Address::new(text(a, "name"), email).to_string())
            };
            list.iter().filter_map(shown).collect::<Vec<_>>().join(", ")
        };
        let mut headers = vec![
            json!({"name": "From", "value": people("from")}),
            json!({"name": "To", "value": people("toRecipients")}),
            json!({"name": "Cc", "value": people("ccRecipients")}),
            json!({"name": "Subject", "value": text(m, "subject")}),
        ];
        let useful = |h: &&Value| ["list-unsubscribe", "list-id", "precedence", "auto-submitted"].contains(&text(h, "name").to_ascii_lowercase().as_str());
        headers.extend(m["internetMessageHeaders"].as_array().into_iter().flatten().filter(useful).cloned());
        Ok(json!({
            "id": safe(text(m, "id")), "threadId": safe(text(m, "conversationId")), "labelIds": labels,
            "internalDate": received(m).timestamp_millis().to_string(),
            "snippet": html_escape::encode_text(text(m, "bodyPreview")), "payload": {"headers": headers},
        }))
    }

    /// The same with everything in it, taken from the message as it was sent.
    async fn whole(&self, m: &Value) -> Result<Value> {
        let id = text(m, "id");
        let mut v = self.outline(m).await?;
        let raw = self.ask(Method::GET, &self.at(&["messages", id, "$value"], &[]), Body::Empty, Repeat::Freely).await?;
        let mut payload = payload_from_raw(&raw);
        // Written by whoever passed the mail on, or by its sender. Outlook does not
        // sign which are its own, so none of them proves anything here.
        if let Some(headers) = payload["headers"].as_array_mut() {
            headers.retain(|h| !text(h, "name").eq_ignore_ascii_case("Authentication-Results"));
        }
        let mut files = Vec::new();
        take_files(&mut payload, &mut files);
        let mut memory = self.memory.lock().unwrap();
        let size: usize = memory.files.values().chain(files.iter().map(|(_, d)| d)).map(String::len).sum();
        if size > KEEP_FILES {
            memory.files.clear();
        }
        memory.files.extend(files.into_iter().map(|(part, data)| ((id.to_string(), part), data)));
        v["payload"] = payload;
        Ok(v)
    }

    async fn thread(&self, id: &str, full: bool) -> Result<Value> {
        let mut all = self.conversation(id, FULL).await?;
        // Mail to oneself is there twice: as sent and as arrived.
        let places = self.places().await?;
        let sent: HashSet<String> = all.iter().filter(|m| text(m, "parentFolderId") == places.sent).map(|m| text(m, "internetMessageId").to_string()).collect();
        let mut twice = HashSet::new();
        for m in &mut all {
            let name = text(m, "internetMessageId").to_string();
            if text(m, "parentFolderId") != places.sent && !name.is_empty() && sent.contains(&name) {
                m["alsoSent"] = json!(true);
                twice.insert(name);
            }
        }
        all.retain(|m| text(m, "parentFolderId") != places.sent || !twice.contains(text(m, "internetMessageId")));
        let read = |m: Value| async move { if full { self.whole(&m).await } else { self.outline(&m).await } };
        let messages: Vec<Value> = stream::iter(all.into_iter().map(read).collect::<Vec<_>>()).buffered(AT_ONCE).try_collect().await?;
        Ok(json!({"id": safe(id), "messages": messages}))
    }

    async fn file(&self, message: &str, part: &str) -> Result<Value> {
        let key = (message.to_string(), part.to_string());
        for again in [true, false] {
            if let Some(data) = self.memory.lock().unwrap().files.get(&key) {
                return Ok(json!({"data": data}));
            }
            if again {
                let m = self.one(message, FULL).await?;
                self.whole(&m).await?;
            }
        }
        Err(Error::invalid("That attachment is no longer there"))
    }

    async fn move_to(&self, id: &str, folder: &str) -> Result<String> {
        let v = self.change(Method::POST, &["messages", id, "move"], &json!({"destinationId": folder}), Repeat::Freely).await?;
        Ok(Some(text(&v, "id")).filter(|i| !i.is_empty()).unwrap_or(id).to_string())
    }

    /// Does to one message what Gmail does by changing labels.
    async fn alter(&self, m: &Value, verb: &str, add: &[String], remove: &[String]) -> Result<()> {
        let places = self.places().await?;
        let (id, folder) = (text(m, "id"), text(m, "parentFolderId"));
        let (put, take) = (|l: &str| add.iter().any(|a| a == l), |l: &str| remove.iter().any(|r| r == l));

        let mut fields = json!({});
        if put("UNREAD") != take("UNREAD") && m["isRead"].as_bool() != Some(take("UNREAD")) {
            fields["isRead"] = json!(take("UNREAD"));
        }
        if put("STARRED") != take("STARRED") && is_starred(m) != put("STARRED") {
            fields["flag"] = json!({"flagStatus": if put("STARRED") { "flagged" } else { "notFlagged" }});
        }
        let before = categories(m);
        let mut after = before.clone();
        after.retain(|c| !take(&category_id(c)));
        for c in add.iter().filter_map(|l| category_name(l)) {
            if !after.contains(&c) {
                after.push(c);
            }
        }
        if after != before {
            fields["categories"] = json!(after);
        }
        if fields.as_object().is_some_and(|f| !f.is_empty()) {
            self.change(Method::PATCH, &["messages", id], &fields, Repeat::Freely).await?;
        }

        // What the user wrote stays where it is, unless it goes into the bin.
        let fixed = m["isDraft"] == true || folder == places.sent;
        let goes = match verb {
            "trash" if m["isDraft"] != true => Some(places.trash.clone()),
            "untrash" if folder == places.trash => {
                let known = self.memory.lock().unwrap().from.get(id).cloned();
                Some(known.unwrap_or_else(|| if self.is_me(sender(m)) { places.sent.clone() } else { places.inbox.clone() }))
            }
            "modify" if !fixed && folder != places.trash => {
                let into = add.iter().find_map(|l| l.strip_prefix("f_")).map(original);
                let left = folder == places.inbox && take("INBOX") || take(&format!("f_{}", safe(folder)));
                into.or(put("INBOX").then(|| places.inbox.clone())).or(left.then(|| places.archive.clone()))
            }
            _ => None,
        };
        if let Some(to) = goes.filter(|to| to != folder) {
            let now = self.move_to(id, &to).await?;
            let mut memory = self.memory.lock().unwrap();
            memory.from.remove(id);
            if verb == "trash" {
                memory.from.insert(now, folder.into());
            }
        }
        Ok(())
    }

    fn touch(&self, conversation: &str) {
        *self.memory.lock().unwrap().touched.entry(conversation.into()).or_default() += 1;
    }

    /// Deletes for good, and therefore only ever a draft.
    async fn drop_draft(&self, id: &str) -> Result<()> {
        let m = self.one(id, LIGHT).await?;
        if m["isDraft"] != true {
            return Err(Error::invalid("That is not a draft, so it was not deleted"));
        }
        self.ask(Method::POST, &self.at(&["messages", id, "permanentDelete"], &[]), Body::Empty, Repeat::Freely).await?;
        self.touch(text(&m, "conversationId"));
        Ok(())
    }

    async fn create_label(&self, body: &Value) -> Result<Value> {
        let name = text(body, "name");
        if body["kind"] == json!(LabelKind::Category) {
            let made = json!({"displayName": name, "color": "none"});
            return Ok(category_label(&self.change(Method::POST, &["outlook", "masterCategories"], &made, Repeat::Never).await?));
        }
        let own = self.folders().await?;
        let parent = name.rsplit_once('/').and_then(|(p, last)| Some((own.iter().find(|(_, n)| n.eq_ignore_ascii_case(p))?, last)));
        let made = match parent {
            Some(((id, _), last)) => self.change(Method::POST, &["mailFolders", id, "childFolders"], &json!({"displayName": last}), Repeat::Never).await?,
            None => self.change(Method::POST, &["mailFolders"], &json!({"displayName": name}), Repeat::Never).await?,
        };
        Ok(folder_label(text(&made, "id"), name))
    }

    async fn color_label(&self, label: &str, body: &Value) -> Result<Value> {
        let name = category_name(label).ok_or_else(|| Error::invalid("Outlook's folders have no color. Its categories do."))?;
        let all = self.all(self.at(&["outlook", "masterCategories"], &[])).await?;
        let c = all.iter().find(|c| text(c, "displayName") == name).ok_or_else(|| Error::Api("This category was not found".into()))?;
        let color = body["color"]["backgroundColor"].as_str().map_or("none".into(), nearest_preset);
        self.change(Method::PATCH, &["outlook", "masterCategories", text(c, "id")], &json!({"color": color}), Repeat::Freely).await?;
        Ok(category_label(&json!({"displayName": name, "color": color})))
    }

    async fn answer(&self, r: &Request) -> Result<Value> {
        let path: Vec<String> = r.path.split('/').map(original).collect();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let fits = |raw: &[u8]| {
            let big = "This mail is too large. With Outlook the app can send and save up to about 2 MB of files for now.";
            if raw.len() > MAX_MESSAGE { Err(Error::invalid(big)) } else { Ok(()) }
        };
        match (&r.payload, path.as_slice()) {
            (Payload::Get, ["profile"]) => {
                // An account without a mailbox is found out right away.
                let (me, _) = tokio::try_join!(self.me(), self.places())?;
                Ok(json!({"emailAddress": me.1}))
            }
            (Payload::Get, ["settings", "sendAs"]) => {
                let (name, email) = self.me().await?;
                Ok(json!({"sendAs": [{"sendAsEmail": email, "displayName": name, "isPrimary": true, "isDefault": true}]}))
            }
            (Payload::Get, ["labels"]) => {
                let categories = self.at(&["outlook", "masterCategories"], &[]);
                let (folders, categories) = tokio::try_join!(self.folders(), self.all(categories))?;
                let folders = folders.iter().map(|(id, name)| folder_label(id, name));
                Ok(json!({"labels": folders.chain(categories.iter().map(category_label)).collect::<Vec<_>>()}))
            }
            (Payload::Get, ["labels", "INBOX"]) => {
                let v = self.get(&self.at(&["mailFolders", "inbox"], &[("$select", "id,totalItemCount,unreadItemCount")])).await?;
                Ok(json!({"id": "INBOX", "threadsUnread": v["unreadItemCount"], "threadsTotal": v["totalItemCount"]}))
            }
            (Payload::Post(body), ["labels"]) => self.create_label(body).await,
            (Payload::Patch(body), ["labels", id]) => self.color_label(id, body).await,
            (Payload::Get, ["threads"]) => self.list(r).await,
            (Payload::Get, ["threads", id]) => self.thread(id, r.query.contains(&("format", "full".into()))).await,
            (Payload::Get, ["messages", id]) => self.whole(&self.one(id, FULL).await?).await,
            (Payload::Get, ["messages", id, "attachments", part]) => self.file(id, part).await,
            (Payload::Post(body), [kind @ ("threads" | "messages"), id, verb @ ("modify" | "trash" | "untrash")]) => {
                let list = |key: &str| body[key].as_array().into_iter().flatten().filter_map(|l| l.as_str().map(String::from)).collect::<Vec<_>>();
                let (add, remove) = (&list("addLabelIds"), &list("removeLabelIds"));
                let messages = if *kind == "threads" { self.conversation(id, LIGHT).await? } else { vec![self.one(id, LIGHT).await?] };
                let work: Vec<_> = messages.iter().map(|m| self.alter(m, verb, add, remove)).collect();
                let result: Result<Vec<()>> = stream::iter(work).buffered(AT_ONCE).try_collect().await;
                // Some of it may have been done.
                messages.iter().for_each(|m| self.touch(text(m, "conversationId")));
                result.map(|_| json!({"id": id}))
            }
            // A draft is a message like any other, so one ID serves for both.
            (Payload::Get, ["drafts"]) => {
                let all = self.all(self.at(&["mailFolders", "drafts", "messages"], &[("$select", "id"), ("$top", "200")])).await?;
                let all = all.iter().map(|m| json!({"id": safe(text(m, "id")), "message": {"id": safe(text(m, "id"))}}));
                Ok(json!({"drafts": all.collect::<Vec<_>>()}))
            }
            (Payload::Draft { raw, .. }, ["drafts", old @ ..]) => {
                fits(raw)?;
                let data = self.ask(Method::POST, &self.at(&["messages"], &[]), Body::Mime(raw), Repeat::Never).await?;
                let v: Value = serde_json::from_slice(&data).unwrap_or_default();
                self.touch(text(&v, "conversationId"));
                if let [old] = old {
                    // The new one is safe. An old one left behind is better than an error.
                    let _ = self.drop_draft(old).await;
                }
                let id = safe(text(&v, "id"));
                Ok(json!({"id": id, "message": {"id": id, "threadId": safe(text(&v, "conversationId"))}}))
            }
            (Payload::Delete, ["drafts", id]) => self.drop_draft(id).await.map(|_| json!({})),
            (Payload::Send { metadata, raw }, ["messages", "send"]) => {
                fits(raw)?;
                self.ask(Method::POST, &self.at(&["sendMail"], &[]), Body::Mime(raw), Repeat::Sending).await?;
                if let Some(t) = metadata["threadId"].as_str() {
                    self.touch(&original(t));
                }
                Ok(json!({}))
            }
            _ => Err(Error::Api(format!("Outlook does not know “{}”", r.path))),
        }
    }

    /// Name and address.
    async fn me(&self) -> Result<(String, String)> {
        let v = self.get(&self.at(&[], &[("$select", "displayName,mail,userPrincipalName")])).await?;
        let email = Some(text(&v, "mail")).filter(|m| m.contains('@')).unwrap_or(text(&v, "userPrincipalName"));
        if !email.contains('@') {
            return Err(Error::Api("Microsoft did not say which address this is".into()));
        }
        let _ = self.email.set(email.into());
        Ok((text(&v, "displayName").into(), email.into()))
    }
}

fn maybe_sent(e: reqwest::Error) -> Error {
    match network(e) {
        Error::Network(m) => Error::MaybeSent(m),
        other => other,
    }
}

#[async_trait]
impl Transport for GraphTransport {
    async fn call(&self, request: Request) -> Result<Vec<u8>> {
        self.answer(&request).await.map(|v| v.to_string().into_bytes())
    }
}

#[cfg(test)]
#[path = "outlook_tests.rs"]
mod tests;
