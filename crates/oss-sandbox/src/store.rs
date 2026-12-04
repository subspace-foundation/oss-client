//! A pack's saved data (`oss.save` / `oss.load`, client API page 0.5.0): a
//! small key-value store the host keeps on the player's machine, per zone and
//! per pack.

use std::collections::BTreeMap;

/// The most a pack's keys and values take together, in bytes: each key and
/// string counts its bytes, each number 8.
pub const MAX_STORE: usize = 16384;
/// The longest key, in bytes.
pub const MAX_KEY: usize = 64;

/// One saved value.
#[derive(Clone, Debug, PartialEq)]
pub enum Saved {
    /// A Lua string (any bytes).
    Text(Vec<u8>),
    /// A number.
    Number(f64),
}

impl Saved {
    fn size(&self) -> usize {
        match self {
            Saved::Text(t) => t.len(),
            Saved::Number(_) => 8,
        }
    }
}

/// A pack's saved data.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Store {
    entries: BTreeMap<Vec<u8>, Saved>,
}

/// What a file starts with: the format, so a later one can be told apart.
const MAGIC: &[u8] = b"OSSPACKDATA1\n";

impl Store {
    /// Whether `key` may be used: 1 to [`MAX_KEY`] bytes.
    pub fn valid_key(key: &[u8]) -> bool {
        (1..=MAX_KEY).contains(&key.len())
    }

    /// The bytes it counts toward [`MAX_STORE`].
    pub fn size(&self) -> usize {
        self.entries.iter().map(|(k, v)| k.len() + v.size()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, key: &[u8]) -> Option<&Saved> {
        self.entries.get(key)
    }

    /// Stores `value` under `key` (`None` deletes). Returns `false`, changing
    /// nothing, when that would take the store past [`MAX_STORE`] or the key
    /// is not valid.
    pub fn set(&mut self, key: &[u8], value: Option<Saved>) -> bool {
        if !Self::valid_key(key) {
            return false;
        }
        let Some(value) = value else {
            self.entries.remove(key);
            return true;
        };
        let old = self.entries.get(key).map_or(0, |v| key.len() + v.size());
        if self.size() - old + key.len() + value.size() > MAX_STORE {
            return false;
        }
        self.entries.insert(key.to_vec(), value);
        true
    }

    /// The store as a file's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        for (k, v) in &self.entries {
            out.push(k.len() as u8);
            out.extend_from_slice(k);
            match v {
                Saved::Text(t) => {
                    out.push(0);
                    out.extend_from_slice(&(t.len() as u32).to_le_bytes());
                    out.extend_from_slice(t);
                }
                Saved::Number(n) => {
                    out.push(1);
                    out.extend_from_slice(&n.to_le_bytes());
                }
            }
        }
        out
    }

    /// A store read back from [`Store::to_bytes`]; `None` for anything else,
    /// or for a store past the limits.
    pub fn from_bytes(data: &[u8]) -> Option<Self> {
        let mut rest = data.strip_prefix(MAGIC)?;
        let mut take = |n: usize| -> Option<&[u8]> {
            let (a, b) = rest.split_at_checked(n)?;
            rest = b;
            Some(a)
        };
        let mut store = Store::default();
        while let Some(len) = take(1) {
            let key = take(len[0] as usize)?.to_vec();
            let value = match take(1)?[0] {
                0 => {
                    let n = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
                    Saved::Text(take(n)?.to_vec())
                }
                1 => Saved::Number(f64::from_le_bytes(take(8)?.try_into().ok()?)),
                _ => return None,
            };
            if !store.set(&key, Some(value)) {
                return None;
            }
        }
        Some(store)
    }

    /// Every key and value, in key order.
    pub fn iter(&self) -> impl Iterator<Item = (&[u8], &Saved)> {
        self.entries.iter().map(|(k, v)| (k.as_slice(), v))
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_STORE, Saved, Store};

    #[test]
    fn the_cap_counts_keys_strings_and_eight_per_number() {
        let mut s = Store::default();
        assert!(s.set(b"a", Some(Saved::Text(vec![b'x'; MAX_STORE - 1]))));
        assert_eq!(s.size(), MAX_STORE);
        assert!(
            !s.set(b"b", Some(Saved::Text(Vec::new()))),
            "one more key byte"
        );
        // Replacing a value counts the new one in place of the old.
        assert!(s.set(b"a", Some(Saved::Text(vec![b'y'; MAX_STORE - 1]))));
        assert!(!s.set(b"a", Some(Saved::Text(vec![b'y'; MAX_STORE]))));
        assert_eq!(s.get(b"a"), Some(&Saved::Text(vec![b'y'; MAX_STORE - 1])));
        assert!(s.set(b"a", None));
        assert!(s.set(b"n", Some(Saved::Number(1.0))));
        assert_eq!(s.size(), 9);
        assert!(!s.set(b"", Some(Saved::Number(1.0))));
        assert!(!s.set(&[b'k'; 65], Some(Saved::Number(1.0))));
    }

    #[test]
    fn a_store_reads_back_as_written_and_rejects_anything_else() {
        let mut s = Store::default();
        s.set(b"best", Some(Saved::Number(38.25)));
        s.set(b"bin", Some(Saved::Text(vec![0, 255, b'\n'])));
        let bytes = s.to_bytes();
        assert_eq!(Store::from_bytes(&bytes), Some(s));
        assert_eq!(Store::from_bytes(b"OSSPACKDATA1\n"), Some(Store::default()));
        assert_eq!(Store::from_bytes(&bytes[..bytes.len() - 1]), None);
        assert_eq!(Store::from_bytes(b"something else"), None);
        let mut big = b"OSSPACKDATA1\n".to_vec();
        big.extend_from_slice(&[1, b'a', 0]);
        big.extend_from_slice(&(MAX_STORE as u32).to_le_bytes());
        big.extend_from_slice(&vec![b'x'; MAX_STORE]);
        assert_eq!(Store::from_bytes(&big), None, "past the cap");
    }
}
