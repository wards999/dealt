//! Holds outgoing mail for a few seconds so that sending can be undone.
//!
//! A message leaves the box exactly once: either the timer takes it to send it,
//! or undo takes it to stop it.

use crate::compose::Outgoing;
use std::collections::HashMap;
use std::sync::Mutex;

#[derive(Default)]
pub struct Outbox {
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    next_id: u64,
    held: HashMap<u64, Outgoing>,
    /// Taken for sending, answer not in yet.
    sending: usize,
}

impl Outbox {
    pub fn hold(&self, message: Outgoing) -> u64 {
        let mut inner = self.inner.lock().unwrap();
        inner.next_id += 1;
        let id = inner.next_id;
        inner.held.insert(id, message);
        id
    }

    /// True if the message was stopped in time.
    pub fn undo(&self, id: u64) -> bool {
        self.inner.lock().unwrap().held.remove(&id).is_some()
    }

    /// Takes a message to send it. Follow with [`Outbox::sent`].
    pub fn take(&self, id: u64) -> Option<Outgoing> {
        let mut inner = self.inner.lock().unwrap();
        let message = inner.held.remove(&id)?;
        inner.sending += 1;
        Some(message)
    }

    pub fn sent(&self) {
        self.inner.lock().unwrap().sending -= 1;
    }

    /// Stops everything still held. Returns which messages those were.
    pub fn stop_all(&self) -> Vec<u64> {
        self.inner.lock().unwrap().held.drain().map(|(id, _)| id).collect()
    }

    /// Nothing is waiting or on its way.
    pub fn is_idle(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.held.is_empty() && inner.sending == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message() -> Outgoing {
        Outgoing { raw: vec![1], thread_id: None }
    }

    #[test]
    fn a_message_is_either_sent_or_undone() {
        let outbox = Outbox::default();
        let (a, b) = (outbox.hold(message()), outbox.hold(message()));
        assert!(outbox.undo(a) && !outbox.undo(a));
        assert!(outbox.take(a).is_none(), "an undone message is never sent");
        assert!(outbox.take(b).is_some());
        assert!(!outbox.undo(b) && outbox.take(b).is_none(), "a sent message is sent once");
        assert!(!outbox.is_idle(), "still on its way");
        outbox.sent();
        assert!(outbox.is_idle());

        let c = outbox.hold(message());
        assert_eq!(outbox.stop_all(), [c]);
        assert!(outbox.take(c).is_none() && outbox.is_idle(), "stopped, so never sent");
    }
}
