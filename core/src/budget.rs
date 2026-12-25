//! Keeps to what Gmail allows one user in a minute. Going over it makes Gmail
//! refuse everything for a while, and refused requests count as well.

use crate::transport::{Payload, Request};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Gmail allows 6,000 units a minute. Some room is left, because it does not
/// count from the same moment.
const ALL: u32 = 5400;
/// What reading lists may use of it. The rest is for what the user is waiting
/// for: opening mail and doing something with it.
const LISTS: u32 = 4200;

/// What Google charges, from its page on Gmail API quotas (December 2026).
pub fn cost(r: &Request) -> u32 {
    let full = r.query.iter().any(|(k, v)| *k == "format" && v == "full");
    let one = r.path.contains('/');
    match (&r.payload, r.path.split('/').next().unwrap_or("")) {
        (Payload::Get, "threads") => if !one { 10 } else if full { 120 } else { 40 },
        (Payload::Get, "messages") => if !one { 5 } else if full { 60 } else { 20 },
        (Payload::Get, "drafts") => 5,
        (Payload::Get, _) => 1,
        (Payload::Post(_), _) if r.path.ends_with("/trash") => 20,
        (Payload::Post(_) | Payload::Delete, _) => 10,
        (Payload::Patch(_), _) => 5,
        (Payload::Send { .. }, _) => 100,
        (Payload::Draft { .. }, _) => 15,
    }
}

fn for_a_list(r: &Request) -> bool {
    r.payload == Payload::Get && r.path.contains('/') && r.query.iter().any(|(k, v)| *k == "format" && v == "metadata")
}

pub struct Budget {
    minute: Duration,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    spent: VecDeque<(Instant, u32)>,
    /// Gmail said it was too much.
    closed_until: Option<Instant>,
}

impl Budget {
    pub fn new(minute: Duration) -> Self {
        Budget { minute, state: Mutex::default() }
    }

    /// Waits until there is room for the request, and counts it.
    pub async fn take(&self, request: &Request) {
        let cost = cost(request);
        let limit = if for_a_list(request) { LISTS } else { ALL };
        while let Some(wait) = self.try_take(cost, limit, Instant::now()) {
            tokio::time::sleep(wait).await;
        }
    }

    /// How long to wait before trying again; `None` if there was room.
    fn try_take(&self, cost: u32, limit: u32, now: Instant) -> Option<Duration> {
        let mut state = self.state.lock().unwrap();
        if let Some(until) = state.closed_until.filter(|t| *t > now) {
            return Some(until - now);
        }
        while state.spent.front().is_some_and(|(at, _)| *at + self.minute <= now) {
            state.spent.pop_front();
        }
        let mut over = (state.spent.iter().map(|(_, c)| c).sum::<u32>() + cost).saturating_sub(limit);
        if over > 0 {
            for (at, c) in &state.spent {
                over = over.saturating_sub(*c);
                if over == 0 {
                    return Some(*at + self.minute - now);
                }
            }
        }
        state.spent.push_back((now, cost));
        None
    }

    /// Nothing more goes out for this long.
    pub fn close(&self, wait: Duration) {
        let until = Instant::now() + wait;
        let mut state = self.state.lock().unwrap();
        state.closed_until = Some(state.closed_until.map_or(until, |t| t.max(until)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_within_the_minute_and_keeps_room_for_the_user() {
        let b = Budget::new(Duration::from_secs(60));
        let start = Instant::now();
        let at = |s: u64| start + Duration::from_secs(s);
        for i in 0..LISTS / 40 {
            assert_eq!(b.try_take(40, LISTS, at(i as u64 / 10)), None);
        }
        assert_eq!(b.try_take(40, LISTS, at(20)), Some(Duration::from_secs(40)), "lists wait for the oldest to run out");
        for _ in 0..(ALL - LISTS) / 60 {
            assert_eq!(b.try_take(60, ALL, at(20)), None, "opening mail goes ahead");
        }
        assert!(b.try_take(60, ALL, at(20)).is_some());
        assert_eq!(b.try_take(40, LISTS, at(81)), None);
    }

    /// 300 requests at once, with a "minute" of 0.4 seconds.
    #[tokio::test]
    async fn a_rush_never_goes_over_what_gmail_allows() {
        let minute = Duration::from_millis(400);
        let b = Budget::new(minute);
        let get = |format: &str| Request { path: "threads/1".into(), query: vec![("format", format.into())], payload: Payload::Get };
        let went = futures::future::join_all((0..300).map(|i| {
            let r = get(if i % 3 == 0 { "full" } else { "metadata" });
            let b = &b;
            async move {
                b.take(&r).await;
                (Instant::now(), cost(&r))
            }
        }))
        .await;
        // Gmail's own count, over any stretch a little shorter than a minute.
        let any = minute - Duration::from_millis(40);
        let most = went.iter().map(|(from, _)| went.iter().filter(|(at, _)| at >= from && *at < *from + any).map(|(_, c)| c).sum::<u32>()).max();
        assert!(went.len() == 300 && most.unwrap() <= 6000, "{most:?}");
    }

    #[test]
    fn waits_when_gmail_says_so() {
        let b = Budget::new(Duration::from_secs(60));
        b.close(Duration::from_secs(8));
        b.close(Duration::from_secs(2));
        assert!(b.try_take(1, ALL, Instant::now()).unwrap() > Duration::from_secs(7));
        assert_eq!(b.try_take(1, ALL, Instant::now() + Duration::from_secs(9)), None);
    }
}
