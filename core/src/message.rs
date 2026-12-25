//! Turns the Gmail API's message JSON into the types the app uses.

use crate::address::{parse_header, Address};
use crate::html;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};
use base64::engine::DecodePaddingMode;
use base64::Engine;
use serde::Serialize;
use serde_json::Value;

/// Gmail uses URL-safe base64, with or without padding.
pub const B64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::URL_SAFE,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Debug, Clone, Serialize)]
pub struct Attachment {
    pub part_id: String,
    pub filename: String,
    pub mime: String,
    pub size: u64,
    /// Shown inside the message body, so not listed as a file.
    pub inline: bool,
    pub content_id: Option<String>,
    #[serde(skip)]
    pub gmail_id: Option<String>,
    #[serde(skip)]
    pub data: Option<Vec<u8>>,
}

/// The body is kept out of the JSON sent to the interface on purpose: it is
/// only ever handed over cleaned, through `html`.
#[derive(Debug, Clone, Serialize)]
pub struct Message {
    pub id: String,
    pub thread_id: String,
    pub labels: Vec<String>,
    pub date_ms: i64,
    pub from: Option<Address>,
    pub reply_to: Vec<Address>,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub bcc: Vec<Address>,
    pub subject: String,
    pub snippet: String,
    pub attachments: Vec<Attachment>,
    /// Gmail confirmed that the mail really comes from `from`.
    #[serde(skip)]
    pub confirmed: bool,
    #[serde(skip)]
    pub message_id: Option<String>,
    #[serde(skip)]
    pub in_reply_to: Vec<String>,
    #[serde(skip)]
    pub references: Vec<String>,
    /// As received: hostile until cleaned.
    #[serde(skip)]
    pub html: String,
    #[serde(skip)]
    pub text: String,
}

impl Message {
    pub fn has_label(&self, label: &str) -> bool {
        self.labels.iter().any(|l| l == label)
    }

    pub fn inline_part(&self, cid: &str) -> Option<&Attachment> {
        self.attachments
            .iter()
            .find(|a| a.content_id.as_deref() == Some(cid))
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Thread {
    pub id: String,
    pub subject: String,
    pub messages: Vec<Message>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sender {
    pub name: String,
    pub email: String,
    pub unread: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ThreadSummary {
    pub id: String,
    pub subject: String,
    pub snippet: String,
    pub date_ms: i64,
    pub senders: Vec<Sender>,
    pub recipients: Vec<String>,
    /// Without drafts, unless there is nothing else.
    pub message_count: usize,
    pub unread: bool,
    pub starred: bool,
    pub in_inbox: bool,
    /// Nothing here has been sent or received yet.
    pub only_draft: bool,
    /// IDs of every label on any of the messages.
    pub labels: Vec<String>,
    /// The message a star or "mark unread" applies to.
    pub last_message_id: String,
    /// Address of whoever else wrote last.
    pub last_sender: Option<String>,
    #[serde(skip)]
    pub origin: Origin,
}

/// What `triage` needs to know about where a conversation stands.
#[derive(Debug, Clone, Default)]
pub struct Origin {
    /// The user wrote the newest message.
    pub mine: bool,
    /// To and Cc of the newest message.
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// The user wrote at least one of the messages.
    pub took_part: bool,
    /// The rest is about the newest message by someone else.
    pub from: Option<Address>,
    pub labels: Vec<String>,
    /// Sent to a mailing list or newsletter.
    pub list: bool,
    /// Says itself that no person wrote it.
    pub automatic: bool,
}

/// The headers [`parse_summary`] reads.
pub const SUMMARY_HEADERS: [&str; 8] =
    ["From", "To", "Cc", "Subject", "List-Unsubscribe", "List-Id", "Precedence", "Auto-Submitted"];

fn origin(sent: &[&&Value]) -> Origin {
    let Some(last) = sent.last() else { return Origin::default() };
    let mine = |m: &Value| labels(m).iter().any(|l| l == "SENT");
    let mut o = Origin {
        mine: mine(last),
        to: addresses(&last["payload"], "To"),
        cc: addresses(&last["payload"], "Cc"),
        took_part: sent.iter().any(|m| mine(m)),
        ..Origin::default()
    };
    if let Some(m) = sent.iter().rev().find(|m| !mine(m)) {
        let get = |name: &str| header(&m["payload"], name).map(|v| v.trim().to_ascii_lowercase());
        o.from = addresses(&m["payload"], "From").into_iter().next();
        o.labels = labels(m);
        o.list = get("List-Unsubscribe").is_some()
            || get("List-Id").is_some()
            || get("Precedence").is_some_and(|p| p == "bulk" || p == "list");
        o.automatic = get("Auto-Submitted").is_some_and(|a| a != "no");
    }
    o
}

fn text_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn labels(v: &Value) -> Vec<String> {
    v["labelIds"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|l| l.as_str().map(String::from))
        .collect()
}

pub(crate) fn header<'a>(part: &'a Value, name: &str) -> Option<&'a str> {
    part["headers"].as_array()?.iter().find_map(|h| {
        h["name"]
            .as_str()?
            .eq_ignore_ascii_case(name)
            .then(|| h["value"].as_str())?
    })
}

/// Decodes `=?utf-8?q?...?=` words in case the API passes them through.
fn unstructured(value: &str) -> String {
    let line = crate::address::single_line(value);
    if !line.contains("=?") {
        return line;
    }
    let raw = format!("Subject: {line}\r\n\r\n");
    mail_parser::MessageParser::new()
        .parse_headers(raw.as_bytes())
        .and_then(|m| m.subject().map(String::from))
        .unwrap_or(line)
}

fn addresses(payload: &Value, name: &str) -> Vec<Address> {
    header(payload, name).map(parse_header).unwrap_or_default()
}

/// Message IDs without their angle brackets.
pub fn parse_ids(value: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = value;
    while let Some(start) = rest.find('<') {
        let Some(len) = rest[start + 1..].find('>') else { break };
        let id: String = rest[start + 1..start + 1 + len]
            .chars()
            .filter(|c| !c.is_whitespace() && !c.is_control() && *c != '<')
            .collect();
        if !id.is_empty() {
            ids.push(id);
        }
        rest = &rest[start + len + 2..];
    }
    ids
}

fn unescape(snippet: &str) -> String {
    html_escape::decode_html_entities(snippet).into_owned()
}

fn date_ms(v: &Value) -> i64 {
    text_of(v, "internalDate").parse().unwrap_or(0)
}

/// Reads a finished message the way it would be read after arriving.
pub fn parse_raw(raw: &[u8]) -> Message {
    parse_message(&serde_json::json!({"payload": crate::mock::payload_from_raw(raw)}))
}

pub fn parse_message(v: &Value) -> Message {
    let payload = &v["payload"];
    let mut found = Found::default();
    let body = walk(payload, &mut found);

    let html = body.iter().map(Body::to_html).collect::<Vec<_>>().join("<hr>");
    let text = if found.plain.is_empty() {
        html::to_text(&html)
    } else {
        found.plain.join("\n\n")
    };
    // A Content-ID alone does not make a part inline: some senders put one on
    // ordinary files. It has to be used by the body.
    for a in &mut found.attachments {
        a.inline = a.mime.starts_with("image/")
            && a.content_id
                .as_deref()
                .is_some_and(|cid| html.contains(&format!("cid:{cid}")));
    }

    let from = addresses(payload, "From").into_iter().next();
    Message {
        confirmed: from.as_ref().is_some_and(|f| is_confirmed(header(payload, "Authentication-Results"), &f.email)),
        id: text_of(v, "id").into(),
        thread_id: text_of(v, "threadId").into(),
        labels: labels(v),
        date_ms: date_ms(v),
        from,
        reply_to: addresses(payload, "Reply-To"),
        to: addresses(payload, "To"),
        cc: addresses(payload, "Cc"),
        bcc: addresses(payload, "Bcc"),
        subject: unstructured(header(payload, "Subject").unwrap_or("")),
        snippet: unescape(text_of(v, "snippet")),
        attachments: found.attachments,
        message_id: header(payload, "Message-ID").and_then(|h| parse_ids(h).into_iter().next()),
        in_reply_to: header(payload, "In-Reply-To").map(parse_ids).unwrap_or_default(),
        references: header(payload, "References").map(parse_ids).unwrap_or_default(),
        html,
        text,
    }
}

/// Anyone can write any sender in a mail. Gmail puts what it checked in the first
/// `Authentication-Results`; further ones may come from the sender.
fn is_confirmed(results: Option<&str>, email: &str) -> bool {
    let Some(domain) = email.rsplit_once('@').map(|(_, d)| d.to_ascii_lowercase()) else { return false };
    // Comments and quoted text can hold what the sender wrote.
    let (mut depth, mut quoted, mut plain) = (0u32, false, String::new());
    for c in results.unwrap_or("").chars() {
        match c {
            '"' => quoted = !quoted,
            '(' if !quoted => depth += 1,
            ')' if !quoted => depth = depth.saturating_sub(1),
            _ if !quoted && depth == 0 => plain.push(c.to_ascii_lowercase()),
            _ => {}
        }
    }
    let mut parts = plain.split(';').map(|p| p.split_whitespace().collect::<Vec<_>>());
    if parts.next().is_none_or(|p| p != ["mx.google.com"]) {
        return false;
    }
    let (from, signer) = (format!("header.from={domain}"), format!("header.i=@{domain}"));
    parts.any(|p| match p.first() {
        Some(&"dmarc=pass") => p.contains(&from.as_str()),
        Some(&"dkim=pass") => p.contains(&signer.as_str()),
        _ => false,
    })
}

enum Body {
    Html(String),
    Text(String),
}

impl Body {
    fn to_html(&self) -> String {
        match self {
            Body::Html(h) => h.clone(),
            Body::Text(t) => html::from_text(t),
        }
    }
}

#[derive(Default)]
struct Found {
    attachments: Vec<Attachment>,
    plain: Vec<String>,
}

/// Returns the parts to display, in order, and collects files on the way.
fn walk(part: &Value, found: &mut Found) -> Vec<Body> {
    let mime = text_of(part, "mimeType").to_ascii_lowercase();
    let children = part["parts"].as_array().map(Vec::as_slice).unwrap_or(&[]);

    if mime == "multipart/alternative" {
        // Versions of the same content, best last. Prefer HTML.
        let mut versions: Vec<Vec<Body>> = children
            .iter()
            .map(|c| walk(c, found))
            .filter(|b| !b.is_empty())
            .collect();
        let best = versions
            .iter()
            .rposition(|b| b.iter().any(|p| matches!(p, Body::Html(_))))
            .or(versions.len().checked_sub(1));
        return best.map(|i| versions.swap_remove(i)).unwrap_or_default();
    }
    if mime.starts_with("multipart/") {
        return children.iter().flat_map(|c| walk(c, found)).collect();
    }

    let filename = text_of(part, "filename");
    let attached = header(part, "Content-Disposition")
        .is_some_and(|d| d.trim_start().to_ascii_lowercase().starts_with("attachment"));
    let body = &part["body"];
    let is_text = mime == "text/html" || mime == "text/plain" || mime.is_empty();
    let data = body["data"].as_str().and_then(|d| B64.decode(d).ok());

    if is_text && filename.is_empty() && !attached && body["attachmentId"].is_null() {
        let Some(data) = data else { return Vec::new() };
        let text = decode_text(&data, header(part, "Content-Type").unwrap_or(""));
        if text.trim().is_empty() {
            return Vec::new();
        }
        if mime == "text/html" {
            return vec![Body::Html(text)];
        }
        found.plain.push(text.clone());
        return vec![Body::Text(text)];
    }

    // Everything else is a file, including a forwarded message, whose own
    // parts must not leak into this message's body.
    if body["attachmentId"].is_null() && data.is_none() {
        return Vec::new();
    }
    found.attachments.push(Attachment {
        part_id: text_of(part, "partId").into(),
        filename: if filename.is_empty() {
            default_name(&mime)
        } else {
            unstructured(filename)
        },
        size: body["size"].as_u64().unwrap_or(0),
        inline: false,
        content_id: header(part, "Content-ID")
            .map(|c| c.trim().trim_matches(|c| c == '<' || c == '>').to_string()),
        gmail_id: body["attachmentId"].as_str().map(String::from),
        data,
        mime,
    });
    Vec::new()
}

fn default_name(mime: &str) -> String {
    match mime {
        "message/rfc822" => "message.eml",
        "text/calendar" => "invite.ics",
        "text/html" => "attachment.html",
        "text/plain" => "attachment.txt",
        "image/png" => "image.png",
        "image/jpeg" => "image.jpg",
        "image/gif" => "image.gif",
        "application/pdf" => "attachment.pdf",
        _ => "attachment",
    }
    .into()
}

/// Google does not document whether body data is converted to UTF-8, so take it
/// as UTF-8 when it is, and fall back to the declared charset when it is not.
fn decode_text(data: &[u8], content_type: &str) -> String {
    let charset = content_type
        .split(';')
        .skip(1)
        .find_map(|p| {
            let (k, v) = p.split_once('=')?;
            k.trim().eq_ignore_ascii_case("charset").then(|| v.trim().trim_matches('"'))
        })
        .and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes()));
    // ISO-2022-JP is all ASCII bytes, so it always passes as UTF-8.
    let escaped = charset == Some(encoding_rs::ISO_2022_JP) && data.contains(&0x1b);
    if !escaped {
        if let Ok(text) = std::str::from_utf8(data) {
            return text.trim_start_matches('\u{feff}').to_string();
        }
    }
    let encoding = charset
        .filter(|c| *c != encoding_rs::UTF_8)
        .unwrap_or(encoding_rs::WINDOWS_1252);
    encoding.decode(data).0.into_owned()
}

/// Trashed messages stay in their thread in the API, so leave them out unless
/// the user is looking at the trash.
fn visible(v: &Value, in_trash: bool) -> bool {
    in_trash || !labels(v).iter().any(|l| l == "TRASH")
}

pub fn parse_thread(v: &Value, in_trash: bool) -> Thread {
    let messages: Vec<Message> = v["messages"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| visible(m, in_trash))
        .map(parse_message)
        .collect();
    Thread {
        id: text_of(v, "id").into(),
        subject: messages.first().map(|m| m.subject.clone()).unwrap_or_default(),
        messages,
    }
}

/// `None` when every message is hidden.
pub fn parse_summary(v: &Value, in_trash: bool) -> Option<ThreadSummary> {
    let messages: Vec<&Value> = v["messages"]
        .as_array()?
        .iter()
        .filter(|m| visible(m, in_trash))
        .collect();
    let first = messages.first()?;
    let sent: Vec<&&Value> = messages
        .iter()
        .filter(|m| !labels(m).iter().any(|l| l == "DRAFT"))
        .collect();
    let last = sent.last().copied().unwrap_or(messages.last()?);
    let has = |label: &str| messages.iter().any(|m| labels(m).iter().any(|l| l == label));

    let shown: Vec<&Value> = if sent.is_empty() { messages.clone() } else { sent.iter().map(|m| **m).collect() };
    let mut senders: Vec<Sender> = Vec::new();
    for m in &shown {
        let from = addresses(&m["payload"], "From").into_iter().next();
        let from = from.unwrap_or_else(|| Address::new("", "(unknown sender)"));
        let unread = labels(m).iter().any(|l| l == "UNREAD");
        match senders.iter_mut().find(|s| from.same_mailbox(&s.email)) {
            Some(s) => s.unread |= unread,
            None => senders.push(Sender {
                name: from.display_name().to_string(),
                email: from.email.clone(),
                unread,
            }),
        }
    }
    let mut all_labels: Vec<String> = messages.iter().flat_map(|m| labels(m)).collect();
    all_labels.sort();
    all_labels.dedup();
    let origin = origin(&sent);
    Some(ThreadSummary {
        id: text_of(v, "id").into(),
        subject: unstructured(header(&first["payload"], "Subject").unwrap_or("")),
        snippet: unescape(text_of(last, "snippet")),
        date_ms: date_ms(last),
        senders,
        recipients: addresses(&last["payload"], "To")
            .iter()
            .map(|a| a.display_name().to_string())
            .collect(),
        message_count: shown.len(),
        only_draft: sent.is_empty(),
        unread: has("UNREAD"),
        starred: has("STARRED"),
        in_inbox: has("INBOX"),
        labels: all_labels,
        last_message_id: text_of(last, "id").into(),
        last_sender: origin.from.as_ref().map(|a| a.email.clone()),
        origin,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::payload_from_raw;
    use serde_json::json;

    fn parse(raw: &[u8]) -> Message {
        parse_message(&json!({"id": "m", "threadId": "t", "payload": payload_from_raw(raw)}))
    }

    #[test]
    fn prefers_html_and_keeps_the_plain_version() {
        let m = parse(b"Subject: =?utf-8?q?Caf=C3=A9?=\r\nContent-Type: multipart/alternative; boundary=b\r\n\r\n--b\r\nContent-Type: text/plain\r\n\r\nplain\r\n--b\r\nContent-Type: text/html\r\n\r\n<b>rich</b>\r\n--b--\r\n");
        assert_eq!(m.subject, "Café");
        assert!(m.html.contains("<b>rich</b>") && !m.html.contains("plain"));
        assert_eq!(m.text.trim(), "plain");
    }

    #[test]
    fn decodes_old_charsets() {
        let m = parse(b"Content-Type: text/plain; charset=iso-8859-1\r\n\r\ncaf\xe9");
        assert_eq!(m.text, "café");
        let m = parse(b"Content-Type: text/plain; charset=iso-2022-jp\r\n\r\n\x1b$B$\"\x1b(B");
        assert_eq!(m.text, "あ");
    }

    #[test]
    fn separates_files_from_inline_images() {
        let m = parse(b"Content-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: multipart/related; boundary=r\r\n\r\n--r\r\nContent-Type: text/html\r\n\r\n<img src=\"cid:logo@x\">\r\n--r\r\nContent-Type: image/png\r\nContent-ID: <logo@x>\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAA\r\n--r--\r\n--m\r\nContent-Type: image/png; name=\"photo.png\"\r\nContent-ID: <unused@x>\r\nContent-Transfer-Encoding: base64\r\n\r\nAAAA\r\n--m\r\nContent-Type: text/plain\r\nContent-Disposition: attachment; filename=\"notes.txt\"\r\n\r\nhello\r\n--m--\r\n");
        let files: Vec<_> = m.attachments.iter().map(|a| (a.filename.as_str(), a.inline)).collect();
        assert_eq!(files, [("image.png", true), ("photo.png", false), ("notes.txt", false)]);
        assert!(!m.text.contains("hello"), "an attached text file is not the body");
    }

    #[test]
    fn a_forwarded_message_stays_a_file() {
        let m = parse(b"Content-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\nsee attached\r\n--m\r\nContent-Type: message/rfc822\r\n\r\nSubject: inner\r\nContent-Type: text/html\r\n\r\n<p>inner body</p>\r\n--m--\r\n");
        assert_eq!(m.attachments.len(), 1);
        assert_eq!(m.attachments[0].filename, "message.eml");
        assert!(!m.html.contains("inner body"));
    }

    #[test]
    fn joins_several_text_parts() {
        let m = parse(b"Content-Type: multipart/mixed; boundary=m\r\n\r\n--m\r\nContent-Type: text/plain\r\n\r\none\r\n--m\r\nContent-Type: text/plain\r\n\r\ntwo\r\n--m--\r\n");
        assert!(m.html.contains("one") && m.html.contains("two"));
    }

    #[test]
    fn reads_message_ids() {
        assert_eq!(parse_ids("<a@x>\r\n <b@x> <c@\r\n x>"), ["a@x", "b@x", "c@x"]);
        assert!(parse_ids("garbage <unclosed").is_empty());
    }

    #[test]
    fn copes_with_an_empty_message() {
        let m = parse_message(&json!({}));
        assert!(m.from.is_none() && m.html.is_empty());
    }

    #[test]
    fn summary_hides_trashed_messages_and_merges_senders() {
        let msg = |id: &str, from: &str, labels: Value| json!({"id": id, "labelIds": labels, "internalDate": "5", "snippet": "it&#39;s",
            "payload": {"headers": [{"name": "From", "value": from}, {"name": "Subject", "value": "Hi"}]}});
        let v = json!({"id": "t", "messages": [
            msg("1", "Ann <ann@x.com>", json!(["INBOX"])),
            msg("2", "Ann B <ANN@x.com>", json!(["INBOX", "UNREAD"])),
            msg("3", "Bob <bob@x.com>", json!(["TRASH", "STARRED"])),
        ]});
        let s = parse_summary(&v, false).unwrap();
        assert_eq!((s.message_count, s.senders.len(), s.unread, s.starred), (2, 1, true, false));
        assert_eq!((s.snippet.as_str(), s.last_message_id.as_str()), ("it's", "2"));
        assert_eq!(parse_summary(&v, true).unwrap().message_count, 3);

        let v = json!({"id": "t", "messages": [msg("1", "Ann <ann@x.com>", json!(["INBOX"])), msg("2", "me@x.com", json!(["DRAFT"]))]});
        let s = parse_summary(&v, false).unwrap();
        assert_eq!((s.message_count, s.senders.len(), s.only_draft, s.last_message_id.as_str()), (1, 1, false, "1"));
        let v = json!({"id": "t", "messages": [msg("2", "me@x.com", json!(["DRAFT"]))]});
        let s = parse_summary(&v, false).unwrap();
        assert_eq!((s.message_count, s.only_draft, s.last_message_id.as_str()), (1, true, "2"));
    }

    #[test]
    fn only_gmails_own_check_confirms_a_sender() {
        let ok = |h: &str| is_confirmed(Some(h), "News@Shop.example");
        assert!(ok("mx.google.com; dkim=pass header.i=@mailer.test header.s=a; spf=pass (google.com: x) smtp.mailfrom=b@mailer.test; dmarc=pass (p=NONE sp=NONE dis=NONE) header.from=shop.example"));
        assert!(ok("mx.google.com; dkim=pass header.i=@shop.example header.s=a header.b=x"));
        for bad in [
            "",
            "mx.google.com; dmarc=fail (p=NONE) header.from=shop.example",
            "mx.google.com; dkim=pass header.i=@evil.test; dmarc=pass header.from=evil.test",
            "evil.test; dmarc=pass header.from=shop.example",
            "mx.google.com; spf=pass (dmarc=pass; dmarc=pass header.from=shop.example) smtp.mailfrom=x@evil.test",
            "mx.google.com; spf=pass smtp.mailfrom=\"; dmarc=pass header.from=shop.example;\"@evil.test",
            "mx.google.com; spf=pass smtp.mailfrom=x@shop.example",
        ] {
            assert!(!ok(bad), "{bad}");
        }
        assert!(!is_confirmed(None, "a@b.c"));
    }
}
