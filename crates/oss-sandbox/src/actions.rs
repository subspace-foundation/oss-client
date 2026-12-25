//! Pack actions (lua-client-api 0.19.0, "Actions"): named things the player
//! does, which the player binds to keys in the client's key map.
//!
//! [`Actions`] holds the actions one pack has declared now, and
//! [`Bindings`] the player's saved bindings for that pack in a zone. The
//! client keeps the bindings on the player's machine and never sends them.
//! [`Board`] is what every running pack holds, so that no key has two
//! holders across packs.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// The most actions a pack has declared at once.
pub const MAX_ACTIONS: usize = 32;

/// The most saved bindings a pack has in a zone (0.19.1).
pub const MAX_BINDINGS: usize = 64;

/// Whether `id` may name an action: 1 to 32 characters, each a lower-case
/// ASCII letter, a digit, `_`, `.` or `-`.
pub fn valid_id(id: &[u8]) -> bool {
    (1..=32).contains(&id.len())
        && id
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_.-".contains(b))
}

/// Whether `text` may be an action's label (`max` 40) or group (`max` 24):
/// UTF-8 of 1 to `max` code points, none a control character (U+0000 to
/// U+001F, U+007F to U+009F).
pub fn valid_text(text: &[u8], max: usize) -> bool {
    let Ok(s) = std::str::from_utf8(text) else {
        return false;
    };
    let n = s.chars().count();
    (1..=max).contains(&n) && !s.chars().any(|c| c.is_control())
}

/// An action the pack has declared.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    /// What the key map shows.
    pub label: String,
    /// The heading the key map shows it under.
    pub group: Option<String>,
    /// The key the pack suggests.
    pub suggested: Option<String>,
    /// The key it is bound to now.
    pub key: Option<String>,
    /// When it was declared ([`Bindings`]' clock): a saved binding keeps
    /// this as its last use.
    pub declared_at: u64,
}

/// The actions a pack has declared now, by id.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Actions(BTreeMap<String, Action>);

impl Actions {
    /// The action `id`, if declared.
    pub fn get(&self, id: &str) -> Option<&Action> {
        self.0.get(id)
    }

    /// Every declared action, by id.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Action)> {
        self.0.iter()
    }

    /// How many are declared.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether none is declared.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The declared action bound to `key`, if any.
    pub fn holding(&self, key: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(_, a)| a.key.as_deref() == Some(key))
            .map(|(id, _)| id.as_str())
    }

    /// Whether `id` is declared.
    pub fn declared(&self, id: &str) -> bool {
        self.0.contains_key(id)
    }

    #[cfg_attr(not(feature = "lua"), allow(dead_code))]
    pub(crate) fn insert(&mut self, id: String, a: Action) {
        self.0.insert(id, a);
    }

    #[cfg_attr(not(feature = "lua"), allow(dead_code))]
    pub(crate) fn get_mut(&mut self, id: &str) -> Option<&mut Action> {
        self.0.get_mut(id)
    }

    #[cfg_attr(not(feature = "lua"), allow(dead_code))]
    pub(crate) fn remove(&mut self, id: &str) -> bool {
        self.0.remove(id).is_some()
    }

    #[cfg_attr(not(feature = "lua"), allow(dead_code))]
    pub(crate) fn clear(&mut self) {
        self.0.clear();
    }
}

/// The player's saved bindings for one pack in one zone: per action id, a
/// key, or `None` where the player unbound it.
///
/// Each binding remembers when its action was last declared, so that at
/// most [`MAX_BINDINGS`] are kept: the one dropped is the one, among
/// actions not declared now, declared longest ago.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bindings {
    saved: BTreeMap<String, (Option<String>, u64)>,
    clock: u64,
    changed: bool,
}

impl Bindings {
    /// Bindings read back, oldest use first: each gets its place in that
    /// order. The last of two for one id wins.
    pub fn new(list: impl IntoIterator<Item = (String, Option<String>)>) -> Self {
        let mut b = Self::default();
        for (id, key) in list {
            b.clock += 1;
            b.saved.insert(id, (key, b.clock));
        }
        b
    }

    /// The saved binding for `id`: `Some(Some(key))`, `Some(None)` for one
    /// the player unbound, `None` for none saved.
    pub fn get(&self, id: &str) -> Option<Option<&str>> {
        self.saved.get(id).map(|(k, _)| k.as_deref())
    }

    /// How many are saved.
    pub fn len(&self) -> usize {
        self.saved.len()
    }

    /// Whether none is saved.
    pub fn is_empty(&self) -> bool {
        self.saved.is_empty()
    }

    /// The bindings, oldest use first, as [`Bindings::new`] reads them.
    pub fn list(&self) -> Vec<(String, Option<String>)> {
        let mut v: Vec<_> = self.saved.iter().collect();
        v.sort_by_key(|(_, (_, at))| *at);
        v.into_iter()
            .map(|(id, (k, _))| (id.clone(), k.clone()))
            .collect()
    }

    /// Whether they changed since the host last took them
    /// ([`Bindings::take_changed`]).
    pub fn changed(&self) -> bool {
        self.changed
    }

    /// Clears the changed mark, returning it.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// The action `id` is declared: its binding, if any, counts as used now.
    /// Returns the time of the declaration.
    #[cfg_attr(not(feature = "lua"), allow(dead_code))]
    pub(crate) fn declare(&mut self, id: &str) -> u64 {
        self.clock += 1;
        if let Some((_, at)) = self.saved.get_mut(id) {
            *at = self.clock;
            self.changed = true;
        }
        self.clock
    }

    /// Saves `key` as the binding of `id`, declared at `at`, dropping the
    /// one used longest ago among actions `declared` does not hold if that
    /// makes more than [`MAX_BINDINGS`].
    pub(crate) fn save(
        &mut self,
        id: &str,
        key: Option<String>,
        at: u64,
        declared: impl Fn(&str) -> bool,
    ) {
        let at = self.saved.get(id).map_or(at, |(_, a)| (*a).max(at));
        self.saved.insert(id.to_string(), (key, at));
        self.changed = true;
        while self.saved.len() > MAX_BINDINGS {
            let Some(old) = self
                .saved
                .iter()
                .filter(|(i, _)| !declared(i))
                .min_by_key(|(_, (_, a))| *a)
                .map(|(i, _)| i.clone())
            else {
                break;
            };
            self.saved.remove(&old);
        }
    }
}

impl Bindings {
    /// The bindings as the client keeps them: a line per binding, oldest
    /// use first, `id key`, or `id` alone for one the player unbound.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        for (id, key) in self.list() {
            s.push_str(&id);
            if let Some(k) = key {
                s.push(' ');
                s.push_str(&k);
            }
            s.push('\n');
        }
        s
    }

    /// Bindings read back from [`Bindings::to_text`]. A line whose id or
    /// key is not one an action may have is skipped, and only the newest
    /// [`MAX_BINDINGS`] are kept.
    pub fn from_text(text: &str) -> Self {
        let list: Vec<_> = text
            .lines()
            .filter_map(|line| {
                let (id, key) = match line.split_once(' ') {
                    Some((id, k)) => (id, Some(k)),
                    None => (line, None),
                };
                let ok = valid_id(id.as_bytes()) && key.is_none_or(crate::client::is_key_name);
                ok.then(|| (id.to_string(), key.map(String::from)))
            })
            .collect();
        let mut b = Self::new(list);
        while b.saved.len() > MAX_BINDINGS {
            let oldest = b
                .saved
                .iter()
                .min_by_key(|(_, (_, at))| *at)
                .map(|(id, _)| id.clone());
            if let Some(id) = oldest {
                b.saved.remove(&id);
            }
        }
        b
    }
}

/// What one pack holds on the [`Board`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// Its keys from `oss.bind_key` and its menu keys.
    pub keys: BTreeSet<String>,
    /// Its declared actions' keys, each to the action's id.
    pub actions: BTreeMap<String, String>,
}

/// The keys every running pack holds, by pack id, shared by the packs'
/// sandboxes: an action takes no key another pack holds, and no pack's
/// `oss.bind_key` or `oss.bind_menu_key` takes another pack's action key
/// (lua-client-api 0.19.0). Each sandbox puts what it holds here as it
/// changes; the host takes a pack off when it stops.
#[derive(Clone, Debug, Default)]
pub struct Board(Rc<RefCell<BTreeMap<String, Held>>>);

impl Board {
    /// Takes `pack` off the board: it holds no key any more.
    pub fn leave(&self, pack: &str) {
        self.0.borrow_mut().remove(pack);
    }

    /// What `pack` holds now.
    pub fn held(&self, pack: &str) -> Held {
        self.0.borrow().get(pack).cloned().unwrap_or_default()
    }

    /// The pack and the id of the action that holds `key`, if one does.
    pub fn action_on(&self, key: &str) -> Option<(String, String)> {
        self.0
            .borrow()
            .iter()
            .find_map(|(pack, h)| h.actions.get(key).map(|id| (pack.clone(), id.clone())))
    }

    pub(crate) fn set(&self, pack: &str, held: Held) {
        self.0.borrow_mut().insert(pack.to_string(), held);
    }

    /// Whether a pack other than `pack` holds `key`, as a key, a menu key
    /// or an action's.
    pub(crate) fn held_elsewhere(&self, pack: &str, key: &str) -> bool {
        self.0
            .borrow()
            .iter()
            .any(|(p, h)| p != pack && (h.keys.contains(key) || h.actions.contains_key(key)))
    }

    /// Whether an action of a pack other than `pack` holds `key`.
    pub(crate) fn action_elsewhere(&self, pack: &str, key: &str) -> bool {
        self.0
            .borrow()
            .iter()
            .any(|(p, h)| p != pack && h.actions.contains_key(key))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_labels_and_groups() {
        assert!(valid_id(b"cap.bank-2_x"));
        assert!(valid_id(&[b'a'; 32]));
        for bad in [&b""[..], &[b'a'; 33], b"Cap", b"a b", b"\xc3\xa9"] {
            assert!(!valid_id(bad), "{bad:?}");
        }
        assert!(valid_text("Nébuleuse".as_bytes(), 9));
        assert!(!valid_text("Nébuleuse".as_bytes(), 8));
        assert!(!valid_text(b"", 40));
        assert!(!valid_text(b"a\x7fb", 40));
        assert!(!valid_text("a\u{85}b".as_bytes(), 40));
        assert!(!valid_text(b"\xff", 40));
    }

    #[test]
    fn bindings_keep_their_order_of_use_and_drop_the_oldest_undeclared() {
        let mut b = Bindings::new((0..MAX_BINDINGS).map(|i| (format!("a{i}"), Some("F2".into()))));
        assert_eq!(b.list()[0].0, "a0");
        // a0 is declared again, so a1 is now the oldest; but a1 is declared
        // now and never dropped, so a2 goes.
        let at = b.declare("a0");
        assert_eq!(b.list().last().unwrap().0, "a0");
        b.save("new", None, at, |id| id == "a1");
        assert_eq!(b.len(), MAX_BINDINGS);
        assert_eq!(b.get("a1"), Some(Some("F2")));
        assert_eq!(b.get("a2"), None);
        assert_eq!(b.get("new"), Some(None));
        assert!(b.take_changed());
        assert!(!b.changed());
        let again = Bindings::new(b.list());
        assert_eq!(again.list(), b.list());
    }

    #[test]
    fn bindings_as_kept_text() {
        let b = Bindings::new([
            ("cap.bank".to_string(), Some("Numpad 0".to_string())),
            ("cap.dump".to_string(), None),
        ]);
        assert_eq!(b.to_text(), "cap.bank Numpad 0\ncap.dump\n");
        assert_eq!(Bindings::from_text(&b.to_text()).list(), b.list());
        // Lines no action could have are skipped.
        let read = Bindings::from_text("Bad id\nok NotAKey\nok F6\n\n");
        assert_eq!(read.list(), [("ok".to_string(), Some("F6".to_string()))]);
        // Only the newest 64 are kept.
        let text: String = (0..70).map(|i| format!("a{i} F2\n")).collect();
        let read = Bindings::from_text(&text);
        assert_eq!(read.len(), MAX_BINDINGS);
        assert_eq!(read.list()[0].0, "a6");
        assert!(!read.changed());
    }

    #[test]
    fn the_board_says_who_holds_a_key() {
        let board = Board::default();
        let mut held = Held::default();
        held.keys.insert("F5".into());
        held.actions.insert("F6".into(), "cap.bank".into());
        board.set("a", held.clone());
        assert_eq!(board.held("a"), held);
        assert!(board.held_elsewhere("b", "F5") && board.held_elsewhere("b", "F6"));
        assert!(!board.held_elsewhere("a", "F5"));
        assert!(board.action_elsewhere("b", "F6") && !board.action_elsewhere("b", "F5"));
        assert_eq!(board.action_on("F6"), Some(("a".into(), "cap.bank".into())));
        board.leave("a");
        assert!(!board.held_elsewhere("b", "F6"));
        assert_eq!(board.action_on("F6"), None);
    }
}
