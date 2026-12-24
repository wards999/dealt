//! Writes outgoing mail: replies, forwards, quoting and MIME.

use crate::address::{format_list, parse_typed, single_line, Address};
use crate::html::{self, ImageRef, Purpose};
use crate::message::Message;
use crate::{Error, Result};
use chrono::{Local, TimeZone};
use mail_builder::headers::address::Address as MimeAddress;
use mail_builder::headers::content_type::ContentType;
use mail_builder::mime::MimePart;
use mail_builder::MessageBuilder;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// Gmail's limit is 25 MB of attachments.
pub const MAX_ATTACHMENTS: usize = 25 * 1024 * 1024;
const MAX_RECIPIENTS: usize = 500;

/// The signed-in account and the addresses it can send from.
#[derive(Debug, Clone, Serialize)]
pub struct Identity {
    pub email: String,
    /// Always holds at least the account itself; the first is the default.
    pub send_as: Vec<Address>,
    /// Signatures from Gmail's settings, by address. Cleaned for the editor.
    pub signatures: HashMap<String, String>,
}

impl Identity {
    pub fn is_me(&self, address: &Address) -> bool {
        address.same_mailbox(&self.email) || self.send_as.iter().any(|a| a.same_mailbox(&address.email))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    New,
    Reply,
    ReplyAll,
    Forward,
    /// Continuing a draft from Gmail; the source is that draft.
    Draft,
}

/// What the compose box holds.
#[derive(Debug, Clone, Deserialize)]
pub struct Draft {
    pub mode: Mode,
    /// The message being answered or forwarded.
    pub source_id: Option<String>,
    pub from: String,
    pub to: String,
    pub cc: String,
    pub bcc: String,
    pub subject: String,
    pub html: String,
    pub quote: bool,
    /// Files of the forwarded message to send along.
    #[serde(default)]
    pub source_parts: Vec<String>,
}

/// What a new compose box starts with.
#[derive(Debug, Clone, Serialize)]
pub struct Template {
    pub from: String,
    pub to: String,
    pub cc: String,
    pub subject: String,
}

pub struct File {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

#[derive(Clone)]
pub struct InlineFile {
    pub cid: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// A photo placed in the text. `src` is its address in the editor.
pub struct EditorImage {
    pub src: String,
    pub file: InlineFile,
}

/// Everything that travels with the text.
#[derive(Default)]
pub struct Parts {
    pub files: Vec<File>,
    /// Images the quoted original shows.
    pub quoted: Vec<InlineFile>,
    pub photos: Vec<EditorImage>,
}

/// A finished message, ready to hand to Gmail.
#[derive(Debug, Clone)]
pub struct Outgoing {
    pub raw: Vec<u8>,
    pub thread_id: Option<String>,
}

fn strip_prefixes(subject: &str) -> &str {
    let mut s = subject.trim();
    loop {
        let lower = s.to_ascii_lowercase();
        match ["re:", "fwd:", "fw:"].iter().find(|p| lower.starts_with(**p)) {
            Some(p) => s = s[p.len()..].trim_start(),
            None => return s,
        }
    }
}

fn starts_with_ignore_case(s: &str, prefix: &str) -> bool {
    s.get(..prefix.len()).is_some_and(|p| p.eq_ignore_ascii_case(prefix))
}

/// Who a reply goes to, what it is called, and which address it comes from.
pub fn template(mode: Mode, source: Option<&Message>, me: &Identity) -> Template {
    let default_from = me.send_as.first().map(|a| a.email.clone()).unwrap_or_else(|| me.email.clone());
    let Some(m) = source.filter(|_| mode != Mode::New) else {
        return Template { from: default_from, to: String::new(), cc: String::new(), subject: String::new() };
    };

    // Answer from the address the message was sent to.
    let from = m
        .to
        .iter()
        .chain(&m.cc)
        .chain(m.from.iter().filter(|f| me.is_me(f)))
        .find_map(|a| me.send_as.iter().find(|s| s.same_mailbox(&a.email)))
        .map(|a| a.email.clone())
        .unwrap_or(default_from);

    if mode == Mode::Forward {
        let subject = if starts_with_ignore_case(&m.subject, "fwd:") {
            m.subject.clone()
        } else {
            format!("Fwd: {}", m.subject)
        };
        return Template { from, to: String::new(), cc: String::new(), subject };
    }

    let sent_by_me = m.from.as_ref().is_some_and(|f| me.is_me(f));
    let sender: Vec<Address> = if sent_by_me {
        // Following up on my own message goes to the people I wrote to.
        m.to.clone()
    } else if !m.reply_to.is_empty() {
        m.reply_to.clone()
    } else {
        m.from.iter().cloned().collect()
    };

    let mut seen = HashSet::new();
    let mut unique = |list: Vec<Address>, drop_me: bool| -> Vec<Address> {
        list.into_iter()
            .filter(|a| !(drop_me && me.is_me(a)))
            .filter(|a| seen.insert(a.email.to_ascii_lowercase()))
            .collect()
    };
    let (to, cc) = if mode == Mode::ReplyAll {
        let mut to = unique(sender.clone(), true);
        to.extend(unique(m.to.clone(), true));
        let cc = unique(m.cc.clone(), true);
        // A note to myself still needs a recipient.
        (if to.is_empty() && cc.is_empty() { unique(sender, false) } else { to }, cc)
    } else {
        (unique(sender, false), Vec::new())
    };
    let subject = if starts_with_ignore_case(&m.subject, "re:") {
        m.subject.clone()
    } else {
        format!("Re: {}", m.subject)
    };
    Template { from, to: format_list(&to), cc: format_list(&cc), subject }
}

/// The `References` header for a reply (RFC 5322, section 3.6.4).
pub fn references(parent: &Message) -> Vec<String> {
    let mut ids = if !parent.references.is_empty() {
        parent.references.clone()
    } else if parent.in_reply_to.len() == 1 {
        parent.in_reply_to.clone()
    } else {
        Vec::new()
    };
    if let Some(id) = &parent.message_id {
        ids.retain(|i| i != id);
        ids.push(id.clone());
    }
    ids
}

/// The original message, cleaned, as the quoted part of a new one. Also
/// returns the Content-IDs of the images it shows.
pub fn quote(mode: Mode, m: &Message) -> (String, Vec<String>) {
    let cids = Arc::new(Mutex::new(Vec::new()));
    let seen = cids.clone();
    let tail = if mode == Mode::Draft { html::split_quote(&m.html).1.unwrap_or_default() } else { String::new() };
    let original = if mode == Mode::Draft { &tail } else { &m.html };
    let body = html::clean(original, Purpose::Quote, move |image| match image {
        ImageRef::Remote(url) => Some(url),
        ImageRef::Inline(cid) => {
            let mut seen = seen.lock().unwrap();
            if !seen.contains(&cid) {
                seen.push(cid.clone());
            }
            Some(format!("cid:{cid}"))
        }
    });
    if mode == Mode::Draft {
        return (body, std::mem::take(&mut *cids.lock().unwrap()));
    }
    let esc = |s: &str| html_escape::encode_text(s).into_owned();
    let date = Local
        .timestamp_millis_opt(m.date_ms)
        .single()
        .map(|d| d.format("%a, %-d %b %Y at %H:%M").to_string())
        .unwrap_or_default();
    let from = m.from.as_ref().map(|a| a.to_string()).unwrap_or_default();
    let html = if mode == Mode::Forward {
        let mut head = format!(
            "---------- Forwarded message ---------<br>From: {}<br>Date: {}<br>Subject: {}<br>To: {}<br>",
            esc(&from), esc(&date), esc(&m.subject), esc(&format_list(&m.to))
        );
        if !m.cc.is_empty() {
            head.push_str(&format!("Cc: {}<br>", esc(&format_list(&m.cc))));
        }
        format!("<div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">{head}</div><br>{body}</div>")
    } else {
        format!(
            "<div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">On {}, {} wrote:<br></div>\
             <blockquote class=\"gmail_quote\" style=\"margin:0 0 0 .8ex;border-left:1px solid #ccc;padding-left:1ex\">{body}</blockquote></div>",
            esc(&date), esc(&from)
        )
    };
    let cids = cids.lock().unwrap().clone();
    (html, cids)
}

fn quote_text(mode: Mode, m: &Message) -> String {
    let (html, _) = quote(mode, m);
    if mode == Mode::Draft {
        return html::to_text(&html);
    }
    let head_end = html.find("</div>").unwrap_or(0);
    let head = html::to_text(&html[..head_end]);
    if mode == Mode::Forward {
        format!("{head}\n\n{}", m.text)
    } else {
        let lines: Vec<String> = m
            .text
            .trim_end()
            .lines()
            .map(|l| if l.starts_with('>') { format!(">{l}") } else { format!("> {l}") })
            .collect();
        format!("{head}\n{}", lines.join("\n"))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Stage {
    /// Being stored while it is written: half-typed addresses are left out.
    Saving,
    Sending,
}

/// The addresses that are complete so far.
fn finished_addresses(typed: &str) -> Vec<Address> {
    parse_typed(typed).unwrap_or_else(|_| {
        typed.split([',', ';']).filter_map(|part| parse_typed(part).ok()).flatten().collect()
    })
}

/// Builds the message Gmail will send or store. `parent` is the message
/// `draft.source_id` names.
pub fn build(draft: &Draft, parent: Option<&Message>, parts: Parts, me: &Identity, stage: Stage) -> Result<Outgoing> {
    let Parts { files, quoted: mut inline, photos } = parts;
    let read = |typed: &str| if stage == Stage::Saving { Ok(finished_addresses(typed)) } else { parse_typed(typed) };
    let to = read(&draft.to)?;
    let cc = read(&draft.cc)?;
    let bcc = read(&draft.bcc)?;
    let count = to.len() + cc.len() + bcc.len();
    if count == 0 && stage == Stage::Sending {
        return Err(Error::invalid("Add at least one recipient"));
    }
    if count > MAX_RECIPIENTS {
        return Err(Error::invalid("Gmail allows at most 500 recipients in one message"));
    }
    let addresses: HashMap<String, String> =
        photos.iter().map(|p| (p.src.clone(), format!("cid:{}", p.file.cid))).collect();
    let mut html = html::clean_editor(&draft.html, move |src| addresses.get(src).cloned());
    // Photos that were deleted from the text again stay behind.
    inline.extend(photos.into_iter().map(|p| p.file).filter(|f| html.contains(&format!("\"cid:{}\"", f.cid))));
    html = format!("<div dir=\"ltr\">{html}</div>");
    let size: usize = files.iter().map(|f| f.data.len()).sum::<usize>()
        + inline.iter().map(|f| f.data.len()).sum::<usize>();
    if size > MAX_ATTACHMENTS {
        return Err(Error::invalid("The attachments are over Gmail's limit of 25 MB"));
    }
    let from = me
        .send_as
        .iter()
        .find(|a| a.same_mailbox(&draft.from))
        .ok_or_else(|| Error::invalid(format!("This account cannot send from “{}”", draft.from)))?;

    let mut text = html::to_text(&html);
    if let Some(m) = parent.filter(|_| draft.quote) {
        html.push_str("<br>");
        html.push_str(&quote(draft.mode, m).0);
        text = format!("{text}\n\n{}", quote_text(draft.mode, m)).trim_start().to_string();
    }

    let mut body = MimePart::new(
        "multipart/alternative",
        vec![MimePart::new("text/plain", text), MimePart::new("text/html", html)],
    );
    if !inline.is_empty() {
        let mut parts = vec![body];
        parts.extend(
            inline
                .into_iter()
                .map(|f| MimePart::new(mime_type(&f.mime), f.data).inline().cid(single_line(&f.cid))),
        );
        body = MimePart::new("multipart/related", parts);
    }
    if !files.is_empty() {
        let mut parts = vec![body];
        parts.extend(files.into_iter().map(|f| {
            MimePart::new(mime_type(&f.mime), f.data).attachment(single_line(&f.name))
        }));
        body = MimePart::new("multipart/mixed", parts);
    }

    let subject = single_line(&draft.subject);
    let domain = from.email.rsplit('@').next().unwrap_or("localhost");
    let mut message = MessageBuilder::new()
        // Set here because the default would put this computer's name in it.
        .message_id(format!("{}@{domain}", random_token()))
        .date(chrono::Utc::now().timestamp())
        .from(mime_address(from))
        .subject(subject.clone())
        .body(body);
    for (list, field) in [(&to, "To"), (&cc, "Cc"), (&bcc, "Bcc")] {
        if !list.is_empty() {
            let list = MimeAddress::new_list(list.iter().map(mime_address).collect());
            message = match field {
                "To" => message.to(list),
                "Cc" => message.cc(list),
                _ => message.bcc(list),
            };
        }
    }

    let mut thread_id = None;
    // A stored reply already names what it answers.
    let answers = match (draft.mode, parent) {
        (Mode::Reply | Mode::ReplyAll, Some(p)) => Some((p, p.message_id.clone(), references(p))),
        (Mode::Draft, Some(p)) if !p.in_reply_to.is_empty() => {
            Some((p, p.in_reply_to.last().cloned(), p.references.clone()))
        }
        _ => None,
    };
    if let Some((parent, id, references)) = answers {
        if let Some(id) = id {
            message = message.in_reply_to(id);
            if !references.is_empty() {
                message = message.references(references);
            }
        }
        // Gmail only accepts a thread when the subject still matches. With a
        // new subject the message starts its own conversation.
        if strip_prefixes(&subject).eq_ignore_ascii_case(strip_prefixes(&parent.subject)) {
            thread_id = Some(parent.thread_id.clone());
        }
    }
    let raw = message
        .write_to_vec()
        .map_err(|e| Error::invalid(format!("Could not build the message: {e}")))?;
    Ok(Outgoing { raw, thread_id })
}

fn mime_address(a: &Address) -> MimeAddress<'static> {
    MimeAddress::new_address(a.name.as_deref().map(single_line), single_line(&a.email))
}

/// A MIME type from a received message is untrusted, so anything unusual
/// becomes a plain binary file.
fn mime_type(mime: &str) -> ContentType<'static> {
    let ok = mime.split('/').count() == 2
        && mime.split('/').all(|s| {
            !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "!#$&-^_.+".contains(c))
        })
        && !mime.to_ascii_lowercase().starts_with("multipart/")
        && !mime.to_ascii_lowercase().starts_with("message/");
    ContentType::new(if ok { mime.to_string() } else { "application/octet-stream".into() })
}

pub fn random_token() -> String {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).expect("the system random source works");
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::parse_message;
    use crate::mock::payload_from_raw;
    use serde_json::json;

    fn me() -> Identity {
        Identity {
            email: "sam@example.com".into(),
            signatures: HashMap::new(),
            send_as: vec![Address::new("Sam Reed", "sam@example.com"), Address::new("Sam", "sam@work.example")],
        }
    }

    /// As sent, with files and the images of the quoted original.
    fn build(d: &Draft, parent: Option<&Message>, files: Vec<File>, quoted: Vec<InlineFile>, me: &Identity) -> Result<Outgoing> {
        super::build(d, parent, Parts { files, quoted, photos: vec![] }, me, Stage::Sending)
    }

    fn received(raw: &str) -> Message {
        parse_message(&json!({"id": "m1", "threadId": "t1", "internalDate": "1700000000000",
            "payload": payload_from_raw(raw.replace('\n', "\r\n").as_bytes())}))
    }

    fn sample() -> Message {
        received("From: Ann <ann@x.com>\nTo: sam@example.com, Bob <bob@x.com>\nCc: Cat <cat@x.com>, SAM@work.example\nSubject: Lunch\nMessage-ID: <2@x.com>\nIn-Reply-To: <1@x.com>\nReferences: <0@x.com>\n <1@x.com>\nContent-Type: text/html\n\n<p>Noon?</p><script>x</script><img src=\"https://t.test/p.gif\">")
    }

    fn draft(mode: Mode) -> Draft {
        Draft {
            mode,
            source_id: Some("m1".into()),
            from: "sam@example.com".into(),
            to: "ann@x.com".into(),
            cc: String::new(),
            bcc: String::new(),
            subject: "Re: Lunch".into(),
            html: "<div>Yes, <b>noon</b>.</div>".into(),
            quote: true,
            source_parts: vec![],
        }
    }

    fn sent(o: &Outgoing) -> Message {
        parse_message(&json!({"id": "s", "threadId": "t", "payload": payload_from_raw(&o.raw)}))
    }

    #[test]
    fn reply_goes_to_the_sender_and_reply_all_to_everyone_but_me() {
        let t = template(Mode::Reply, Some(&sample()), &me());
        assert_eq!((t.to.as_str(), t.cc.as_str(), t.subject.as_str()), ("Ann <ann@x.com>", "", "Re: Lunch"));
        let t = template(Mode::ReplyAll, Some(&sample()), &me());
        assert_eq!((t.to.as_str(), t.cc.as_str()), ("Ann <ann@x.com>, Bob <bob@x.com>", "Cat <cat@x.com>"));
    }

    #[test]
    fn reply_to_wins_over_from() {
        let m = received("From: list@x.com\nReply-To: Help <help@x.com>\nTo: sam@example.com\nSubject: RE: Hi\n\nx");
        let t = template(Mode::Reply, Some(&m), &me());
        assert_eq!((t.to.as_str(), t.subject.as_str()), ("Help <help@x.com>", "RE: Hi"));
    }

    #[test]
    fn following_up_on_my_own_mail_goes_to_the_recipients() {
        let m = received("From: sam@example.com\nTo: Ann <ann@x.com>\nSubject: Hi\n\nx");
        assert_eq!(template(Mode::Reply, Some(&m), &me()).to, "Ann <ann@x.com>");
        let note = received("From: sam@example.com\nTo: sam@example.com\nSubject: Hi\n\nx");
        assert_eq!(template(Mode::ReplyAll, Some(&note), &me()).to, "sam@example.com");
    }

    #[test]
    fn replies_come_from_the_address_that_was_written_to() {
        let m = received("From: ann@x.com\nTo: sam@work.example\nSubject: Hi\n\nx");
        assert_eq!(template(Mode::Reply, Some(&m), &me()).from, "sam@work.example");
    }

    #[test]
    fn reply_carries_the_threading_headers() {
        let out = build(&draft(Mode::Reply), Some(&sample()), vec![], vec![], &me()).unwrap();
        assert_eq!(out.thread_id.as_deref(), Some("t1"));
        let m = sent(&out);
        assert_eq!(m.in_reply_to, ["2@x.com"]);
        assert_eq!(m.references, ["0@x.com", "1@x.com", "2@x.com"]);
        assert!(m.message_id.unwrap().ends_with("@example.com"));
    }

    #[test]
    fn references_fall_back_to_in_reply_to() {
        let mut m = sample();
        m.references.clear();
        assert_eq!(references(&m), ["1@x.com", "2@x.com"]);
        m.in_reply_to = vec!["a@x".into(), "b@x".into()];
        assert_eq!(references(&m), ["2@x.com"]);
    }

    #[test]
    fn a_changed_subject_starts_a_new_conversation() {
        let mut d = draft(Mode::Reply);
        d.subject = "Dinner".into();
        assert!(build(&d, Some(&sample()), vec![], vec![], &me()).unwrap().thread_id.is_none());
        d.subject = "Fwd: RE:  lunch".into();
        assert!(build(&d, Some(&sample()), vec![], vec![], &me()).unwrap().thread_id.is_some());
    }

    #[test]
    fn photos_in_the_text_travel_with_it() {
        let photo = |n: u8| EditorImage {
            src: format!("mailimg://localhost/{n}"),
            file: InlineFile { cid: format!("p{n}@x"), mime: "image/png".into(), data: vec![n; 9] },
        };
        let mut d = draft(Mode::New);
        d.html = "<div style=\"color: red\">See</div><img src=\"mailimg://localhost/1\" width=\"300\">".into();
        let parts = Parts { photos: vec![photo(1), photo(2)], ..Parts::default() };
        let m = sent(&super::build(&d, None, parts, &me(), Stage::Sending).unwrap());
        assert!(m.html.contains("src=\"cid:p1@x\"") && m.html.contains("color:red"), "{}", m.html);
        assert_eq!(m.attachments.len(), 1, "a photo deleted from the text is not sent");
        assert!(m.attachments[0].inline && m.attachments[0].data == Some(vec![1; 9]));
    }

    #[test]
    fn a_draft_can_be_saved_unfinished_and_continued() {
        let mut d = draft(Mode::Reply);
        d.to = "Ann <ann@x.com>, bo".into();
        assert!(super::build(&d, Some(&sample()), Parts::default(), &me(), Stage::Sending).is_err());
        let saved = super::build(&d, Some(&sample()), Parts::default(), &me(), Stage::Saving).unwrap();
        assert_eq!(saved.thread_id.as_deref(), Some("t1"));
        let stored = sent(&saved);
        assert_eq!(stored.to.len(), 1);

        // Reopened from Gmail, changed, and sent.
        let (head, tail) = html::split_quote(&stored.html);
        assert_eq!(head, "<div>Yes, <b>noon</b>.</div>");
        assert!(tail.is_some());
        let mut d = draft(Mode::Draft);
        d.html = head.replace("noon", "one");
        let out = super::build(&d, Some(&stored), Parts::default(), &me(), Stage::Sending).unwrap();
        assert_eq!(out.thread_id.as_deref(), Some("t"), "stays in its conversation");
        let m = sent(&out);
        assert_eq!((m.in_reply_to, m.references), (stored.in_reply_to, stored.references));
        assert!(m.html.contains("<b>one</b>") && !m.html.contains("<b>noon</b>") && m.html.contains("<p>Noon?</p>"));
        assert_eq!(m.html.matches("wrote:").count(), 1);
        assert_eq!(m.html.matches("dir=\"ltr\"").count(), stored.html.matches("dir=\"ltr\"").count());
        d.html.clear();
        d.to.clear();
        assert!(super::build(&d, None, Parts::default(), &me(), Stage::Saving).is_ok());
    }

    #[test]
    fn a_forward_is_a_new_conversation() {
        let mut d = draft(Mode::Forward);
        d.subject = "Fwd: Lunch".into();
        let out = build(&d, Some(&sample()), vec![], vec![], &me()).unwrap();
        let m = sent(&out);
        assert!(out.thread_id.is_none() && m.in_reply_to.is_empty() && m.references.is_empty());
        assert!(m.html.contains("Forwarded message") && m.html.contains("Noon?"));
        assert!(m.text.contains("Subject: Lunch"));
    }

    #[test]
    fn the_quote_is_cleaned_and_the_text_version_is_marked() {
        let m = sent(&build(&draft(Mode::Reply), Some(&sample()), vec![], vec![], &me()).unwrap());
        assert!(m.html.contains("<b>noon</b>") && m.html.contains("<p>Noon?</p>"));
        assert!(!m.html.contains("<script"));
        assert!(m.text.starts_with("Yes, noon.\n") || m.text.starts_with("Yes, noon.\r\n"), "{}", m.text);
        assert!(m.text.contains("> Noon?") && m.text.contains("Ann <ann@x.com> wrote:"), "{}", m.text);
    }

    #[test]
    fn unicode_files_and_long_lines_survive() {
        let mut d = draft(Mode::New);
        d.to = "\"Öberg, Åsa\" <asa@x.com>".into();
        d.cc = "bob@x.com".into();
        d.bcc = "secret@x.com".into();
        d.subject = format!("Träffa 日本語 🎉 {}", "long ".repeat(40).trim());
        d.html = format!("<div>{}</div><div>.</div><div>från</div>", "ord ".repeat(600));
        let data: Vec<u8> = (0..=255).cycle().take(5000).collect();
        let files = vec![
            File { name: "räkning 日本.pdf".into(), mime: "application/pdf".into(), data: data.clone() },
            File { name: "notes.txt".into(), mime: "text/plain".into(), data: b"a\nb\r\n.\r\n\xff".to_vec() },
        ];
        let inline = vec![InlineFile { cid: "logo@x".into(), mime: "image/png".into(), data: vec![1, 2, 3] }];
        let out = build(&d, None, files, inline, &me()).unwrap();
        for line in out.raw.split(|b| *b == b'\n') {
            assert!(line.len() < 999 && line.is_ascii());
        }
        let m = sent(&out);
        assert_eq!(m.subject, d.subject);
        assert_eq!(m.to[0].name.as_deref(), Some("Öberg, Åsa"));
        assert_eq!((m.cc[0].email.as_str(), m.bcc[0].email.as_str()), ("bob@x.com", "secret@x.com"));
        assert!(m.html.contains("från") && m.text.contains("från"));
        let names: Vec<_> = m.attachments.iter().map(|a| a.filename.as_str()).collect();
        assert_eq!(names, ["image.png", "räkning 日本.pdf", "notes.txt"]);
        assert_eq!(m.attachments[1].data.as_deref(), Some(&data[..]));
        assert_eq!(m.attachments[2].data.as_deref(), Some(&b"a\nb\r\n.\r\n\xff"[..]));
        assert_eq!(m.attachments[0].content_id.as_deref(), Some("logo@x"));
    }

    #[test]
    fn nothing_typed_or_received_can_add_a_header() {
        let mut d = draft(Mode::Reply);
        d.subject = "Hi\r\nBcc: evil@x.com".into();
        let mut parent = sample();
        parent.message_id = Some("2@x.com".into());
        let files = vec![File { name: "a\r\nX-Evil: 1.txt".into(), mime: "text/x\r\nX-Evil: 1".into(), data: vec![1] }];
        let out = build(&d, Some(&parent), files, vec![], &me()).unwrap();
        let raw = String::from_utf8(out.raw).unwrap();
        assert!(!raw.contains("\nBcc:") && !raw.contains("\nX-Evil"), "{raw}");
    }

    #[test]
    fn refuses_what_cannot_be_sent() {
        let mut d = draft(Mode::New);
        d.to.clear();
        assert!(build(&d, None, vec![], vec![], &me()).is_err());
        let mut d = draft(Mode::New);
        d.from = "someone@else.com".into();
        assert!(build(&d, None, vec![], vec![], &me()).is_err());
        let big = File { name: "x".into(), mime: "a/b".into(), data: vec![0; MAX_ATTACHMENTS + 1] };
        assert!(build(&draft(Mode::New), None, vec![big], vec![], &me()).is_err());
    }
}
