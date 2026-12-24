//! What the app can do with a mailbox.

use crate::address::Address;
use crate::compose::{self, Draft, File, Identity, InlineFile, Mode, Outgoing, Template};
use crate::html;
use crate::message::{self, Attachment, Message, Thread, ThreadSummary, B64};
use crate::transport::{Payload, Request, Transport};
use crate::{Error, Result};
use base64::Engine;
use futures::stream::{self, StreamExt, TryStreamExt};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

const PAGE_SIZE: usize = 25;
/// Requests at once when filling a page of the list.
const PARALLEL: usize = 8;
const KEEP_SUMMARIES: usize = 2000;
const KEEP_MESSAGES: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum View {
    Inbox,
    Starred,
    Sent,
    All,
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
}

#[derive(Debug, Serialize)]
pub struct Page {
    pub threads: Vec<ThreadSummary>,
    pub next: Option<String>,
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
    messages: HashMap<String, Arc<Message>>,
    order: VecDeque<String>,
}

/// Gmail's IDs are plain letters and digits. Checked because they come back
/// from the interface and become part of an address.
fn id(value: &str) -> Result<&str> {
    let ok = !value.is_empty() && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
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
            .ok_or_else(|| Error::Api("Gmail did not say which account this is".into()))?
            .to_string();
        let settings = get("settings/sendAs").await?;
        let me = Identity { send_as: send_as(&settings, &email), email };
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

    /// Reading a thread's headers costs 40 of the 6,000 quota units a minute, so
    /// only do it when the thread has changed.
    async fn summary(&self, listed: &Value, in_trash: bool) -> Result<Option<ThreadSummary>> {
        let thread = id(listed["id"].as_str().unwrap_or(""))?.to_string();
        let history = listed["historyId"].as_str().unwrap_or("").to_string();
        let key = (thread, in_trash);
        if !history.is_empty() {
            if let Some((seen, summary)) = self.memory.lock().unwrap().summaries.get(&key) {
                if *seen == history {
                    return Ok(summary.clone());
                }
            }
        }
        let query = ["From", "To", "Subject"]
            .map(|h| ("metadataHeaders", h.to_string()))
            .into_iter()
            .chain([("format", "metadata".to_string())])
            .collect();
        let full = self.get(format!("threads/{}", key.0), query).await?;
        let summary = message::parse_summary(&full, in_trash);
        let mut memory = self.memory.lock().unwrap();
        if memory.summaries.len() >= KEEP_SUMMARIES {
            memory.summaries.clear();
        }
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
        label(&answer).ok_or_else(|| Error::Api("Gmail did not confirm the new color".into()))
    }

    pub async fn unread_count(&self) -> Result<u64> {
        let label = self.get("labels/INBOX".into(), vec![]).await?;
        Ok(label["threadsUnread"].as_u64().unwrap_or(0))
    }

    pub async fn thread(&self, thread_id: &str, in_trash: bool) -> Result<Thread> {
        let path = format!("threads/{}", id(thread_id)?);
        let v = self.get(path, vec![("format", "full".into())]).await?;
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
        if let Some(m) = self.memory.lock().unwrap().messages.get(message_id) {
            return Ok(m.clone());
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
        let gmail_id = a.gmail_id.as_deref().unwrap_or("");
        let path = format!("messages/{}/attachments/{}", id(message_id)?, id(gmail_id)?);
        let v = self.get(path, vec![]).await?;
        let data = B64
            .decode(v["data"].as_str().unwrap_or(""))
            .map_err(|_| Error::Api("The attachment arrived damaged".into()))?;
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

    /// Turns the compose box into a finished message. Nothing is sent yet.
    pub async fn prepare(&self, draft: &Draft, mut files: Vec<File>) -> Result<Outgoing> {
        let source = match (&draft.source_id, draft.mode) {
            (Some(s), Mode::Reply | Mode::ReplyAll | Mode::Forward) => Some(self.message(s).await?),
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
        compose::build(draft, source.as_deref(), files, inline, &self.me)
    }

    pub async fn send(&self, message: Outgoing) -> Result<()> {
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
    })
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
    serde_json::from_slice(body).map_err(|_| Error::Api("Gmail sent an answer the app cannot read".into()))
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
        let before = c.unread_count().await.unwrap();
        c.act(&Action::MarkRead, &t.id, &t.last_message_id).await.unwrap();
        assert_eq!(c.unread_count().await.unwrap(), before - 1);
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
        c.send(c.prepare(&draft, vec![]).await.unwrap()).await.unwrap();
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
        let out = c.prepare(&draft, vec![]).await.unwrap();
        let sent = message::parse_message(&json!({"payload": crate::mock::payload_from_raw(&out.raw)}));
        assert_eq!(sent.attachments.len(), m.attachments.len());
        for a in &sent.attachments {
            let (_, original) = c.attachment(&m.id, &m.attachments.iter().find(|o| o.mime == a.mime).unwrap().part_id).await.unwrap();
            assert_eq!(a.data.as_ref(), Some(&original));
        }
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
}
