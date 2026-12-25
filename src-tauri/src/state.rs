use mailcore::client::Client;
use mailcore::compose::{random_token, EditorImage, File, InlineFile, Outgoing};
use mailcore::html::ImageRef;
use mailcore::images::ImageFetcher;
use mailcore::message::Message;
use mailcore::outbox::Outbox;
use mailcore::triage::Choices;
use mailcore::{Error, Result};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::Notify;

/// Where the reading pane loads pictures from. The app answers these requests
/// itself; see `images`.
pub const IMAGE_BASE: &str = if cfg!(windows) { "http://mailimg.localhost/" } else { "mailimg://localhost/" };

const KEEP_IMAGES: usize = 5000;

/// The interface names a mailbox by its place in the list with every request, as
/// IDs of mail and labels mean nothing in another one.
#[derive(Clone)]
pub struct Mailbox {
    pub service: &'static str,
    pub client: Arc<Client>,
}

pub struct Previewed {
    pub id: u64,
    pub client: Arc<Client>,
    pub message: Outgoing,
}

pub struct App {
    mailboxes: Mutex<Vec<Mailbox>>,
    /// The built-in sample mailboxes are open instead of a real one.
    pub sample: AtomicBool,
    pub outbox: Outbox,
    /// The message in the preview. Nothing else can be sent.
    pub previewed: Mutex<Option<Previewed>>,
    /// The app closes as soon as the mail on its way is out.
    pub closing: AtomicBool,
    /// Something typed is not in Gmail's Drafts yet.
    pub writing: AtomicBool,
    /// Counts attempts to close, so a late reminder knows it is out of date.
    pub close_attempt: AtomicU64,
    pub stop_sign_in: Notify,
    pub fetcher: ImageFetcher,
    images: Mutex<BTreeMap<u64, Picture>>,
    files: Mutex<HashMap<u64, Arc<File>>>,
    counter: AtomicU64,
    /// What the user sorted by hand; `None` until it is read from its file.
    pub choices: Mutex<Option<Choices>>,
}

#[derive(Clone)]
pub enum Picture {
    Remote(String),
    Inline { client: Arc<Client>, message: String, part: String },
}

impl App {
    pub fn new() -> Result<Self> {
        Ok(App {
            mailboxes: Mutex::default(),
            sample: AtomicBool::new(false),
            outbox: Outbox::default(),
            previewed: Mutex::default(),
            closing: AtomicBool::new(false),
            writing: AtomicBool::new(false),
            close_attempt: AtomicU64::new(0),
            stop_sign_in: Notify::new(),
            fetcher: ImageFetcher::new()?,
            images: Mutex::default(),
            files: Mutex::default(),
            counter: AtomicU64::new(1),
            choices: Mutex::default(),
        })
    }

    pub fn mailboxes(&self) -> Vec<Mailbox> {
        self.mailboxes.lock().unwrap().clone()
    }

    pub fn client(&self, mailbox: usize) -> Result<Arc<Client>> {
        let all = self.mailboxes.lock().unwrap();
        all.get(mailbox)
            .map(|m| m.client.clone())
            .ok_or_else(|| Error::SignedOut("Please sign in.".into()))
    }

    pub fn set_mailboxes(&self, mailboxes: Vec<Mailbox>, sample: bool) {
        *self.mailboxes.lock().unwrap() = mailboxes;
        self.sample.store(sample, Ordering::SeqCst);
        *self.choices.lock().unwrap() = None;
        *self.previewed.lock().unwrap() = None;
        self.images.lock().unwrap().clear();
        self.files.lock().unwrap().clear();
    }

    pub fn next(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::SeqCst)
    }

    /// Gives a picture an address the reading pane can load. Only pictures
    /// registered here can be loaded at all.
    pub fn register(&self, client: &Arc<Client>, message: &Message, image: ImageRef) -> Option<String> {
        let picture = match image {
            ImageRef::Remote(url) => Picture::Remote(url),
            ImageRef::Inline(cid) => Picture::Inline {
                client: client.clone(),
                message: message.id.clone(),
                part: message.inline_part(&cid)?.part_id.clone(),
            },
        };
        let id = self.next();
        let mut images = self.images.lock().unwrap();
        images.insert(id, picture);
        while images.len() > KEEP_IMAGES {
            images.pop_first();
        }
        Some(format!("{IMAGE_BASE}{id}"))
    }

    /// The same for an attached picture that the text does not show.
    pub fn register_part(&self, client: &Arc<Client>, message: &Message, part: &str) -> Option<String> {
        let part = message.attachments.iter().find(|a| a.part_id == part)?.part_id.clone();
        let id = self.next();
        let picture = Picture::Inline { client: client.clone(), message: message.id.clone(), part };
        self.images.lock().unwrap().insert(id, picture);
        Some(format!("{IMAGE_BASE}{id}"))
    }

    pub fn picture(&self, id: u64) -> Option<Picture> {
        self.images.lock().unwrap().get(&id).cloned()
    }

    pub fn add_file(&self, file: File) -> u64 {
        let id = self.next();
        self.files.lock().unwrap().insert(id, Arc::new(file));
        id
    }

    pub fn files(&self, ids: &[u64]) -> Result<Vec<File>> {
        let files = self.files.lock().unwrap();
        ids.iter()
            .map(|id| {
                let f = files.get(id).ok_or_else(|| Error::invalid("An attachment is missing. Attach it again."))?;
                Ok(File { name: f.name.clone(), mime: f.mime.clone(), data: f.data.clone() })
            })
            .collect()
    }

    pub fn file(&self, id: u64) -> Option<Arc<File>> {
        self.files.lock().unwrap().get(&id).cloned()
    }

    /// Photos placed in a message, under the address the editor shows them by.
    pub fn photos(&self, ids: &[u64]) -> Result<Vec<EditorImage>> {
        let files = self.files(ids)?;
        Ok(ids
            .iter()
            .zip(files)
            .map(|(id, f)| EditorImage {
                src: format!("{IMAGE_BASE}{id}"),
                file: InlineFile { cid: format!("{}@photo", random_token()), mime: f.mime, data: f.data },
            })
            .collect())
    }

    pub fn drop_files(&self, ids: &[u64]) {
        self.files.lock().unwrap().retain(|id, _| !ids.contains(id));
    }
}
