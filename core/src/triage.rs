//! Sorts mail by what it needs from the user. Plain rules, no guessing beyond
//! them; what the user moves by hand always wins.

use crate::address::Address;
use crate::html;
use crate::message::{Message, Origin, Sender, ThreadSummary};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};

/// In the order the home screen shows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    /// Someone is waiting for the user.
    Reply,
    /// The user is waiting for someone.
    Waiting,
    Person,
    Bill,
    News,
    Update,
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    #[serde(flatten)]
    pub thread: ThreadSummary,
    pub place: Place,
    /// The sentence that asks for something.
    pub ask: Option<String>,
    /// Who else wrote here last; what "always sort this sender" applies to.
    pub sender: Option<Sender>,
    /// Address of whoever this is about, also when the user wrote last.
    pub person: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct Home {
    pub threads: Vec<Item>,
    /// The inbox holds more than was looked at.
    pub more: bool,
}

const KEEP_CHOICES: usize = 2000;
const KEEP_LABELS: usize = 20;

/// What the user sorted by hand. Goes in a file, so it holds no mail content:
/// Gmail's IDs, and senders as hashes. Only the safe senders are there by
/// address, because the user has to be able to look through them.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    threads: HashMap<String, Choice>,
    senders: HashMap<String, Place>,
    /// Addresses whose remote images show without asking.
    safe_senders: BTreeSet<String>,
    /// The labels put on last in each mailbox, newest first, by ID.
    used_labels: HashMap<String, Vec<String>>,
    counter: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Choice {
    /// Counts only until a newer message arrives.
    last: String,
    needs_reply: bool,
    order: u64,
}

fn sender_key(email: &str) -> String {
    let hash = Sha256::digest(email.trim().to_ascii_lowercase().as_bytes());
    hash[..12].iter().map(|b| format!("{b:02x}")).collect()
}

impl Choices {
    pub fn thread(&self, t: &ThreadSummary) -> Option<bool> {
        self.threads.get(&t.id).filter(|c| c.last == t.last_message_id).map(|c| c.needs_reply)
    }

    /// `None` goes back to the rules. Returns what was chosen before.
    pub fn set_thread(&mut self, id: &str, last: &str, needs_reply: Option<bool>) -> Option<bool> {
        let before = self.threads.remove(id).filter(|c| c.last == last).map(|c| c.needs_reply);
        if let Some(needs_reply) = needs_reply {
            self.counter += 1;
            self.threads.insert(id.into(), Choice { last: last.into(), needs_reply, order: self.counter });
        }
        while self.threads.len() > KEEP_CHOICES {
            let oldest = self.threads.iter().min_by_key(|(_, c)| c.order).map(|(id, _)| id.clone());
            self.threads.remove(&oldest.expect("it is not empty"));
        }
        before
    }

    pub fn set_sender(&mut self, email: &str, place: Option<Place>) -> Option<Place> {
        let key = sender_key(email);
        match place {
            Some(p) => self.senders.insert(key, p),
            None => self.senders.remove(&key),
        }
    }

    pub fn use_labels(&mut self, mailbox: &str, ids: &[String]) {
        let list = self.used_labels.entry(sender_key(mailbox)).or_default();
        list.retain(|id| !ids.contains(id));
        list.splice(0..0, ids.iter().cloned());
        list.truncate(KEEP_LABELS);
    }

    pub fn used_labels(&self, mailbox: &str) -> Vec<String> {
        self.used_labels.get(&sender_key(mailbox)).cloned().unwrap_or_default()
    }

    pub fn set_pictures(&mut self, email: &str, always: bool) {
        let email = email.trim().to_ascii_lowercase();
        if always {
            self.safe_senders.insert(email);
        } else {
            self.safe_senders.remove(&email);
        }
    }

    pub fn safe_senders(&self) -> Vec<String> {
        self.safe_senders.iter().cloned().collect()
    }

    pub fn wants_pictures(&self, email: &str) -> bool {
        self.safe_senders.contains(&email.trim().to_ascii_lowercase())
    }
}

const ROBOTS: [&str; 17] = [
    "alert", "alerts", "automated", "billing", "bounce", "invoice", "invoices", "mailer", "news", "newsletter",
    "notice", "notification", "notifications", "receipt", "receipts", "statement", "updates",
];
const BILLS: [&str; 22] = [
    "invoice", "invoices", "billing", "bill", "receipt", "receipts", "payment", "order", "statement", "refund",
    "facture", "rechnung", "quittung", "factura", "recibo", "fattura", "ricevuta", "fatura", "factuur", "faktura",
    "kvitto", "kvittering",
];

fn words(s: &str) -> impl Iterator<Item = String> + '_ {
    s.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase)
}

/// Where mail from this sender goes when nobody is waiting for anything.
pub fn kind(o: &Origin, subject: &str, choices: &Choices) -> Place {
    let Some(from) = &o.from else { return Place::Person };
    if let Some(chosen) = choices.senders.get(&sender_key(&from.email)) {
        return *chosen;
    }
    let local = from.email.split('@').next().unwrap_or("");
    let joined: String = local.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let no_reply = joined.contains("noreply") || joined.contains("donotreply");
    let category = |name: &str| o.labels.iter().any(|l| l.strip_prefix("CATEGORY_") == Some(name));
    let promotion = category("PROMOTIONS");
    let update = category("UPDATES") || category("SOCIAL");
    let robot = no_reply || words(local).any(|w| ROBOTS.contains(&w.as_str()));
    // A list the user takes part in is a conversation, not a newsletter.
    if !robot && (o.took_part || !(o.list || o.automatic || promotion || update)) {
        return Place::Person;
    }
    if promotion {
        Place::News
    } else if words(subject).chain(words(local)).any(|w| BILLS.contains(&w.as_str())) {
        Place::Bill
    } else if (o.list && !update) || words(local).any(|w| w == "news" || w == "newsletter") {
        Place::News
    } else {
        Place::Update
    }
}

/// What the sender wrote in this message, without what it quotes.
pub fn own_text(m: &Message) -> String {
    // Plain text keeps its line breaks, which show what is quoted.
    let plain = m.html.is_empty() || m.html.starts_with(html::PLAIN_TEXT);
    let text = if plain { m.text.clone() } else { html::to_text(&html::split_quote(&m.html).0) };
    let mut own = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        let ends = l == "--"
            || l.starts_with("-----")
            || l.starts_with("_____")
            || l.starts_with("From: ")
            || (l.ends_with(':') && ["wrote:", "a écrit :", "a écrit:", "schrieb:", "escribió:", "ha scritto:"].iter().any(|w| l.ends_with(w)));
        if ends {
            break;
        }
        if !l.starts_with('>') {
            own.push(l);
        }
    }
    own.join("\n")
}

const REQUESTS: [&str; 9] = [
    "let me know", "get back to me", "please confirm", "please reply", "please send", "can you", "could you", "would you", "rsvp",
];
const GREETINGS: [&str; 9] = [
    "how are you", "how's it going", "how is it going", "how are things", "ça va", "wie geht", "come stai", "cómo estás", "hope you",
];
const ASK_LENGTH: usize = 160;

/// The first sentence that asks something, if there is one.
pub fn find_ask(text: &str) -> Option<String> {
    text.split("\n\n").find_map(|paragraph| {
        let plain: Vec<&str> = paragraph
            .split_whitespace()
            .filter(|w| !w.contains("://") && !w.starts_with("www."))
            .collect();
        sentences(&plain.join(" ")).into_iter().find(|s| {
            let lower = s.to_lowercase();
            let question = s.ends_with(['?', '？', '؟']);
            let greeting = s.chars().count() < 45 && GREETINGS.iter().any(|g| lower.contains(g));
            s.chars().filter(|c| c.is_alphabetic()).count() > 1
                && !greeting
                && (question || REQUESTS.iter().any(|r| lower.contains(r)))
        })
    })
    .map(|s| match s.char_indices().nth(ASK_LENGTH) {
        Some((end, _)) => format!("{}…", s[..end].trim_end()),
        None => s,
    })
}

fn sentences(line: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut now = String::new();
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        now.push(c);
        let wide = matches!(c, '。' | '？');
        let end = matches!(c, '.' | '!' | '?' | '؟') && chars.peek().is_none_or(|n| n.is_whitespace());
        if wide || end {
            all.push(std::mem::take(&mut now).trim().to_string());
        }
    }
    all.push(now.trim().to_string());
    all.retain(|s| !s.is_empty());
    all
}

pub fn sender(a: &Address) -> Sender {
    Sender { name: a.display_name().into(), email: a.email.clone(), unread: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(text: &str) -> String {
        find_ask(text).unwrap_or_default()
    }

    #[test]
    fn remembers_the_labels_used_last() {
        // A file from before there was such a list.
        let mut c: Choices = serde_json::from_str(r#"{"safe_senders":["ann@x.com"],"counter":3}"#).unwrap();
        let ids = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(c.used_labels("me@x.com").is_empty() && c.wants_pictures("ann@x.com"));
        c.use_labels("me@x.com", &ids(&["a", "b"]));
        c.use_labels("Me@x.com", &ids(&["c"]));
        c.use_labels("me@x.com", &ids(&["b"]));
        assert_eq!(c.used_labels("me@x.com"), ["b", "c", "a"]);
        assert!(c.used_labels("other@x.com").is_empty());
        for i in 0..30 {
            c.use_labels("me@x.com", &[i.to_string()]);
        }
        assert_eq!((c.used_labels("me@x.com").len(), c.used_labels("me@x.com")[0].as_str()), (KEEP_LABELS, "29"));
        assert!(!serde_json::to_string(&c).unwrap().contains("me@x.com"));
    }

    #[test]
    fn finds_what_is_being_asked() {
        assert_eq!(ask("Perfect. Sam, are you in?\n\nMap: https://x.com/a?b=1"), "Sam, are you in?");
        assert_eq!(ask("Ça te dirait, un café mardi ? À bientôt"), "Ça te dirait, un café mardi ?");
        assert_eq!(ask("Can one of you\ndrive on Friday?"), "Can one of you drive on Friday?");
        assert_eq!(ask("Hi! How are you? Please send the form by 5.30 today."), "Please send the form by 5.30 today.");
        assert_eq!(ask("会議は何時ですか？よろしく"), "会議は何時ですか？");
        for no in ["Thanks, see you there.", "See https://x.com/?q=1 for more", "How are you?", "?", ""] {
            assert_eq!(ask(no), "", "{no}");
        }
        assert!(ask(&format!("{}é?", "é ".repeat(300))).ends_with('…'));
    }

    #[test]
    fn ignores_questions_that_are_only_quoted() {
        let own = |html: &str| {
            let mut m = crate::message::parse_message(&serde_json::json!({}));
            m.html = html.into();
            m.text = "Yes.\n\n> Are you in?".into();
            find_ask(&own_text(&m))
        };
        assert_eq!(own("<div>Yes.</div><div class=\"gmail_quote\">Are you in?</div>"), None);
        assert_eq!(own(&html::from_text("Yes.\n\n> Are you in?")), None);
        assert_eq!(own("<p>Yes.</p><p>On Monday Ann wrote:</p><blockquote>Are you in?</blockquote>"), None);
        assert_eq!(own("<p>Yes.</p><hr><p><b>From:</b> Ann</p><p>Are you in?</p>"), None);
        assert_eq!(own("<p>Yes. Are you?</p>").as_deref(), Some("Are you?"));
    }

    #[test]
    fn tells_people_from_machines() {
        let mail = |from: &str| Origin { from: Some(Address::new("", from)), ..Origin::default() };
        let none = Choices::default();
        let of = |o: &Origin, subject: &str| kind(o, subject, &none);
        assert_eq!(of(&mail("ann@x.com"), "Your invoice question"), Place::Person);
        assert_eq!(of(&mail("Do-Not-Reply@x.com"), "Hello"), Place::Update);
        assert_eq!(of(&mail("billing@x.com"), "December"), Place::Bill);
        assert_eq!(of(&mail("no.reply@x.com"), "Votre facture"), Place::Bill);
        let list = Origin { list: true, ..mail("hello@shop.com") };
        assert_eq!(of(&list, "This week"), Place::News);
        assert_eq!(of(&Origin { took_part: true, ..list.clone() }, "This week"), Place::Person);
        let promo = Origin { labels: vec!["CATEGORY_PROMOTIONS".into()], ..list.clone() };
        assert_eq!(of(&promo, "Order now"), Place::News);
        let update = Origin { labels: vec!["CATEGORY_UPDATES".into()], ..list };
        assert_eq!(of(&update, "Your parcel"), Place::Update);
    }

    #[test]
    fn choices_win_until_a_new_message_and_hold_no_addresses() {
        let mut c = Choices::default();
        assert_eq!(c.set_sender("Ann@X.com", Some(Place::News)), None);
        let ann = Origin { from: Some(Address::new("", "ann@x.com")), ..Origin::default() };
        assert_eq!(kind(&ann, "", &c), Place::News);
        assert_eq!(c.set_thread("t", "m1", Some(false)), None);
        assert_eq!(c.set_thread("t", "m2", Some(true)), None, "that was about an older message");
        assert_eq!(c.set_thread("t", "m2", None), Some(true));
        let saved = serde_json::to_string(&c).unwrap();
        assert!(!saved.to_lowercase().contains("ann") && !saved.contains('@'));
        assert_eq!(kind(&ann, "", &serde_json::from_str(&saved).unwrap()), Place::News);
        assert_eq!(c.set_sender("ann@x.com", None), Some(Place::News));
        assert!(!serde_json::to_string(&c).unwrap().contains('@'));
        c.set_pictures("Ann@X.com", true);
        c.set_pictures("ann@x.com ", true);
        assert_eq!(c.safe_senders(), ["ann@x.com"]);
        assert!(c.wants_pictures("ann@x.com") && !c.wants_pictures("bob@x.com"));
        let read: Choices = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert!(read.wants_pictures("ann@x.com"));
        c.set_pictures("ann@x.com", false);
        assert!(!c.wants_pictures("ann@x.com"));
        assert!(serde_json::from_str::<Choices>("{\"counter\":3}").is_ok(), "files from before are still read");

        for i in 0..KEEP_CHOICES + 5 {
            c.set_thread(&i.to_string(), "m", Some(false));
        }
        assert!(c.threads.len() == KEEP_CHOICES && !c.threads.contains_key("4") && c.threads.contains_key("5"));
    }
}
