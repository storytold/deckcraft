//! The bookkeeping of confirmed saves for the host bridge, kept free of `web_sys` so it is tested
//! natively. A `.deckcraft` save posted to the page waits for the page's `saved { id }`; with no
//! answer within [`SAVE_ACK_TIMEOUT_MS`] it is reported failed and its presentation stays unsaved.

use std::collections::BTreeMap;
use std::hash::{Hash as _, Hasher as _};

/// How long the page has to answer a `deckcraft:save` with `deckcraft:saved` (milliseconds).
pub const SAVE_ACK_TIMEOUT_MS: f64 = 30_000.0;

struct Waiting<T> {
    name: String,
    /// The time (ms) after which an answer no longer counts.
    deadline: f64,
    /// What a confirmation applies to, attached once the presentation is found.
    payload: Option<T>,
}

/// Saves posted to the page and not yet confirmed, each carrying `T`.
pub struct SaveAcks<T> {
    /// The id of the last save posted; ids rise with each post, so they also order the saves.
    last_id: u64,
    waiting: BTreeMap<u64, Waiting<T>>,
}

impl<T> Default for SaveAcks<T> {
    fn default() -> Self {
        Self { last_id: 0, waiting: BTreeMap::new() }
    }
}

impl<T> SaveAcks<T> {
    /// Records the save of `name` posted at `now`; returns the id the page echoes back.
    pub fn posted(&mut self, name: &str, now: f64) -> u64 {
        self.last_id += 1;
        let deadline = now + SAVE_ACK_TIMEOUT_MS;
        self.waiting.insert(self.last_id, Waiting { name: name.to_string(), deadline, payload: None });
        self.last_id
    }

    /// Attaches what a confirmation of `id` applies to.
    pub fn attach(&mut self, id: u64, payload: T) {
        if let Some(entry) = self.waiting.get_mut(&id) {
            entry.payload = Some(payload);
        }
    }

    /// Whether a `saved` for `id` arriving at `now` counts: the save is still waiting and its
    /// deadline has not passed. A late answer does not count, so the timeout is what gets reported.
    pub fn counts(&self, id: u64, now: f64) -> bool {
        self.waiting.get(&id).is_some_and(|entry| now < entry.deadline)
    }

    /// The page confirmed `id`: the save is no longer waiting. Returns what was attached, `None`
    /// inside when nothing was (the presentation it applies to is no longer found), or `None` when
    /// no such save is waiting.
    pub fn confirm(&mut self, id: u64) -> Option<Option<T>> {
        self.waiting.remove(&id).map(|entry| entry.payload)
    }

    /// Forgets `id`, whose post failed.
    pub fn forget(&mut self, id: u64) {
        self.waiting.remove(&id);
    }

    /// Saves past their deadline at `now`: removed and returned as `(id, name)`.
    pub fn expire(&mut self, now: f64) -> Vec<(u64, String)> {
        let late: Vec<u64> = self.waiting.iter().filter(|(_, entry)| now >= entry.deadline).map(|(id, _)| *id).collect();
        late.into_iter().filter_map(|id| self.waiting.remove(&id).map(|entry| (id, entry.name))).collect()
    }

    /// Whether any save is still waiting for the page.
    pub fn waiting(&self) -> bool {
        !self.waiting.is_empty()
    }
}

/// A hash of saved bytes, to tell which presentation a posted save holds: its bytes now are the
/// bytes that were posted.
pub fn bytes_hash(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_waits_for_its_own_confirmation() {
        let mut acks = SaveAcks::<&str>::default();
        let id = acks.posted("Deck.deckcraft", 0.0);
        acks.attach(id, "snapshot");
        assert!(!acks.counts(id + 1, 0.0), "an unknown id confirms nothing");
        assert!(acks.waiting());
        assert!(acks.counts(id, 1.0));
        assert_eq!(acks.confirm(id), Some(Some("snapshot")));
        assert!(!acks.waiting());
        assert_eq!(acks.confirm(id), None, "a confirmation counts once");
        assert!(!acks.counts(id, 1.0));
    }

    #[test]
    fn a_confirmation_without_an_attached_presentation_is_consumed_and_applies_nothing() {
        let mut acks = SaveAcks::<&str>::default();
        let id = acks.posted("Deck.deckcraft", 0.0);
        assert_eq!(acks.confirm(id), Some(None));
        assert!(!acks.waiting());
    }

    #[test]
    fn ids_rise_with_each_post() {
        let mut acks = SaveAcks::<()>::default();
        let first = acks.posted("a.deckcraft", 0.0);
        let second = acks.posted("b.deckcraft", 0.0);
        assert!(first < second);
    }

    #[test]
    fn an_unanswered_save_times_out_and_a_late_answer_does_not_count() {
        let mut acks = SaveAcks::<()>::default();
        let id = acks.posted("Deck.deckcraft", 1_000.0);
        let deadline = 1_000.0 + SAVE_ACK_TIMEOUT_MS;
        assert!(acks.counts(id, deadline - 1.0));
        assert!(!acks.counts(id, deadline), "an answer at the deadline is late");
        assert!(acks.expire(deadline - 1.0).is_empty());
        assert_eq!(acks.expire(deadline), vec![(id, "Deck.deckcraft".to_string())]);
        assert!(!acks.counts(id, deadline + 1.0), "a late confirmation is refused: the save was reported failed");
        assert_eq!(acks.confirm(id), None);
    }

    #[test]
    fn a_failed_post_is_forgotten() {
        let mut acks = SaveAcks::<()>::default();
        let id = acks.posted("Deck.deckcraft", 0.0);
        acks.forget(id);
        assert!(!acks.waiting());
        assert!(acks.expire(SAVE_ACK_TIMEOUT_MS * 2.0).is_empty(), "nothing is reported for a post that never left");
    }

    #[test]
    fn bytes_hash_tells_saves_apart() {
        assert_eq!(bytes_hash(b"deck"), bytes_hash(b"deck"));
        assert_ne!(bytes_hash(b"deck"), bytes_hash(b"deck!"));
    }
}
