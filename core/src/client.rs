//! What the app can do with a mailbox.

use crate::address::Address;
use crate::compose::{self, Draft, EditorImage, File, Identity, InlineFile, Mode, Outgoing, Parts, Stage, Template};
use crate::html;
use crate::message::{self, Attachment, Message, Thread, ThreadSummary, B64};
use crate::transport::{Payload, Request, Transport};
use crate::triage::{self, Choices, Home, Item, Place};
use crate::{Error, Result};
use base64::Engine;
use futures::stream::{self, StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

const PAGE_SIZE: usize = 25;
const PEEK_COUNT: usize = 100;
/// How far the home screen looks. Together with the messages it reads this has
/// to stay well inside the quota for one minute.
const HOME_INBOX: usize = 50;
const HOME_SENT: usize = 20;
/// After this long an answer is no longer expected.
const WAIT_DAYS: i64 = 30;
/// Requests at once when filling a page of the list.
const PARALLEL: usize = 8;
const KEEP_SUMMARIES: usize = 2000;
const KEEP_MESSAGES: usize = 300;
/// Attachments kept for saving a draft or showing a photo again, in bytes.
const KEEP_FILES: usize = 60 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Inbox,
    Starred,
    Sent,
    All,
    Drafts,
    Spam,
    Trash,
    /// One of the user's own labels, by ID.
    Label(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Archive,
    MoveToInbox,
    Trash,
    Untrash,
    Star,
    Unstar,
    MarkRead,
    MarkUnread,
    /// Label IDs to put on and take off the whole conversation.
    Label { add: Vec<String>, remove: Vec<String> },
}

/// Gmail has labels, of which a mail can have several. Outlook has folders, where
/// it is in one, and coloured categories.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LabelKind {
    #[default]
    Label,
    Folder,
    Category,
}

/// A label the user made. Gmail's own, such as INBOX, are views instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Label {
    pub id: String,
    /// Nested labels have their parents in the name: `Home/Repairs`.
    pub name: String,
    pub text_color: Option<String>,
    pub background_color: Option<String>,
    /// Gmail's own settings for hiding a label from the sidebar or the list.
    pub in_sidebar: bool,
    pub in_list: bool,
    pub kind: LabelKind,
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub threads: Vec<ThreadSummary>,
    pub next: Option<String>,
}

/// The first conversations a search finds, and how many there are.
#[derive(Debug, Serialize)]
pub struct Peek {
    pub threads: Vec<ThreadSummary>,
    pub total: usize,
    /// There are more than `total`.
    pub more: bool,
}

/// Conversations in the whole inbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub unread: u64,
    pub total: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct LabelColor {
    pub text: String,
    pub background: String,
}

pub struct Client {
    transport: Box<dyn Transport>,
    pub me: Identity,
    memory: Mutex<Memory>,
}

/// Kept until the app closes, never written to disk.
#[derive(Default)]
struct Memory {
    /// By thread and view; valid while Gmail reports the same history ID.
    summaries: HashMap<(String, bool), (String, Option<ThreadSummary>)>,
    /// Held while a summary is read, so that two lists do not both pay for it.
    reading: HashMap<(String, bool), Arc<tokio::sync::Mutex<()>>>,
    /// The message of conversations that have only one, by thread.
    single: HashMap<String, String>,
    messages: HashMap<String, Arc<Message>>,
    order: VecDeque<String>,
    files: HashMap<(String, String), Arc<Vec<u8>>>,
    /// Drafts being continued. Saving replaces the message in Gmail, so this
    /// is the only copy of what it quotes.
    drafts: HashMap<String, Arc<Message>>,
}

/// Where a draft now is. Saving gives its message a new ID every time.
#[derive(Debug, Clone, Serialize)]
pub struct SavedDraft {
    pub id: String,
    pub message_id: String,
}

/// A draft from Gmail, taken apart for the compose box.
pub struct OpenedDraft {
    pub saved: SavedDraft,
    pub message: Arc<Message>,
    /// The part being written. Hostile until it has been through
    /// [`html::clean_editor`], like any other mail.
    pub html: String,
    pub has_quote: bool,
    pub loses_formatting: bool,
    pub files: Vec<File>,
    pub photos: Vec<InlineFile>,
}

/// Gmail's IDs are plain letters and digits; Outlook's have a few signs more.
/// Checked because they come back from the interface and become part of an address.
fn id(value: &str) -> Result<&str> {
    let ok = !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_=~".contains(&b));
    ok.then_some(value).ok_or_else(|| Error::invalid("Unknown message"))
}

impl Client {
    pub async fn connect(transport: Box<dyn Transport>) -> Result<Self> {
        let get = |path: &str| {
            let request = Request { path: path.into(), query: vec![], payload: Payload::Get };
            let transport = &transport;
            async move { parse(&transport.call(request).await?) }
        };
        let profile = get("profile").await?;
        let email = profile["emailAddress"]
            .as_str()
            .ok_or_else(|| Error::Api("The mail service did not say which account this is".into()))?
            .to_string();
        let settings = get("settings/sendAs").await?;
        let me = Identity { send_as: send_as(&settings, &email), signatures: signatures(&settings), email };
        Ok(Client { transport, me, memory: Mutex::default() })
    }

    async fn get(&self, path: String, query: Vec<(&'static str, String)>) -> Result<Value> {
        parse(&self.transport.call(Request { path, query, payload: Payload::Get }).await?)
    }

    async fn post(&self, path: String, body: Value) -> Result<()> {
        self.transport
            .call(Request { path, query: vec![], payload: Payload::Post(body) })
            .await
            .map(|_| ())
    }

    pub async fn list(&self, view: View, search: &str, page: Option<String>) -> Result<Page> {
        let search = search.trim();
        let mut query = vec![("maxResults", PAGE_SIZE.to_string())];
        let mut in_trash = false;
        if search.is_empty() {
            let label = match &view {
                View::Label(id) => Some(id.as_str()),
                View::Inbox => Some("INBOX"),
                View::Drafts => Some("DRAFT"),
                View::Starred => Some("STARRED"),
                View::Sent => Some("SENT"),
                View::Spam => Some("SPAM"),
                View::Trash => Some("TRASH"),
                View::All => None,
            };
            query.extend(label.map(|l| ("labelIds", l.to_string())));
            in_trash = view == View::Trash;
            if matches!(view, View::Spam | View::Trash) {
                query.push(("includeSpamTrash", "true".into()));
            }
        } else {
            let lower = search.to_ascii_lowercase();
            in_trash |= ["in:trash", "in:anywhere"].iter().any(|t| lower.contains(t));
            if in_trash || lower.contains("in:spam") {
                query.push(("includeSpamTrash", "true".into()));
            }
            query.push(("q", search.to_string()));
        }
        query.extend(page.map(|p| ("pageToken", p)));
        self.page(query, in_trash).await
    }

    /// Counting costs one request; only the first `show` are read.
    pub async fn peek(&self, search: &str, show: usize) -> Result<Peek> {
        let query = vec![("maxResults", PEEK_COUNT.to_string()), ("q", search.to_string())];
        let found = self.get("threads".into(), query).await?;
        let empty = Vec::new();
        let listed = found["threads"].as_array().unwrap_or(&empty);
        let reads: Vec<_> = listed.iter().take(show).map(|t| self.summary(t, false)).collect();
        let threads: Vec<Option<ThreadSummary>> = stream::iter(reads).buffered(PARALLEL).try_collect().await?;
        Ok(Peek {
            threads: threads.into_iter().flatten().collect(),
            total: listed.len(),
            more: found["nextPageToken"].is_string(),
        })
    }

    /// The IDs of everything in the inbox, to see what has left it. `None` if
    /// there is too much to ask for again and again. Reads no mail.
    pub async fn inbox_ids(&self) -> Result<Option<Vec<String>>> {
        const MOST_PAGES: usize = 10;
        let (mut ids, mut next) = (Vec::new(), None);
        for _ in 0..MOST_PAGES {
            let mut query = vec![("maxResults", "500".to_string()), ("labelIds", "INBOX".to_string())];
            query.extend(next.map(|t| ("pageToken", t)));
            let found = self.get("threads".into(), query).await?;
            ids.extend(found["threads"].as_array().into_iter().flatten().filter_map(|t| t["id"].as_str().map(String::from)));
            next = found["nextPageToken"].as_str().map(String::from);
            if next.is_none() {
                return Ok(Some(ids));
            }
        }
        Ok(None)
    }

    async fn page(&self, query: Vec<(&'static str, String)>, in_trash: bool) -> Result<Page> {
        let found = self.get("threads".into(), query).await?;
        let empty = Vec::new();
        let threads = found["threads"].as_array().unwrap_or(&empty);
        let reads: Vec<_> = threads.iter().map(|t| self.summary(t, in_trash)).collect();
        let summaries: Vec<Option<ThreadSummary>> = stream::iter(reads)
            .buffered(PARALLEL)
            .try_collect()
            .await?;
        Ok(Page {
            threads: summaries.into_iter().flatten().collect(),
            next: found["nextPageToken"].as_str().map(String::from),
        })
    }

    /// The inbox and recently sent mail, sorted by what they need.
    pub async fn home(&self, choices: &Choices) -> Result<Home> {
        let newest = |label: &str, n: usize| vec![("maxResults", n.to_string()), ("labelIds", label.to_string())];
        let inbox = self.page(newest("INBOX", HOME_INBOX), false).await?;
        let sent = self.page(newest("SENT", HOME_SENT), false).await?;
        let more = inbox.next.is_some();
        let known: HashSet<String> = inbox.threads.iter().map(|t| t.id.clone()).collect();
        let all = inbox.threads.into_iter().chain(sent.threads.into_iter().filter(|t| !known.contains(&t.id)));
        let sorting: Vec<_> = all.filter(|t| !t.only_draft).map(|t| self.sort(t, choices)).collect();
        let sorted: Vec<Option<Item>> = stream::iter(sorting).buffered(PARALLEL).try_collect().await?;
        let mut threads: Vec<Item> = sorted.into_iter().flatten().collect();
        threads.sort_by_key(|i| (i.place, -i.thread.date_ms));
        Ok(Home { threads, more })
    }

    /// `None` for sent mail that needs nothing.
    async fn sort(&self, thread: ThreadSummary, choices: &Choices) -> Result<Option<Item>> {
        let o = &thread.origin;
        let kind = triage::kind(o, &thread.subject, choices);
        let chosen = choices.thread(&thread);
        let has_me = |list: &[Address]| list.iter().any(|a| self.me.is_me(a));
        let may_need = chosen != Some(false)
            && if o.mine {
                let age = chrono::Utc::now().timestamp_millis() - thread.date_ms;
                age < WAIT_DAYS * 86_400_000 && o.to.iter().any(|a| !self.me.is_me(a))
            } else {
                // With only a copy, the question is for someone else.
                thread.in_inbox && (chosen == Some(true) || (kind == Place::Person && (has_me(&o.to) || !has_me(&o.cc))))
            };
        let mut ask = None;
        if may_need {
            ask = match self.message(&thread.last_message_id).await {
                Ok(m) => triage::find_ask(&triage::own_text(&m)),
                Err(e @ (Error::SignedOut(_) | Error::Network(_))) => return Err(e),
                Err(_) => triage::find_ask(&thread.snippet),
            };
        }
        let place = match (&ask, o.mine) {
            (Some(_), true) => Place::Waiting,
            (Some(_), false) => Place::Reply,
            (None, false) if chosen == Some(true) && thread.in_inbox => Place::Reply,
            _ if thread.in_inbox => kind,
            _ => return Ok(None),
        };
        let sender = o.from.as_ref().map(triage::sender);
        let other = o.to.iter().find(|a| !self.me.is_me(a));
        let person = if place == Place::Waiting { other } else { o.from.as_ref().or(other) }.map(|a| a.email.clone());
        Ok(Some(Item { thread, place, ask, sender, person }))
    }

    /// Reading a thread's headers costs 40 of the 6,000 quota units a minute, so
    /// only do it when the thread has changed.
    async fn summary(&self, listed: &Value, in_trash: bool) -> Result<Option<ThreadSummary>> {
        let thread = id(listed["id"].as_str().unwrap_or(""))?.to_string();
        let history = listed["historyId"].as_str().unwrap_or("").to_string();
        let key = (thread, in_trash);
        let reading = self.memory.lock().unwrap().reading.entry(key.clone()).or_default().clone();
        let _alone = reading.lock().await;
        if !history.is_empty() {
            if let Some((seen, summary)) = self.memory.lock().unwrap().summaries.get(&key) {
                if *seen == history {
                    return Ok(summary.clone());
                }
            }
        }
        let query = message::SUMMARY_HEADERS
            .map(|h| ("metadataHeaders", h.to_string()))
            .into_iter()
            .chain([("format", "metadata".to_string())])
            .collect();
        let full = self.get(format!("threads/{}", key.0), query).await?;
        let summary = message::parse_summary(&full, in_trash);
        let mut memory = self.memory.lock().unwrap();
        if memory.summaries.len() >= KEEP_SUMMARIES {
            memory.summaries.clear();
            memory.reading.clear();
            memory.single.clear();
        }
        match full["messages"].as_array().map(Vec::as_slice) {
            Some([only]) => memory.single.insert(key.0.clone(), only["id"].as_str().unwrap_or("").into()),
            _ => memory.single.remove(&key.0),
        };
        memory.summaries.insert(key, (history, summary.clone()));
        Ok(summary)
    }

    pub async fn labels(&self) -> Result<Vec<Label>> {
        let found = self.get("labels".into(), vec![]).await?;
        let all = found["labels"].as_array().into_iter().flatten();
        Ok(all.filter(|l| l["type"] == "user").filter_map(label).collect())
    }

    /// Gmail accepts only the colours on its own list, and always both at once.
    /// `None` takes the colour off. Returns the label as Gmail now has it.
    pub async fn set_label_color(&self, label_id: &str, color: Option<LabelColor>) -> Result<Label> {
        let path = format!("labels/{}", id(label_id)?);
        let color = color.map(|c| json!({"textColor": c.text, "backgroundColor": c.background}));
        let payload = Payload::Patch(json!({"color": color}));
        let answer = parse(&self.transport.call(Request { path, query: vec![], payload }).await?)?;
        label(&answer).ok_or_else(|| Error::Api("The mail service did not confirm the new color".into()))
    }

    pub async fn create_label(&self, name: &str, kind: LabelKind) -> Result<Label> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::invalid("Give the label a name"));
        }
        let mut body = json!({"name": name, "labelListVisibility": "labelShow", "messageListVisibility": "show"});
        if kind != LabelKind::Label {
            body["kind"] = json!(kind); // Gmail does not know this field.
        }
        let payload = Payload::Post(body);
        let answer = parse(&self.transport.call(Request { path: "labels".into(), query: vec![], payload }).await?)?;
        label(&answer).ok_or_else(|| Error::Api("The mail service did not confirm the new label".into()))
    }

    pub async fn inbox_counts(&self) -> Result<Counts> {
        let label = self.get("labels/INBOX".into(), vec![]).await?;
        let count = |key: &str| label[key].as_u64().unwrap_or(0);
        Ok(Counts { unread: count("threadsUnread"), total: count("threadsTotal") })
    }

    pub async fn thread(&self, thread_id: &str, in_trash: bool) -> Result<Thread> {
        let path = format!("threads/{}", id(thread_id)?);
        // Reading one message costs half of reading a conversation.
        let single = self.memory.lock().unwrap().single.get(thread_id).cloned();
        let v = match single {
            Some(only) => {
                let m = self.get(format!("messages/{}", id(&only)?), vec![("format", "full".into())]).await?;
                json!({"id": thread_id, "messages": [m]})
            }
            None => self.get(path, vec![("format", "full".into())]).await?,
        };
        let thread = message::parse_thread(&v, in_trash);
        for m in &thread.messages {
            self.remember(m.clone());
        }
        Ok(thread)
    }

    fn remember(&self, m: Message) -> Arc<Message> {
        let m = Arc::new(m);
        let mut memory = self.memory.lock().unwrap();
        if memory.messages.insert(m.id.clone(), m.clone()).is_none() {
            memory.order.push_back(m.id.clone());
            if memory.order.len() > KEEP_MESSAGES {
                if let Some(oldest) = memory.order.pop_front() {
                    memory.messages.remove(&oldest);
                }
            }
        }
        m
    }

    pub async fn message(&self, message_id: &str) -> Result<Arc<Message>> {
        {
            let memory = self.memory.lock().unwrap();
            if let Some(m) = memory.drafts.get(message_id).or_else(|| memory.messages.get(message_id)) {
                return Ok(m.clone());
            }
        }
        let path = format!("messages/{}", id(message_id)?);
        let v = self.get(path, vec![("format", "full".into())]).await?;
        Ok(self.remember(message::parse_message(&v)))
    }

    pub async fn attachment(&self, message_id: &str, part_id: &str) -> Result<(Attachment, Vec<u8>)> {
        let m = self.message(message_id).await?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.part_id == part_id)
            .ok_or_else(|| Error::invalid("That attachment is no longer there"))?;
        if let Some(data) = &a.data {
            return Ok((a.clone(), data.clone()));
        }
        let key = (message_id.to_string(), part_id.to_string());
        if let Some(data) = self.memory.lock().unwrap().files.get(&key) {
            return Ok((a.clone(), data.to_vec()));
        }
        let gmail_id = a.gmail_id.as_deref().unwrap_or("");
        let path = format!("messages/{}/attachments/{}", id(message_id)?, id(gmail_id)?);
        let v = self.get(path, vec![]).await?;
        let data = B64
            .decode(v["data"].as_str().unwrap_or(""))
            .map_err(|_| Error::Api("The attachment arrived damaged".into()))?;
        let mut memory = self.memory.lock().unwrap();
        if memory.files.values().map(|f| f.len()).sum::<usize>() + data.len() > KEEP_FILES {
            memory.files.clear();
        }
        memory.files.insert(key, Arc::new(data.clone()));
        Ok((a.clone(), data))
    }

    /// `last_message` is the one a star or "unread" is put on, as Gmail does.
    pub async fn act(&self, action: &Action, thread_id: &str, last_message: &str) -> Result<()> {
        let thread = format!("threads/{}", id(thread_id)?);
        let labels = |add: &[&str], remove: &[&str]| json!({"addLabelIds": add, "removeLabelIds": remove});
        match action {
            Action::Label { add, remove } => {
                self.post(format!("{thread}/modify"), json!({"addLabelIds": add, "removeLabelIds": remove})).await
            }
            Action::Archive => self.post(format!("{thread}/modify"), labels(&[], &["INBOX"])).await,
            Action::MoveToInbox => self.post(format!("{thread}/modify"), labels(&["INBOX"], &["SPAM"])).await,
            Action::MarkRead => self.post(format!("{thread}/modify"), labels(&[], &["UNREAD"])).await,
            Action::Unstar => self.post(format!("{thread}/modify"), labels(&[], &["STARRED"])).await,
            Action::Star => self.post(format!("messages/{}/modify", id(last_message)?), labels(&["STARRED"], &[])).await,
            Action::MarkUnread => self.post(format!("messages/{}/modify", id(last_message)?), labels(&["UNREAD"], &[])).await,
            Action::Trash => self.post(format!("{thread}/trash"), json!({})).await,
            Action::Untrash => self.post(format!("{thread}/untrash"), json!({})).await,
        }
    }

    pub async fn template(&self, mode: Mode, source: Option<&str>) -> Result<Template> {
        let source = match source {
            Some(s) => Some(self.message(s).await?),
            None => None,
        };
        Ok(compose::template(mode, source.as_deref(), &self.me))
    }

    /// Turns the compose box into a message. Nothing is sent or stored yet.
    pub async fn prepare(&self, draft: &Draft, mut files: Vec<File>, photos: Vec<EditorImage>, stage: Stage) -> Result<Outgoing> {
        let source = match (&draft.source_id, draft.mode) {
            (Some(s), Mode::Reply | Mode::ReplyAll | Mode::Forward | Mode::Draft) => Some(self.message(s).await?),
            _ => None,
        };
        let mut inline = Vec::new();
        if let Some(m) = &source {
            if draft.quote {
                for cid in compose::quote(draft.mode, m).1 {
                    if let Some(a) = m.inline_part(&cid) {
                        let (a, data) = self.attachment(&m.id, &a.part_id).await?;
                        inline.push(InlineFile { cid, mime: a.mime, data });
                    }
                }
            }
            for part in &draft.source_parts {
                let (a, data) = self.attachment(&m.id, part).await?;
                files.push(File { name: a.filename, mime: a.mime, data });
            }
        }
        compose::build(draft, source.as_deref(), Parts { files, quoted: inline, photos }, &self.me, stage)
    }

    /// Stores the message in Gmail's Drafts, replacing `draft_id` if given.
    pub async fn save_draft(&self, message: Outgoing, draft_id: Option<&str>) -> Result<SavedDraft> {
        self.grows(&message);
        let metadata = match message.thread_id {
            Some(t) => json!({"message": {"threadId": t}}),
            None => json!({"message": {}}),
        };
        let store = |path: String| {
            let payload = Payload::Draft { metadata: metadata.clone(), raw: message.raw.clone() };
            self.transport.call(Request { path, query: vec![], payload })
        };
        let answer = match draft_id {
            Some(d) => match store(format!("drafts/{}", id(d)?)).await {
                // Deleted somewhere else, but still being written here.
                Err(Error::Api(m)) if m.to_ascii_lowercase().contains("not found") => store("drafts".into()).await,
                other => other,
            },
            None => store("drafts".into()).await,
        };
        let v = parse(&answer?)?;
        let text = |v: &Value| v.as_str().map(String::from);
        match (text(&v["id"]), text(&v["message"]["id"])) {
            (Some(id), Some(message_id)) => Ok(SavedDraft { id, message_id }),
            _ => Err(Error::Api("The mail service did not confirm the draft".into())),
        }
    }

    pub async fn delete_draft(&self, draft_id: &str) -> Result<()> {
        let path = format!("drafts/{}", id(draft_id)?);
        self.transport.call(Request { path, query: vec![], payload: Payload::Delete }).await.map(|_| ())
    }

    /// Gmail names drafts separately from their messages.
    async fn find_draft(&self, message_id: &str) -> Result<SavedDraft> {
        let mut page: Option<String> = None;
        loop {
            let mut query = vec![("maxResults", "500".to_string())];
            query.extend(page.take().map(|p| ("pageToken", p)));
            let v = self.get("drafts".into(), query).await?;
            let mut all = v["drafts"].as_array().into_iter().flatten();
            if let Some(d) = all.find(|d| d["message"]["id"] == message_id) {
                let id = d["id"].as_str().unwrap_or("").to_string();
                return Ok(SavedDraft { id, message_id: message_id.into() });
            }
            page = v["nextPageToken"].as_str().map(String::from);
            if page.is_none() {
                return Err(Error::invalid("This draft has changed or was sent. Refresh to see it as it is now."));
            }
        }
    }

    /// Fetches everything in a draft at once: the first save replaces it.
    pub async fn open_draft(&self, message_id: &str) -> Result<OpenedDraft> {
        let saved = self.find_draft(id(message_id)?).await?;
        let v = self.get(format!("messages/{message_id}"), vec![("format", "full".into())]).await?;
        let mut m = message::parse_message(&v);
        let (head, tail) = html::split_quote(&m.html);
        let (mut files, mut photos) = (Vec::new(), Vec::new());
        self.remember(m.clone());
        for a in &mut m.attachments {
            let (_, data) = self.attachment(message_id, &a.part_id).await?;
            match &a.content_id {
                Some(cid) if a.inline => {
                    if head.contains(&format!("cid:{cid}")) {
                        photos.push(InlineFile { cid: cid.clone(), mime: a.mime.clone(), data: data.clone() });
                    }
                    a.data = Some(data);
                }
                _ => files.push(File { name: a.filename.clone(), mime: a.mime.clone(), data }),
            }
        }
        let message = Arc::new(m);
        self.memory.lock().unwrap().drafts.insert(message_id.into(), message.clone());
        let loses_formatting = html::loses_formatting(&head);
        Ok(OpenedDraft { saved, message, html: head, has_quote: tail.is_some(), loses_formatting, files, photos })
    }

    pub async fn send(&self, message: Outgoing) -> Result<()> {
        self.grows(&message);
        let metadata = match message.thread_id {
            Some(t) => json!({"threadId": t}),
            None => json!({}),
        };
        self.transport
            .call(Request {
                path: "messages/send".into(),
                query: vec![],
                payload: Payload::Send { metadata, raw: message.raw },
            })
            .await
            .map(|_| ())
    }

    /// The conversation this goes into no longer has a single message.
    fn grows(&self, message: &Outgoing) {
        if let Some(thread) = &message.thread_id {
            self.memory.lock().unwrap().single.remove(thread.as_str());
        }
    }

    /// The quoted original, for showing under the compose box.
    pub async fn quoted(&self, mode: Mode, message_id: &str) -> Result<(Arc<Message>, String)> {
        let m = self.message(message_id).await?;
        let html = compose::quote(mode, &m).0;
        Ok((m, html))
    }

    pub async fn body(&self, message_id: &str) -> Result<(Arc<Message>, String)> {
        let m = self.message(message_id).await?;
        let body = if m.html.is_empty() { html::from_text(&m.text) } else { m.html.clone() };
        Ok((m, body))
    }
}

fn label(l: &Value) -> Option<Label> {
    let text = |v: &Value| v.as_str().map(String::from);
    Some(Label {
        id: text(&l["id"])?,
        name: text(&l["name"])?,
        text_color: text(&l["color"]["textColor"]),
        background_color: text(&l["color"]["backgroundColor"]),
        in_sidebar: l["labelListVisibility"] != "labelHide",
        in_list: l["messageListVisibility"] != "hide",
        kind: serde_json::from_value(l["kind"].clone()).unwrap_or_default(),
    })
}

fn signatures(settings: &Value) -> HashMap<String, String> {
    let all = settings["sendAs"].as_array().into_iter().flatten();
    all.filter_map(|s| {
        let html = html::clean_editor(s["signature"].as_str()?, |_| None);
        (!html::to_text(&html).is_empty()).then(|| Some((s["sendAsEmail"].as_str()?.to_string(), html)))?
    })
    .collect()
}

fn send_as(settings: &Value, email: &str) -> Vec<Address> {
    let mut list: Vec<(bool, Address)> = settings["sendAs"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|s| {
            s["isPrimary"].as_bool() == Some(true)
                || s["verificationStatus"].as_str().is_none_or(|v| v == "accepted")
        })
        .filter_map(|s| {
            let address = Address::new(s["displayName"].as_str().unwrap_or(""), s["sendAsEmail"].as_str()?);
            Some((s["isDefault"].as_bool() == Some(true), address))
        })
        .collect();
    list.sort_by_key(|(default, _)| !default);
    let mut list: Vec<Address> = list.into_iter().map(|(_, a)| a).collect();
    if list.is_empty() {
        list.push(Address::new("", email));
    }
    list
}

fn parse(body: &[u8]) -> Result<Value> {
    serde_json::from_slice(body).map_err(|_| Error::Api("The mail service sent an answer the app cannot read".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::MockTransport;
    use async_trait::async_trait;
    use std::sync::atomic::{AtomicUsize, Ordering};

    async fn client() -> Client {
        Client::connect(Box::new(MockTransport::new())).await.unwrap()
    }

    async fn find(c: &Client, search: &str) -> ThreadSummary {
        let page = c.list(View::All, search, None).await.unwrap();
        page.threads.into_iter().next().unwrap_or_else(|| panic!("no result for {search}"))
    }

    #[tokio::test]
    async fn pages_through_the_whole_inbox_without_repeats() {
        let c = client().await;
        let mut ids = Vec::new();
        let mut next = None;
        loop {
            let page = c.list(View::Inbox, "", next).await.unwrap();
            ids.extend(page.threads.into_iter().map(|t| t.id));
            next = page.next;
            if next.is_none() {
                break;
            }
        }
        assert!(ids.len() > PAGE_SIZE);
        let unique: std::collections::HashSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ids.len());
    }

    #[tokio::test]
    async fn searches_with_operators() {
        let c = client().await;
        for q in ["from:priya", "subject:invoice", "is:unread", "has:attachment"] {
            assert!(!c.list(View::Inbox, q, None).await.unwrap().threads.is_empty(), "{q}");
        }
        assert!(c.list(View::Inbox, "from:nobody-at-all", None).await.unwrap().threads.is_empty());
    }

    #[tokio::test]
    async fn actions_change_what_the_next_list_shows() {
        let c = client().await;
        let t = c.list(View::Inbox, "is:unread", None).await.unwrap().threads.remove(0);
        let before = c.inbox_counts().await.unwrap();
        c.act(&Action::MarkRead, &t.id, &t.last_message_id).await.unwrap();
        assert_eq!(c.inbox_counts().await.unwrap(), Counts { unread: before.unread - 1, ..before });
        c.act(&Action::Star, &t.id, &t.last_message_id).await.unwrap();
        let listed = |v: View| { let (c, id) = (&c, t.id.clone()); async move {
            c.list(v, "", None).await.unwrap().threads.into_iter().find(|x| x.id == id)
        }};
        let now = listed(View::Inbox).await.unwrap();
        assert!(now.starred && !now.unread, "the kept summary is replaced when the thread changes");
        c.act(&Action::Archive, &t.id, &t.last_message_id).await.unwrap();
        assert!(listed(View::Inbox).await.is_none() && listed(View::Starred).await.is_some());
        c.act(&Action::Trash, &t.id, &t.last_message_id).await.unwrap();
        assert!(listed(View::Starred).await.is_none() && listed(View::Trash).await.is_some());
        c.act(&Action::Untrash, &t.id, &t.last_message_id).await.unwrap();
        c.act(&Action::MoveToInbox, &t.id, &t.last_message_id).await.unwrap();
        assert!(listed(View::Inbox).await.is_some());
    }

    #[tokio::test]
    async fn a_day_is_counted_but_only_its_first_mail_is_read() {
        let c = client().await;
        let now = chrono::Utc::now().timestamp();
        let all = c.peek(&format!("after:0 before:{} -in:sent -in:drafts", now + 60), 3).await.unwrap();
        assert_eq!(all.threads.len(), 3);
        assert!(all.total > 3);
        assert!(all.threads.iter().all(|t| !t.only_draft));
        // The parts add up, except for conversations with mail on both sides.
        let middle = now - 3 * 86_400;
        let old = c.peek(&format!("after:0 before:{middle} -in:sent -in:drafts"), 3).await.unwrap();
        let new = c.peek(&format!("after:{} before:{} -in:sent -in:drafts", middle - 1, now + 60), 3).await.unwrap();
        assert!(old.total > 0 && new.total > 0 && old.total < all.total && new.total < all.total);
        assert!(old.total + new.total >= all.total);
        let none = c.peek(&format!("after:{} before:{}", now + 60, now + 120), 3).await.unwrap();
        assert!(none.threads.is_empty() && none.total == 0 && !none.more);
    }

    #[tokio::test]
    async fn outlook_mail_is_in_one_folder() {
        let c = Client::connect(Box::new(MockTransport::outlook())).await.unwrap();
        assert_eq!(c.me.email, "sam.reed@outlook.example");
        let labels = c.labels().await.unwrap();
        let by_name = |name: &str| labels.iter().find(|l| l.name == name).unwrap().clone();
        let (house, trips, family) = (by_name("House"), by_name("Trips"), by_name("Family"));
        assert_eq!((house.kind, family.kind), (LabelKind::Folder, LabelKind::Category));
        let act = |add: &str, t: ThreadSummary| { let (c, add) = (&c, vec![add.to_string()]); async move {
            c.act(&Action::Label { add, remove: vec![] }, &t.id, &t.last_message_id).await.unwrap();
        }};
        let lunch = || async { find(&c, "subject:lunch in:anywhere").await };

        act(&house.id, lunch().await).await;
        let t = lunch().await;
        assert!(t.labels.contains(&house.id) && t.labels.contains(&family.id) && !t.in_inbox, "categories stay");
        act(&trips.id, t).await;
        let t = lunch().await;
        assert!(t.labels.contains(&trips.id) && !t.labels.contains(&house.id));
        act("INBOX", t).await;
        let t = lunch().await;
        assert!(t.in_inbox && !t.labels.contains(&trips.id));

        let new = c.create_label("Garden", LabelKind::Folder).await.unwrap();
        assert_eq!(new.kind, LabelKind::Folder);
        act(&new.id, t).await;
        assert!(!lunch().await.in_inbox);
        let gmail = client().await.list(View::All, "", None).await.unwrap().threads;
        let outlook = c.list(View::All, "", None).await.unwrap().threads;
        assert!(outlook.iter().all(|t| gmail.iter().all(|g| g.id != t.id)), "IDs tell the mailboxes apart");
    }

    #[tokio::test]
    async fn labels_are_listed_put_on_and_taken_off() {
        let c = client().await;
        let labels = c.labels().await.unwrap();
        assert!(labels.iter().all(|l| l.id != "INBOX"), "only the user's own");
        let by_name = |name: &str| labels.iter().find(|l| l.name == name).unwrap().id.clone();
        let (travel, repairs) = (by_name("Travel"), by_name("Home/Repairs"));

        let t = find(&c, "from:priya").await;
        assert!(t.labels.contains(&travel) && !t.labels.contains(&repairs));
        let change = Action::Label { add: vec![repairs.clone()], remove: vec![travel.clone()] };
        c.act(&change, &t.id, &t.last_message_id).await.unwrap();

        let now = find(&c, "from:priya").await;
        assert!(now.labels.contains(&repairs) && !now.labels.contains(&travel));
        assert!(now.in_inbox && now.unread == t.unread, "nothing else changes");
        let shows = |label: String| { let (c, id) = (&c, t.id.clone()); async move {
            c.list(View::Label(label), "", None).await.unwrap().threads.iter().any(|x| x.id == id)
        }};
        assert!(shows(repairs).await && !shows(travel).await);

        let wrong = Action::Label { add: vec!["Label_gone".into()], remove: vec![] };
        assert!(c.act(&wrong, &t.id, &t.last_message_id).await.is_err());
    }

    #[tokio::test]
    async fn a_label_can_be_recolored_and_cleared() {
        let c = client().await;
        let color = |text: &str, background: &str| Some(LabelColor { text: text.into(), background: background.into() });
        let now = c.set_label_color("Label_3", color("#ffffff", "#0d3472")).await.unwrap();
        assert_eq!((now.name.as_str(), now.background_color.as_deref()), ("Home", Some("#0d3472")));
        let listed = || async { c.labels().await.unwrap().into_iter().find(|l| l.id == "Label_3").unwrap() };
        assert_eq!(listed().await, now);
        assert_eq!(c.set_label_color("Label_3", None).await.unwrap().background_color, None);
        assert_eq!(listed().await.text_color, None);
        assert!(c.set_label_color("Label_3", color("#ffffff", "#123456")).await.is_err(), "not on Gmail's list");
        assert!(c.set_label_color("../x", None).await.is_err());
    }

    #[test]
    fn reads_views_and_actions_as_the_interface_sends_them() {
        let view: View = serde_json::from_value(json!({"label": "Label_1"})).unwrap();
        assert_eq!(view, View::Label("Label_1".into()));
        assert_eq!(serde_json::from_value::<View>(json!("inbox")).unwrap(), View::Inbox);
        let action: Action = serde_json::from_value(json!({"label": {"add": ["a"], "remove": []}})).unwrap();
        assert_eq!(action, Action::Label { add: vec!["a".into()], remove: vec![] });
    }

    #[tokio::test]
    async fn a_reply_lands_in_the_same_conversation() {
        let c = client().await;
        let t = find(&c, "from:priya").await;
        let thread = c.thread(&t.id, false).await.unwrap();
        let last = thread.messages.last().unwrap();
        let template = c.template(Mode::ReplyAll, Some(&last.id)).await.unwrap();
        let draft = Draft {
            mode: Mode::ReplyAll, source_id: Some(last.id.clone()), from: template.from, to: template.to, cc: template.cc,
            bcc: String::new(), subject: template.subject, html: "On my way".into(), quote: true, source_parts: vec![],
        };
        c.send(c.prepare(&draft, vec![], vec![], Stage::Sending).await.unwrap()).await.unwrap();
        let after = c.thread(&t.id, false).await.unwrap();
        assert_eq!(after.messages.len(), thread.messages.len() + 1);
        let sent = after.messages.last().unwrap();
        assert_eq!(sent.in_reply_to, [last.message_id.clone().unwrap()]);
        assert!(sent.html.contains("On my way") && sent.has_label("SENT"));
    }

    #[tokio::test]
    async fn a_forward_carries_files_and_inline_images() {
        let c = client().await;
        let t = find(&c, "has:attachment subject:invoice").await;
        let m = c.thread(&t.id, false).await.unwrap().messages.remove(0);
        let parts: Vec<_> = m.attachments.iter().filter(|a| !a.inline).map(|a| a.part_id.clone()).collect();
        assert!(!parts.is_empty());
        let draft = Draft {
            mode: Mode::Forward, source_id: Some(m.id.clone()), from: c.me.email.clone(), to: "ann@example.com".into(),
            cc: String::new(), bcc: String::new(), subject: "Fwd: invoice".into(), html: String::new(), quote: true, source_parts: parts,
        };
        let out = c.prepare(&draft, vec![], vec![], Stage::Sending).await.unwrap();
        let sent = message::parse_message(&json!({"payload": crate::mock::payload_from_raw(&out.raw)}));
        assert_eq!(sent.attachments.len(), m.attachments.len());
        for a in &sent.attachments {
            let (_, original) = c.attachment(&m.id, &m.attachments.iter().find(|o| o.mime == a.mime).unwrap().part_id).await.unwrap();
            assert_eq!(a.data.as_ref(), Some(&original));
        }
    }

    #[tokio::test]
    async fn a_draft_is_saved_replaced_reopened_and_deleted() {
        let c = client().await;
        let t = find(&c, "has:attachment subject:invoice").await;
        let last = c.thread(&t.id, false).await.unwrap().messages.pop().unwrap();
        let mut draft = Draft {
            mode: Mode::Reply, source_id: Some(last.id.clone()), from: c.me.email.clone(), to: "bill".into(), cc: String::new(),
            bcc: String::new(), subject: "Re: Your invoice for December".into(), html: "First".into(), quote: true, source_parts: vec![],
        };
        let file = || vec![File { name: "a.txt".into(), mime: "text/plain".into(), data: b"hello".to_vec() }];
        let first = c.save_draft(c.prepare(&draft, file(), vec![], Stage::Saving).await.unwrap(), None).await.unwrap();
        draft.html = "Second".into();
        let second = c.save_draft(c.prepare(&draft, file(), vec![], Stage::Saving).await.unwrap(), Some(&first.id)).await.unwrap();
        assert!(first.id == second.id && first.message_id != second.message_id);
        let drafts = c.list(View::Drafts, "", None).await.unwrap().threads;
        assert_eq!(drafts.iter().filter(|d| d.id == t.id).count(), 1, "one draft, in the conversation it answers");
        assert!(c.open_draft(&first.message_id).await.is_err(), "the replaced one is gone");

        let opened = c.open_draft(&second.message_id).await.unwrap();
        assert_eq!((opened.html.as_str(), opened.has_quote, opened.saved.id.as_str()), ("Second", true, first.id.as_str()));
        assert_eq!((opened.files.len(), opened.files[0].data.as_slice()), (1, &b"hello"[..]));
        // Two saves later the original message is long gone, but not its quoted image.
        draft = Draft { mode: Mode::Draft, source_id: Some(second.message_id.clone()), html: "Third".into(), to: "a@example.com".into(), ..draft };
        let mut now = opened.saved;
        for _ in 0..2 {
            now = c.save_draft(c.prepare(&draft, opened_files(&opened.files), vec![], Stage::Saving).await.unwrap(), Some(&now.id)).await.unwrap();
        }
        let m = c.message(&now.message_id).await.unwrap();
        assert_eq!((m.thread_id.as_str(), m.attachments.len()), (t.id.as_str(), 2));
        assert!(m.html.contains("Third") && m.html.contains("cid:logo@northwind") && m.html.matches("wrote:").count() == 1);

        c.delete_draft(&now.id).await.unwrap();
        assert!(c.list(View::Drafts, "", None).await.unwrap().threads.iter().all(|d| d.id != t.id));
        let again = c.save_draft(c.prepare(&draft, vec![], vec![], Stage::Saving).await.unwrap(), Some(&now.id)).await.unwrap();
        assert_ne!(again.id, now.id, "deleted elsewhere: what is being written is kept as a new draft");
    }

    fn opened_files(files: &[File]) -> Vec<File> {
        files.iter().map(|f| File { name: f.name.clone(), mime: f.mime.clone(), data: f.data.clone() }).collect()
    }

    #[tokio::test]
    async fn odd_ids_never_reach_the_address() {
        let c = client().await;
        for bad in ["", "../profile", "a/b", "a?b", "a b"] {
            assert!(c.thread(bad, false).await.is_err());
            assert!(c.act(&Action::Trash, bad, "x").await.is_err());
        }
    }

    struct Counting(MockTransport, Arc<AtomicUsize>);

    #[async_trait]
    impl Transport for Counting {
        async fn call(&self, r: Request) -> Result<Vec<u8>> {
            self.1.fetch_add(1, Ordering::SeqCst);
            self.0.call(r).await
        }
    }

    #[tokio::test]
    async fn home_sorts_by_what_mail_needs() {
        let c = client().await;
        let mut choices = Choices::default();
        let home = c.home(&choices).await.unwrap();
        let of = |h: &Home, p: Place| h.threads.iter().filter(|i| i.place == p).map(|i| i.thread.subject.clone()).collect::<Vec<_>>();
        assert_eq!(of(&home, Place::Reply), ["Lake weekend: who is driving?", "Déjeuner mardi?"]);
        assert_eq!(home.threads[0].ask.as_deref(), Some("Sam, are you in?"));
        assert_eq!(of(&home, Place::Waiting), ["Bike for sale"]);
        assert_eq!(of(&home, Place::Bill), ["Your invoice for December"]);
        assert!(of(&home, Place::News)[0].starts_with("Winter sale"));
        assert!(home.more && !of(&home, Place::Person).is_empty() && !of(&home, Place::Update).is_empty());
        assert!(home.threads.iter().all(|i| i.thread.subject != "Gift ideas" && i.thread.subject != "You have won"));

        // Moved by hand, either way.
        let lake = &home.threads[0].thread;
        choices.set_thread(&lake.id, &lake.last_message_id, Some(false));
        let bill = home.threads.iter().find(|i| i.place == Place::Bill).unwrap().thread.clone();
        choices.set_thread(&bill.id, &bill.last_message_id, Some(true));
        choices.set_sender("news@trailtent.example", Some(Place::Update));
        let home = c.home(&choices).await.unwrap();
        assert_eq!(of(&home, Place::Reply), ["Your invoice for December", "Déjeuner mardi?"]);
        assert!(of(&home, Place::Person).contains(&lake.subject) && of(&home, Place::News).is_empty());

        // Answered without a question of my own: nothing is open any more.
        let me = c.me.send_as[0].email.clone();
        let dejeuner = find(&c, "from:renee").await;
        let draft = Draft { mode: Mode::Reply, source_id: Some(dejeuner.last_message_id), from: me, to: "renee@example.com".into(),
            subject: "Re: Déjeuner mardi?".into(), html: "Oui, avec plaisir.".into(), quote: true, cc: String::new(), bcc: String::new(), source_parts: vec![] };
        c.send(c.prepare(&draft, vec![], vec![], Stage::Sending).await.unwrap()).await.unwrap();
        let home = c.home(&choices).await.unwrap();
        assert!(of(&home, Place::Person).contains(&"Déjeuner mardi?".to_string()) && !of(&home, Place::Waiting).contains(&"Déjeuner mardi?".to_string()));
    }

    #[tokio::test]
    async fn an_unchanged_home_costs_two_requests() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Client::connect(Box::new(Counting(MockTransport::new(), calls.clone()))).await.unwrap();
        c.home(&Choices::default()).await.unwrap();
        let before = calls.load(Ordering::SeqCst);
        assert!(before < 130, "{before}");
        c.home(&Choices::default()).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), before + 2);
    }

    struct Costing(MockTransport, Arc<AtomicUsize>);

    #[async_trait]
    impl Transport for Costing {
        async fn call(&self, r: Request) -> Result<Vec<u8>> {
            self.1.fetch_add(crate::budget::cost(&r) as usize, Ordering::SeqCst);
            tokio::task::yield_now().await; // Lets others in, as a network does.
            self.0.call(r).await
        }
    }

    #[tokio::test]
    async fn working_through_mail_stays_affordable() {
        let spent = Arc::new(AtomicUsize::new(0));
        let c = Client::connect(Box::new(Costing(MockTransport::new(), spent.clone()))).await.unwrap();
        let choices = Choices::default();
        let (home, list) = tokio::join!(c.home(&choices), c.list(View::Inbox, "", None));
        home.unwrap();
        let start = spent.swap(0, Ordering::SeqCst);
        let list = list.unwrap().threads;
        for t in &list {
            let thread = c.thread(&t.id, false).await.unwrap();
            assert_eq!((thread.id.as_str(), thread.messages.len()), (t.id.as_str(), t.message_count));
            c.act(&Action::MarkRead, &t.id, &t.last_message_id).await.unwrap();
            c.act(&Action::Trash, &t.id, &t.last_message_id).await.unwrap();
        }
        let each = spent.load(Ordering::SeqCst) / list.len();
        println!("starting costs {start}, each mail {each}");
        assert!(start < 5400 && each < 100, "starting costs {start}, each mail {each}");
    }

    #[tokio::test]
    async fn an_answer_to_a_single_mail_shows() {
        let c = client().await;
        let t = find(&c, "from:renee").await;
        assert_eq!(c.thread(&t.id, false).await.unwrap().messages.len(), 1);
        let draft = Draft { mode: Mode::Reply, source_id: Some(t.last_message_id), from: c.me.send_as[0].email.clone(), to: "renee@example.com".into(),
            subject: "Re: Déjeuner mardi?".into(), html: "Oui.".into(), quote: false, cc: String::new(), bcc: String::new(), source_parts: vec![] };
        c.send(c.prepare(&draft, vec![], vec![], Stage::Sending).await.unwrap()).await.unwrap();
        assert_eq!(c.thread(&t.id, false).await.unwrap().messages.len(), 2);
    }

    #[tokio::test]
    async fn refreshing_an_unchanged_list_costs_one_request() {
        let calls = Arc::new(AtomicUsize::new(0));
        let c = Client::connect(Box::new(Counting(MockTransport::new(), calls.clone()))).await.unwrap();
        c.list(View::Inbox, "", None).await.unwrap();
        let before = calls.load(Ordering::SeqCst);
        c.list(View::Inbox, "", None).await.unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), before + 1);
    }

    #[test]
    fn only_confirmed_addresses_can_send() {
        let v = json!({"sendAs": [
            {"sendAsEmail": "a@x.com", "displayName": "A", "isPrimary": true},
            {"sendAsEmail": "b@x.com", "verificationStatus": "pending"},
            {"sendAsEmail": "c@x.com", "verificationStatus": "accepted", "isDefault": true},
        ]});
        let emails: Vec<_> = send_as(&v, "a@x.com").into_iter().map(|a| a.email).collect();
        assert_eq!(emails, ["c@x.com", "a@x.com"]);
        assert_eq!(send_as(&json!({}), "a@x.com").len(), 1);
    }

    #[tokio::test]
    async fn a_new_label_can_be_used_at_once() {
        let c = client().await;
        let made = c.create_label(" Garden ", LabelKind::Label).await.unwrap();
        assert_eq!(made.name, "Garden");
        assert!(c.labels().await.unwrap().contains(&made));
        assert!(c.create_label("garden", LabelKind::Label).await.is_err(), "the name is taken");
        assert!(c.create_label(" ", LabelKind::Label).await.is_err());
        let t = c.list(View::Inbox, "", None).await.unwrap().threads.remove(0);
        c.act(&Action::Label { add: vec![made.id.clone()], remove: vec![] }, &t.id, &t.last_message_id).await.unwrap();
        assert_eq!(c.list(View::Label(made.id), "", None).await.unwrap().threads[0].id, t.id);
    }

    #[tokio::test]
    async fn archiving_while_paging_skips_nothing() {
        let c = client().await;
        let total = c.inbox_counts().await.unwrap().total as usize;
        let mut seen = std::collections::HashSet::new();
        let mut page = None;
        loop {
            let found = c.list(View::Inbox, "", page).await.unwrap();
            for t in found.threads {
                c.act(&Action::Archive, &t.id, &t.last_message_id).await.unwrap();
                seen.insert(t.id);
            }
            page = found.next;
            if page.is_none() {
                break;
            }
        }
        assert_eq!(seen.len(), total);
        assert_eq!(c.inbox_counts().await.unwrap().total, 0);
    }
}
