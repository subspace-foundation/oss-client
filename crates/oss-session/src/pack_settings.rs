//! [Pack settings](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/pack-settings.md):
//! the zone's settings for each pack in the player's arena, which its staff
//! change in game.
//!
//! The session holds the latest complete list for each pack, put together
//! from `SETTINGS` chunks, and drops them all on entering another arena or
//! when the connection closes. [`crate::Session::configure_pack`] sends a
//! change; the zone's answer, or no answer within
//! [`ANSWER_TIMEOUT_MS`], ends it with [`crate::SessionEvent::PackConfigured`].
//! Values are never read here: they are the pack's.

use std::collections::BTreeMap;

use oss_proto::ext::settings::{
    ANSWER_TIMEOUT_SECS, Assembler, Settings, SettingsResult, decode_list,
};
pub use oss_proto::ext::settings::{
    Entries, ListKind, MAX_BYTES, MAX_KEY, MAX_KEYS, MAX_VALUE, Status, valid_key,
};

/// How long the session waits for the zone's answer to a change, in
/// milliseconds.
pub const ANSWER_TIMEOUT_MS: u64 = ANSWER_TIMEOUT_SECS as u64 * 1000;

/// One pack's settings as the session holds them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Held {
    /// The zone's epoch for this arena entry; a change carries it, so the
    /// zone never applies it in another arena.
    pub epoch: u32,
    /// The zone's revision of them: 0 when nothing was ever written.
    pub revision: u32,
    /// The zone says this player may change them (a hint: the zone checks
    /// every change itself).
    pub can_write: bool,
    /// Key to value.
    pub entries: Entries,
}

/// Why [`crate::Session::configure_pack`] sent nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigureError {
    /// No settings are held for the pack: no grant, not in an arena yet, or
    /// not a pack of this session.
    Unavailable,
    /// The zone says this player may not change them.
    Denied,
    /// An earlier change of this pack has no answer yet.
    Busy,
    /// The change is empty or breaks the list rules.
    Invalid,
}

impl ConfigureError {
    /// The reason's name, as the Lua API gives it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Unavailable => "unavailable",
            Self::Denied => "denied",
            Self::Busy => "busy",
            Self::Invalid => "invalid",
        }
    }
}

/// A change waiting for the zone's answer.
#[derive(Debug, Clone, Copy)]
struct Waiting {
    request: u8,
    deadline_ms: u64,
}

/// What a `SETTINGS` or `SETTINGS_RESULT` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Arrived {
    /// Nothing complete yet, or the message was dropped.
    Nothing,
    /// A pack's settings are now the ones held.
    Settings(u16),
    /// The zone answered a change of this pack: `"ok"` or a reason.
    Answer(u16, &'static str),
}

/// The session's pack settings state.
#[derive(Debug, Default)]
pub(crate) struct State {
    held: BTreeMap<u16, Held>,
    assembler: Assembler<(u16, u32, u32, bool)>,
    waiting: BTreeMap<u16, Waiting>,
    last_request: u8,
}

impl State {
    /// The settings held for `pack_idx`.
    pub(crate) fn get(&self, pack_idx: u16) -> Option<&Held> {
        self.held.get(&pack_idx)
    }

    /// Whether a change of `pack_idx` waits for an answer.
    pub(crate) fn is_waiting(&self, pack_idx: u16) -> bool {
        self.waiting.contains_key(&pack_idx)
    }

    /// Drops everything held (another arena, a closed connection). Changes
    /// waiting for an answer end unanswered; the packs that had one.
    pub(crate) fn clear(&mut self) -> Vec<u16> {
        self.held.clear();
        self.assembler.clear();
        std::mem::take(&mut self.waiting).into_keys().collect()
    }

    /// A `SETTINGS` body, for a pack of the session (`listed`).
    pub(crate) fn on_settings(&mut self, body: &[u8], listed: impl Fn(u16) -> bool) -> Arrived {
        let s = match Settings::decode(body) {
            Ok(s) => s,
            Err(e) => {
                log::debug!("dropped a SETTINGS: {e}");
                return Arrived::Nothing;
            }
        };
        let list = match self.assembler.push(s.header(), &s.chunk) {
            Ok(Some((_, list))) => list,
            Ok(None) => return Arrived::Nothing,
            Err(e) => {
                log::debug!("dropped pack settings for pack_idx {}: {e}", s.pack_idx);
                return Arrived::Nothing;
            }
        };
        if !listed(s.pack_idx) {
            log::debug!("dropped pack settings for unlisted pack_idx {}", s.pack_idx);
            return Arrived::Nothing;
        }
        match decode_list(ListKind::Settings, &list) {
            Ok(entries) => {
                self.held.insert(
                    s.pack_idx,
                    Held {
                        epoch: s.epoch,
                        revision: s.revision,
                        can_write: s.can_write,
                        entries,
                    },
                );
                Arrived::Settings(s.pack_idx)
            }
            Err(e) => {
                log::debug!("dropped pack settings for pack_idx {}: {e}", s.pack_idx);
                Arrived::Nothing
            }
        }
    }

    /// A `SETTINGS_RESULT` body. One for no change waiting is ignored.
    pub(crate) fn on_result(&mut self, body: &[u8]) -> Arrived {
        let r = match SettingsResult::decode(body) {
            Ok(r) => r,
            Err(e) => {
                log::debug!("dropped a SETTINGS_RESULT: {e}");
                return Arrived::Nothing;
            }
        };
        match self.waiting.get(&r.pack_idx) {
            Some(w) if w.request == r.request => {
                self.waiting.remove(&r.pack_idx);
                Arrived::Answer(r.pack_idx, r.status.name())
            }
            _ => {
                log::debug!(
                    "ignored a SETTINGS_RESULT for pack_idx {} request {}: none waiting",
                    r.pack_idx,
                    r.request
                );
                Arrived::Nothing
            }
        }
    }

    /// Checks a change of `pack_idx` before it is sent.
    pub(crate) fn check(&self, pack_idx: u16, changes: &Entries) -> Result<&Held, ConfigureError> {
        let held = self
            .held
            .get(&pack_idx)
            .ok_or(ConfigureError::Unavailable)?;
        if !held.can_write {
            return Err(ConfigureError::Denied);
        }
        if self.waiting.contains_key(&pack_idx) {
            return Err(ConfigureError::Busy);
        }
        if changes.is_empty() || changes.len() > MAX_KEYS {
            return Err(ConfigureError::Invalid);
        }
        Ok(held)
    }

    /// The next request id (1 to 255), now waiting for an answer for
    /// `pack_idx` until `now_ms` plus [`ANSWER_TIMEOUT_MS`].
    pub(crate) fn start(&mut self, pack_idx: u16, now_ms: u64) -> u8 {
        self.last_request = self.last_request.checked_add(1).unwrap_or(1);
        self.waiting.insert(
            pack_idx,
            Waiting {
                request: self.last_request,
                deadline_ms: now_ms + ANSWER_TIMEOUT_MS,
            },
        );
        self.last_request
    }

    /// Forgets a change that was not sent after all.
    pub(crate) fn cancel(&mut self, pack_idx: u16) {
        self.waiting.remove(&pack_idx);
    }

    /// Changes whose answer is overdue at `now_ms`: they end, and their
    /// packs are returned.
    pub(crate) fn overdue(&mut self, now_ms: u64) -> Vec<u16> {
        let late: Vec<u16> = self
            .waiting
            .iter()
            .filter(|(_, w)| now_ms >= w.deadline_ms)
            .map(|(p, _)| *p)
            .collect();
        for p in &late {
            self.waiting.remove(p);
        }
        late
    }
}

#[cfg(test)]
mod tests {
    use oss_proto::ext::settings::{SettingsResult, split_settings};

    use super::*;

    fn entries(pairs: &[(&str, &str)]) -> Entries {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.as_bytes().to_vec()))
            .collect()
    }

    #[test]
    fn a_list_in_chunks_is_held_once_complete() {
        let mut s = State::default();
        let big = entries(&[("course.1", &"x".repeat(900)), ("mode", "2")]);
        let bodies = split_settings(3, 2, 7, true, &big, 480).unwrap();
        assert!(bodies.len() > 2);
        let (last, rest) = bodies.split_last().unwrap();
        for b in rest {
            assert_eq!(s.on_settings(b, |_| true), Arrived::Nothing);
        }
        assert_eq!(s.on_settings(last, |_| true), Arrived::Settings(3));
        let held = s.get(3).unwrap();
        assert_eq!((held.epoch, held.revision, held.can_write), (2, 7, true));
        assert_eq!(held.entries, big);
    }

    #[test]
    fn unlisted_packs_and_bad_lists_are_dropped() {
        let mut s = State::default();
        let body = &split_settings(9, 1, 1, false, &entries(&[("a", "1")]), 480).unwrap()[0];
        assert_eq!(s.on_settings(body, |p| p != 9), Arrived::Nothing);
        assert!(s.get(9).is_none());
        // A list whose keys are out of order decodes to nothing.
        let mut bad = body.clone();
        let n = bad.len();
        bad[n - 1] = 0xff;
        bad.truncate(n - 3);
        assert_eq!(s.on_settings(&bad, |_| true), Arrived::Nothing);
    }

    #[test]
    fn answers_match_the_waiting_request_and_time_out() {
        let mut s = State::default();
        let body = &split_settings(3, 1, 1, true, &entries(&[]), 480).unwrap()[0];
        s.on_settings(body, |_| true);
        let change = entries(&[("a", "1")]);
        assert!(s.check(3, &change).is_ok());
        assert_eq!(s.check(3, &Entries::new()), Err(ConfigureError::Invalid));
        assert_eq!(
            s.check(4, &change).unwrap_err(),
            ConfigureError::Unavailable
        );
        let request = s.start(3, 1_000);
        assert_eq!(s.check(3, &change).unwrap_err(), ConfigureError::Busy);
        let mut wrong = Vec::new();
        SettingsResult {
            pack_idx: 3,
            request: request.wrapping_add(1),
            status: Status::Ok,
            revision: 2,
        }
        .encode(&mut wrong)
        .unwrap();
        assert_eq!(s.on_result(&wrong), Arrived::Nothing);
        let mut right = Vec::new();
        SettingsResult {
            pack_idx: 3,
            request,
            status: Status::Stale,
            revision: 2,
        }
        .encode(&mut right)
        .unwrap();
        assert_eq!(s.on_result(&right), Arrived::Answer(3, "stale"));
        assert_eq!(s.on_result(&right), Arrived::Nothing);
        s.start(3, 1_000);
        assert!(s.overdue(10_999).is_empty());
        assert_eq!(s.overdue(11_000), vec![3]);
        assert!(!s.is_waiting(3));
    }

    #[test]
    fn request_ids_skip_zero() {
        let mut s = State {
            last_request: 255,
            ..State::default()
        };
        assert_eq!(s.start(1, 0), 1);
        assert_eq!(s.clear(), vec![1]);
    }
}
