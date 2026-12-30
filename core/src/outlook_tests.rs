//! `GraphTransport` against a pretend Microsoft that is as strict as the real
//! one is said to be.

use super::*;
use crate::client::{Action, Client, View};
use crate::compose::Outgoing;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const ME: &str = "sam@outlook.example";

#[derive(Default)]
struct Fake {
    mail: Vec<Value>,
    raw: HashMap<String, Vec<u8>>,
    folders: Vec<(&'static str, String, Option<&'static str>)>,
    categories: Vec<(String, String)>,
    log: Vec<String>,
    gone: Vec<String>,
    active: usize,
    most: usize,
    /// Answers to give first, for requests whose line contains the text.
    first: Vec<(&'static str, u16, &'static str)>,
    counter: usize,
}

type World = Arc<Mutex<Fake>>;

fn mime(from: &str, to: &str, subject: &str, body: &str) -> Vec<u8> {
    format!("MIME-Version: 1.0\r\nFrom: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nMessage-ID: <{subject}@x>\r\nAuthentication-Results: mx.google.com; dmarc=pass header.from=example.com\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}").into_bytes()
}

impl Fake {
    fn add(&mut self, conversation: &str, folder: &str, minutes_ago: i64, raw: Vec<u8>) -> String {
        self.counter += 1;
        // With every sign a real ID might hold.
        let id = format!("AAk+m/{:03}==", self.counter);
        let m = crate::message::parse_raw(&raw);
        let person = |a: &Address| json!({"emailAddress": {"name": a.name.clone().unwrap_or(a.email.clone()), "address": a.email}});
        self.mail.push(json!({
            "id": id, "conversationId": conversation, "parentFolderId": folder,
            "receivedDateTime": (Utc::now() - chrono::Duration::minutes(minutes_ago)).to_rfc3339_opts(SecondsFormat::Secs, true),
            "isRead": folder != "F-inbox", "isDraft": folder == "F-drafts", "flag": {"flagStatus": "notFlagged"}, "categories": [],
            "hasAttachments": !m.attachments.is_empty(), "internetMessageId": m.message_id, "subject": m.subject,
            "from": m.from.as_ref().map(person), "toRecipients": m.to.iter().map(person).collect::<Vec<_>>(), "ccRecipients": [],
            "bodyPreview": m.text, "internetMessageHeaders": [{"name": "List-Id", "value": "<x>"}, {"name": "Authentication-Results", "value": "spf=pass"}],
        }));
        self.raw.insert(id.clone(), raw);
        id
    }

    fn find(&mut self, id: &str) -> Option<&mut Value> {
        self.mail.iter_mut().find(|m| m["id"] == id)
    }

    fn known(name: &str) -> &str {
        match name {
            "inbox" => "F-inbox",
            "sentitems" => "F-sent",
            "drafts" => "F-drafts",
            "deleteditems" => "F-trash",
            "junkemail" => "F-junk",
            "archive" => "F-archive",
            "outbox" => "F-outbox",
            other => other,
        }
    }

    fn matches(m: &Value, clause: &str) -> bool {
        let date = |v: &str| v.parse::<DateTime<Utc>>().unwrap();
        let (left, rest) = clause.split_once(' ').unwrap();
        if let Some(c) = clause.strip_prefix("categories/any(c:c eq '") {
            return categories(m).contains(&c.trim_end_matches("')").replace("''", "'"));
        }
        let (op, value) = rest.split_once(' ').unwrap();
        match (left, op) {
            ("receivedDateTime", "le") => received(m) <= date(value),
            ("receivedDateTime", "lt") => received(m) < date(value),
            ("receivedDateTime", "ge") => received(m) >= date(value),
            ("receivedDateTime", "gt") => received(m) > date(value),
            ("conversationId", "eq") => format!("'{}'", text(m, "conversationId")) == value,
            ("isRead", "eq") => m["isRead"] == (value == "true"),
            ("hasAttachments", "eq") => m["hasAttachments"] == (value == "true"),
            ("flag/flagStatus", "eq") => is_starred(m) == (value == "'flagged'"),
            _ => panic!("not in Microsoft's language: {clause}"),
        }
    }

    fn answer(&mut self, method: &str, target: &str, body: &[u8]) -> (u16, Vec<u8>) {
        let url = url::Url::parse("http://x").unwrap().join(target).unwrap();
        assert!(!url.query().unwrap_or("").contains('+'), "a plus is not a space here");
        let query: HashMap<String, String> = url.query_pairs().into_owned().collect();
        let part = |p: &str| url::form_urlencoded::parse(format!("x={}", p.replace('+', "%2B")).as_bytes()).next().unwrap().1.into_owned();
        let path: Vec<String> = url.path_segments().unwrap().map(part).collect();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let line = format!("{method} {}", path[1..].join("|"));
        self.log.push(line.clone());
        if let Some(at) = self.first.iter().position(|(t, ..)| line.contains(t)) {
            let (_, status, text) = self.first.remove(at);
            return (status, text.into());
        }
        let ok = |v: Value| (200, v.to_string().into_bytes());
        let missing = (404, br#"{"error":{"code":"ErrorItemNotFound","message":"The specified object was not found in the store."}}"#.to_vec());
        let sent: Value = serde_json::from_slice(body).unwrap_or_default();
        let raw = || STANDARD.decode(body).unwrap();
        match (method, &path[2..]) {
            ("GET", []) => ok(json!({"displayName": "Sam Reed", "mail": null, "userPrincipalName": ME})),
            ("GET", ["messages"]) => self.list(None, &query),
            ("GET", ["mailFolders", f, "messages"]) => self.list(Some(Self::known(f)), &query),
            ("GET", ["mailFolders"]) => {
                let system = ["F-inbox", "F-sent", "F-drafts", "F-trash", "F-junk", "F-archive", "F-outbox"].map(|f| json!({"id": f, "displayName": f, "childFolderCount": 0}));
                let own = self.folders.iter().filter(|f| f.2.is_none()).map(|f| json!({"id": f.0, "displayName": f.1, "childFolderCount": self.folders.iter().filter(|c| c.2 == Some(f.0)).count()}));
                ok(json!({"value": system.into_iter().chain(own).collect::<Vec<_>>()}))
            }
            ("GET", ["mailFolders", f, "childFolders"]) => ok(json!({"value": self.folders.iter().filter(|c| c.2 == Some(f)).map(|c| json!({"id": c.0, "displayName": c.1, "childFolderCount": 0})).collect::<Vec<_>>()})),
            ("GET", ["mailFolders", f]) if Self::known(f) == *f => missing,
            ("GET", ["mailFolders", f]) => ok(json!({"id": Self::known(f), "totalItemCount": 9, "unreadItemCount": 4})),
            ("POST", ["mailFolders"]) => ok(json!({"id": "F-new", "displayName": sent["displayName"]})),
            ("POST", ["mailFolders", f, "childFolders"]) => ok(json!({"id": format!("F-in-{f}"), "displayName": sent["displayName"]})),
            ("GET", ["outlook", "masterCategories"]) => ok(json!({"value": self.categories.iter().map(|c| json!({"id": format!("id-{}", c.0), "displayName": c.0, "color": c.1})).collect::<Vec<_>>()})),
            ("PATCH", ["outlook", "masterCategories", id]) => {
                let c = self.categories.iter_mut().find(|c| format!("id-{}", c.0) == *id).unwrap();
                c.1 = text(&sent, "color").into();
                ok(json!({}))
            }
            ("POST", ["messages"]) => {
                let raw = raw();
                let parent = crate::message::parse_raw(&raw).in_reply_to.first().cloned();
                let conversation = self.mail.iter().find(|m| m["internetMessageId"].as_str() == parent.as_deref() && parent.is_some()).map(|m| text(m, "conversationId").to_string());
                let id = self.add(&conversation.unwrap_or(format!("new/{}", self.counter)), "F-drafts", 0, raw);
                (201, self.find(&id).unwrap().to_string().into())
            }
            ("POST", ["sendMail"]) => {
                self.add("sent", "F-sent", 0, raw());
                (202, Vec::new())
            }
            ("GET", ["messages", id, "$value"]) => self.raw.get(*id).map_or(missing, |r| (200, r.clone())),
            ("GET", ["messages", id]) => self.find(id).map_or(missing, |m| (200, m.to_string().into())),
            ("PATCH", ["messages", id]) => match self.find(id) {
                Some(m) => {
                    for (k, v) in sent.as_object().unwrap() {
                        m[k] = v.clone();
                    }
                    ok(json!({}))
                }
                None => missing,
            },
            ("POST", ["messages", id, "move"]) => match self.find(id) {
                Some(m) => {
                    m["parentFolderId"] = json!(Self::known(text(&sent, "destinationId")));
                    (201, m.to_string().into())
                }
                None => missing,
            },
            ("POST", ["messages", id, "permanentDelete"]) => {
                self.mail.retain(|m| m["id"] != *id);
                self.gone.push(id.to_string());
                (204, Vec::new())
            }
            _ => panic!("the app asked for something unknown: {line}"),
        }
    }

    fn list(&self, folder: Option<&str>, query: &HashMap<String, String>) -> (u16, Vec<u8>) {
        let (filter, search) = (query.get("$filter"), query.get("$search"));
        let inefficient = query.contains_key("$orderby") && !filter.is_some_and(|f| f.starts_with("receivedDateTime"));
        if inefficient || search.is_some() && (filter.is_some() || query.contains_key("$orderby")) {
            return (400, br#"{"error":{"code":"InefficientFilter","message":"The restriction or sort order is too complex for this operation."}}"#.to_vec());
        }
        let mut found: Vec<&Value> = self.mail.iter().filter(|m| folder.is_none_or(|f| m["parentFolderId"] == f)).collect();
        if let Some(f) = filter {
            found.retain(|m| f.split(" and ").all(|c| Self::matches(m, c)));
        }
        if let Some(s) = search {
            let s = s.strip_prefix('"').and_then(|s| s.strip_suffix('"')).expect("a search is quoted").replace("\\\"", "\"");
            found.retain(|m| words(&s).iter().all(|w| match w.split_once(':') {
                Some(("from", v)) => sender(m).contains(v),
                Some(("subject", v)) => text(m, "subject").contains(v),
                _ => m.to_string().to_lowercase().contains(&w.to_lowercase()),
            }));
        }
        found.sort_by_key(|m| std::cmp::Reverse(received(m)));
        let top: usize = query["$top"].parse().unwrap();
        let skip: usize = query.get("$skip").map_or(0, |s| s.parse().unwrap());
        let mut v = json!({"value": found.iter().skip(skip).take(top).collect::<Vec<_>>()});
        if found.len() > skip + top {
            let mut next = url::Url::parse("http://HOST/v1.0/me/messages").unwrap();
            next.set_path(&folder.map_or("/v1.0/me/messages".into(), |f| format!("/v1.0/me/mailFolders/{f}/messages")));
            next.query_pairs_mut().extend_pairs(query.iter().filter(|(k, _)| *k != "$skip")).append_pair("$skip", &(skip + top).to_string());
            v["@odata.nextLink"] = json!(next.as_str().replace('+', "%20"));
        }
        (200, v.to_string().into_bytes())
    }
}

async fn serve(world: World) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap().to_string();
    let url = format!("http://{host}");
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (world, host) = (world.clone(), host.clone());
            tokio::spawn(async move {
                let (mut data, mut chunk) = (Vec::new(), [0u8; 8192]);
                let (head, start) = loop {
                    let n = stream.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    data.extend_from_slice(&chunk[..n]);
                    let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&data[..end]).into_owned();
                    let length = head.to_lowercase().lines().find_map(|l| l.strip_prefix("content-length: ")?.parse::<usize>().ok()).unwrap_or(0);
                    if data.len() >= end + 4 + length {
                        break (head, end + 4);
                    }
                };
                let mut line = head.lines().next().unwrap().split(' ');
                let (method, target) = (line.next().unwrap().to_string(), line.next().unwrap().to_string());
                let token = target == "/token";
                if !token {
                    assert!(head.to_lowercase().contains("prefer: idtype=\"immutableid\""), "IDs would change with every move");
                    let mut w = world.lock().unwrap();
                    w.active += 1;
                    w.most = w.most.max(w.active);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
                let (status, body) = if token {
                    (200, br#"{"access_token":"a","expires_in":3600,"refresh_token":"newer"}"#.to_vec())
                } else {
                    let mut w = world.lock().unwrap();
                    w.active -= 1;
                    w.answer(&method, &target, &data[start..])
                };
                let body = match String::from_utf8(body) {
                    Ok(t) => t.replace("http://host/", &format!("http://{host}/")).into_bytes(),
                    Err(e) => e.into_bytes(),
                };
                if status != 0 {
                    let head = format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                    let _ = stream.write_all(head.as_bytes()).await;
                    let _ = stream.write_all(&body).await;
                }
            });
        }
    });
    url
}

async fn open(fill: impl FnOnce(&mut Fake)) -> (Client, World) {
    let mut fake = Fake::default();
    fill(&mut fake);
    let world: World = Arc::new(Mutex::new(fake));
    let url = serve(world.clone()).await;
    let config = ClientConfig { client_id: "id".into(), client_secret: None };
    let mut t = GraphTransport::new(config, "old".into(), None, Box::new(|_| {})).unwrap();
    (t.api, t.token_url, t.retry_delay) = (url.clone(), format!("{url}/token"), Duration::from_millis(1));
    (Client::connect(Box::new(t)).await.unwrap(), world)
}

const ANN: &str = "Ann Lee <ann@example.com>";

fn some(w: &mut Fake) {
    w.folders = vec![("F-house", "House".into(), None), ("F-ins", "Insurance".into(), Some("F-house"))];
    w.categories = vec![("To pay".into(), "preset1".into()), ("Família & co".into(), "none".into())];
    w.add("walk+/1=", "F-inbox", 30, mime(ANN, ME, "walk", "Shall we go on Sunday?"));
    w.add("walk+/1=", "F-sent", 20, mime(ME, ANN, "Re: walk", "Yes!"));
    w.add("walk+/1=", "F-inbox", 10, mime(ANN, ME, "Re: walk 2", "Good."));
    w.add("bill", "F-ins", 50, mime("Bills <pay@example.org>", ME, "invoice", "Amount due"));
    w.add("junk", "F-junk", 5, mime("X <x@bad.example>", ME, "prize", "invoice"));
    w.add("bin", "F-trash", 5, mime("X <x@example.org>", ME, "old", "invoice"));
}

async fn list(c: &Client, view: View) -> Vec<crate::message::ThreadSummary> {
    c.list(view, "", None).await.unwrap().threads
}

fn place(w: &World, conversation: &str) -> Vec<String> {
    let w = w.lock().unwrap();
    w.mail.iter().filter(|m| m["conversationId"] == conversation).map(|m| text(m, "parentFolderId").to_string()).collect()
}

#[tokio::test]
async fn conversations_are_put_together_from_all_folders() {
    let (c, w) = open(some).await;
    assert_eq!((c.me.email.as_str(), c.me.send_as[0].name.as_deref()), (ME, Some("Sam Reed")));
    let inbox = list(&c, View::Inbox).await;
    assert_eq!(inbox.len(), 1);
    let t = &inbox[0];
    assert_eq!((t.message_count, t.unread, t.in_inbox, t.subject.as_str(), t.snippet.as_str()), (3, true, true, "walk", "Good."));
    assert!(t.origin.list, "the headers that tell a mailing list are read");
    let thread = c.thread(&t.id, false).await.unwrap();
    assert_eq!(thread.messages.iter().map(|m| m.text.trim()).collect::<Vec<_>>(), ["Shall we go on Sunday?", "Yes!", "Good."]);
    assert!(thread.messages[1].has_label("SENT") && !thread.messages[0].has_label("SENT"));
    assert!(thread.messages.iter().all(|m| !m.confirmed), "a sender's own claim to be checked proves nothing");
    let all: Vec<String> = list(&c, View::All).await.into_iter().map(|t| t.subject).collect();
    assert_eq!(all, ["walk", "invoice"], "neither spam nor the bin");
    assert_eq!((list(&c, View::Spam).await.len(), list(&c, View::Trash).await.len(), list(&c, View::Sent).await.len()), (1, 1, 1));
    assert!(w.lock().unwrap().most <= AT_ONCE);
}

#[tokio::test]
async fn an_unchanged_list_is_not_read_again() {
    let (c, w) = open(some).await;
    list(&c, View::Inbox).await;
    w.lock().unwrap().log.clear();
    list(&c, View::Inbox).await;
    assert_eq!(w.lock().unwrap().log.len(), 1, "only the list itself");
    // Read on the phone.
    for m in &mut w.lock().unwrap().mail {
        m["isRead"] = json!(true);
    }
    assert!(!list(&c, View::Inbox).await[0].unread);
}

#[tokio::test]
async fn folders_and_categories_are_the_labels() {
    let (c, w) = open(some).await;
    let labels = c.labels().await.unwrap();
    let mut names: Vec<_> = labels.iter().map(|l| (l.name.as_str(), l.kind)).collect();
    names.sort_by_key(|n| n.0);
    assert_eq!(names, [("Família & co", LabelKind::Category), ("House", LabelKind::Folder), ("House/Insurance", LabelKind::Folder), ("To pay", LabelKind::Category)]);
    let id = |name: &str| labels.iter().find(|l| l.name == name).unwrap().id.clone();
    assert_eq!(list(&c, View::Label(id("House/Insurance"))).await[0].subject, "invoice");
    let t = &list(&c, View::Inbox).await[0];

    let put = |add: &[&str], remove: &[&str]| Action::Label { add: add.iter().map(|s| s.to_string()).collect(), remove: remove.iter().map(|s| s.to_string()).collect() };
    let family = id("Família & co");
    c.act(&put(&[&family], &[]), &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(list(&c, View::Label(family.clone())).await.len(), 1);
    assert_eq!(place(&w, "walk+/1="), ["F-inbox", "F-sent", "F-inbox"], "a category moves nothing");
    c.act(&put(&[], &[&family]), &t.id, &t.last_message_id).await.unwrap();
    assert!(list(&c, View::Label(family)).await.is_empty());

    let house = id("House");
    c.act(&put(&[&house], &["INBOX"]), &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "walk+/1="), ["F-house", "F-sent", "F-house"], "what the user sent stays in Sent");
    assert!(list(&c, View::Inbox).await.is_empty());
    c.act(&put(&["INBOX"], &[&house]), &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "walk+/1="), ["F-inbox", "F-sent", "F-inbox"]);

    let color = Some(crate::client::LabelColor { text: "#ffffff".into(), background: "#0b804b".into() });
    let l = c.set_label_color(&id("To pay"), color).await.unwrap();
    assert_eq!((w.lock().unwrap().categories[0].1.as_str(), l.background_color.as_deref()), ("preset19", Some(PRESETS[19])));
    assert!(c.set_label_color(&house, None).await.is_err());
    assert_eq!(c.create_label("House/Garden", LabelKind::Folder).await.unwrap().id, "f_F-in-F-house");
}

#[tokio::test]
async fn deleting_moves_to_the_bin_and_undo_puts_it_back() {
    let (c, w) = open(some).await;
    let t = c.list(View::Inbox, "in:anywhere invoice Amount", None).await.unwrap().threads.remove(0);
    c.act(&Action::Trash, &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "bill"), ["F-trash"]);
    c.act(&Action::Untrash, &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "bill"), ["F-ins"], "back in its folder, not in the inbox");
    let t = list(&c, View::Inbox).await.remove(0);
    c.act(&Action::Trash, &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "walk+/1="), ["F-trash"; 3]);
    c.act(&Action::Untrash, &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "walk+/1="), ["F-inbox", "F-sent", "F-inbox"]);
    c.act(&Action::Archive, &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "walk+/1="), ["F-archive", "F-sent", "F-archive"]);
    c.act(&Action::MoveToInbox, &t.id, &t.last_message_id).await.unwrap();
    assert_eq!(place(&w, "walk+/1="), ["F-inbox", "F-sent", "F-inbox"]);
    // From an earlier day, so nobody knows where it was.
    let old = list(&c, View::Trash).await.remove(0);
    c.act(&Action::Untrash, &old.id, &old.last_message_id).await.unwrap();
    assert_eq!(place(&w, "bin"), ["F-inbox"]);
    let spam = list(&c, View::Spam).await.remove(0);
    c.act(&Action::MoveToInbox, &spam.id, &spam.last_message_id).await.unwrap();
    assert_eq!(place(&w, "junk"), ["F-inbox"]);
    assert!(w.lock().unwrap().gone.is_empty(), "nothing is ever deleted for good");
}

#[tokio::test]
async fn read_and_starred_are_kept() {
    let (c, _w) = open(some).await;
    let t = list(&c, View::Inbox).await.remove(0);
    c.act(&Action::MarkRead, &t.id, &t.last_message_id).await.unwrap();
    c.act(&Action::Star, &t.id, &t.last_message_id).await.unwrap();
    let t = list(&c, View::Starred).await.remove(0);
    assert!(t.starred && !t.unread);
    c.act(&Action::Unstar, &t.id, &t.last_message_id).await.unwrap();
    c.act(&Action::MarkUnread, &t.id, &t.last_message_id).await.unwrap();
    assert!(list(&c, View::Starred).await.is_empty() && list(&c, View::Inbox).await[0].unread);
    assert_eq!(c.inbox_counts().await.unwrap().unread, 4);
}

#[tokio::test]
async fn searches() {
    let (c, _w) = open(some).await;
    let find = |q: &'static str| {
        let c = &c;
        async move { c.list(View::Inbox, q, None).await.unwrap().threads.into_iter().map(|t| t.subject).collect::<Vec<_>>() }
    };
    assert_eq!(find("invoice").await, ["invoice"]);
    assert_eq!(find("from:ann@example.com").await, ["walk"]);
    assert_eq!(find("in:inbox is:unread").await, ["walk"]);
    assert_eq!(find("in:trash").await, ["old"]);
    assert_eq!(find("in:spam").await, ["prize"]);
    assert_eq!(find("label:house-insurance").await, ["invoice"]);
    assert_eq!(find("is:unread from:pay@example.org").await, [""; 0]);
    assert_eq!(find("\"on Sunday\" (").await, ["walk"], "signs of the search language do no harm");
    let now = Utc::now().timestamp();
    let day = c.peek(&format!("after:{} before:{} -in:sent -in:drafts -in:chats", now - 3000 - 60, now + 60), 1).await.unwrap();
    assert_eq!((day.threads.len(), day.total, day.more), (1, 2, false));
    assert!(matches!(c.list(View::Inbox, "after:soon", None).await, Err(Error::Invalid(_))));
}

#[tokio::test]
async fn paging_skips_and_repeats_nothing() {
    let fill = |w: &mut Fake| {
        for i in 0..130 {
            // Three at a time have the same date.
            w.add(&format!("c{}", i % 120), "F-inbox", 10 + i / 3, mime(ANN, ME, &format!("n{i}"), "x"));
        }
    };
    let (c, _w) = open(fill).await;
    assert_eq!(c.inbox_ids().await.unwrap().unwrap().len(), 120);
    for search in ["", "x"] {
        let (c, w) = open(fill).await;
        let (mut seen, mut page) = (Vec::new(), None);
        loop {
            let p = c.list(View::Inbox, search, page).await.unwrap();
            // Archived while paging.
            if let (Some(t), "") = (p.threads.first(), search) {
                c.act(&Action::Archive, &t.id, &t.last_message_id).await.unwrap();
            }
            seen.extend(p.threads.into_iter().map(|t| t.id));
            page = p.next;
            if page.is_none() {
                break;
            }
        }
        let different: HashSet<_> = seen.iter().collect();
        assert_eq!((seen.len(), different.len()), (120, 120));
        assert!(w.lock().unwrap().most <= AT_ONCE);
    }
}

fn outgoing(subject: &str, size: usize) -> Outgoing {
    Outgoing { raw: mime(ME, ANN, subject, &"x".repeat(size)), thread_id: None }
}

#[tokio::test]
async fn a_draft_is_replaced_and_only_drafts_are_deleted() {
    let (c, w) = open(some).await;
    let first = c.save_draft(outgoing("one", 5), None).await.unwrap();
    let second = c.save_draft(outgoing("two", 5), Some(&first.id)).await.unwrap();
    let drafts = list(&c, View::Drafts).await;
    assert_eq!((drafts.len(), drafts[0].subject.as_str(), drafts[0].only_draft), (1, "two", true));
    assert_eq!(c.open_draft(&second.message_id).await.unwrap().message.subject, "two");
    c.delete_draft(&second.id).await.unwrap();
    assert!(list(&c, View::Drafts).await.is_empty());
    let mail = list(&c, View::Inbox).await.remove(0);
    let before = w.lock().unwrap().mail.len();
    assert!(c.delete_draft(&mail.last_message_id).await.is_err());
    assert_eq!(w.lock().unwrap().mail.len(), before);
}

#[tokio::test]
async fn sending_goes_out_once_whatever_happens() {
    let count = |w: &World| w.lock().unwrap().log.iter().filter(|l| l.contains("sendMail")).count();
    let (c, w) = open(some).await;
    c.send(outgoing("hello", 5)).await.unwrap();
    assert_eq!((count(&w), list(&c, View::Sent).await.len()), (1, 2));
    for (status, tries) in [(503, 1), (0, 1), (429, 2)] {
        let (c, w) = open(|w| w.first = vec![("sendMail", status, "{}")]).await;
        let result = c.send(outgoing("hello", 5)).await;
        assert_eq!((matches!(result, Err(Error::MaybeSent(_))), result.is_ok()), (status != 429, status == 429), "{status}");
        assert_eq!(count(&w), tries);
    }
    let (c, w) = open(some).await;
    assert!(matches!(c.send(outgoing("big", 3_000_000)).await, Err(Error::Invalid(m)) if m.contains("too large")));
    assert_eq!(count(&w), 0);
}

#[tokio::test]
async fn files_come_with_the_message() {
    let raw = b"MIME-Version: 1.0\r\nFrom: a@example.com\r\nTo: b@example.com\r\nSubject: f\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nhi\r\n--b\r\nContent-Type: image/png; name=\"p.png\"\r\nContent-Disposition: attachment; filename=\"p.png\"\r\nContent-Transfer-Encoding: base64\r\n\r\niVBORw0KGgo=\r\n--b--\r\n";
    let (c, _w) = open(|w| { w.add("f", "F-inbox", 1, raw.to_vec()); }).await;
    let t = c.list(View::Inbox, "has:attachment", None).await.unwrap().threads.remove(0);
    let m = c.thread(&t.id, false).await.unwrap().messages.remove(0);
    assert_eq!((m.attachments.len(), m.attachments[0].filename.as_str(), m.text.trim()), (1, "p.png", "hi"));
    let (_, data) = c.attachment(&m.id, &m.attachments[0].part_id).await.unwrap();
    assert_eq!(data, b"\x89PNG\r\n\x1a\n");
}

#[tokio::test]
async fn mail_to_oneself_is_shown_once() {
    let (c, _w) = open(|w| {
        w.add("me", "F-sent", 1, mime(ME, ME, "note", "milk"));
        w.add("me", "F-inbox", 1, mime(ME, ME, "note", "milk"));
        w.add("fake", "F-inbox", 2, mime(ME, ME, "scam", "I am you"));
    }).await;
    let inbox = list(&c, View::Inbox).await;
    let of = |s: &str| inbox.iter().find(|t| t.subject == s).unwrap();
    assert_eq!((of("note").message_count, of("note").origin.mine), (1, true));
    assert!(!of("scam").origin.mine, "only pretends to be from the user");
}

#[tokio::test]
async fn the_newest_sign_in_is_kept_and_goes_nowhere_else() {
    let world: World = Arc::default();
    let url = serve(world.clone()).await;
    let kept = Arc::new(Mutex::new(Vec::new()));
    let keep = kept.clone();
    let config = ClientConfig { client_id: "id".into(), client_secret: None };
    let mut t = GraphTransport::new(config, "old".into(), None, Box::new(move |n| keep.lock().unwrap().push(n.to_string()))).unwrap();
    (t.api, t.token_url, t.retry_delay) = (url.clone(), format!("{url}/token"), Duration::from_millis(1));
    t.me().await.unwrap();
    t.me().await.unwrap();
    assert_eq!(*kept.lock().unwrap(), ["newer"]);
    assert!(t.get("https://evil.example/v1.0/me").await.is_err());
    assert!(t.get(&format!("{url}.evil.example/")).await.is_err());
    world.lock().unwrap().first = vec![("me", 401, "{}"), ("me", 401, "{}")];
    assert!(matches!(t.me().await, Err(Error::SignedOut(_))));
}
