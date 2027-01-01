//! The arena's level files and their live swaps (`LEVEL_FILE`, the spec's
//! `extension-packet` page, since 0.19.0).
//!
//! [`LevelFiles`] keeps the level files of the arena the player is in, in
//! the order they came: the ones listed on entry, then any a swap added. A
//! zone that granted `level_file_swap` may rebuild or remove one of them
//! while the player stays; [`LevelFiles::apply`] decides what a frame does,
//! as the page's "What a client does" says, and the front end wears the new
//! list when it says [`Applied::Changed`].
//!
//! A stay is counted as the zone counts it: by the core `0x02` (entering
//! arena) packets received in the session. A frame for another stay, one
//! that arrives between a new arena's player id and its `0x02`, and one
//! whose `seq` is not above the file's kept `seq` change nothing.
//!
//! [`level_ok`] is the zone link's level file check (the `zone-link` page,
//! "Files"), which a swapped file must pass. oss-pack runs the same check on
//! a bundle's arena files.

use std::collections::{BTreeMap, BTreeSet};

use flate2::{Decompress, FlushDecompress, Status};
use oss_proto::ext::{LevelFile, LevelFileAction};
use sha2::{Digest, Sha256};

/// The most files, kept `seq`s or decided names an arena stay keeps: far
/// more than any arena lists. A file past it is refused, with a log line.
pub const MAX_PER_STAY: usize = 256;

/// Whether `held`, a level file's name as the arena's entry listing or a
/// swap gave it, names the graphics file `name` of a `LEVEL_FILE`. The
/// entry listing (core `0x29`) has 16 bytes for a name, so a graphics file's
/// 26-byte `zlgfx-` name arrives there cut short (15 bytes where the zone
/// keeps a NUL).
pub fn names_file(held: &str, name: &str) -> bool {
    held == name
        || (held.starts_with("zlgfx-")
            && (15..=16).contains(&held.len())
            && held.len() < name.len()
            && name.starts_with(held))
}

/// Which of the arena's files a `LEVEL_FILE`'s name means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Match {
    /// The file of that full name, or else the one file whose entry-listing
    /// name starts it.
    One(usize),
    /// None: the frame is of a file not held.
    None,
    /// No file of the full name, and two or more whose entry-listing names
    /// start it, held or listed and still downloading (a zone that broke
    /// zone-link's naming): none is replaced or removed, and the frame is
    /// taken as one of a file not held, and logged.
    Ambiguous,
}

fn find(names: &[&str], name: &str) -> Match {
    if let Some(i) = names.iter().position(|n| *n == name) {
        return Match::One(i);
    }
    let mut short = names
        .iter()
        .enumerate()
        .filter(|(_, n)| names_file(n, name));
    match (short.next(), short.next()) {
        (None, _) => Match::None,
        (Some((i, _)), None) => Match::One(i),
        (Some(_), Some(_)) => Match::Ambiguous,
    }
}

/// One of the arena's level files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldFile {
    /// The name the zone gave it.
    pub name: String,
    /// The SHA-256 of `data`.
    pub sha256: [u8; 32],
    /// The file.
    pub data: Vec<u8>,
}

/// What a `LEVEL_FILE` did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Applied {
    /// Nothing: another stay, an older `seq`, the file already held, or the
    /// removal of a file not held.
    Unchanged,
    /// The swapped file failed a check and was not worn; `reason` says which.
    /// The file's `seq` is not kept.
    Refused {
        /// The file's name.
        name: String,
        /// What was wrong with it.
        reason: &'static str,
    },
    /// The arena's level files changed: wear [`LevelFiles::files`].
    Changed,
}

/// The arena's level files and what live swaps have done to them.
#[derive(Debug, Clone, Default)]
pub struct LevelFiles {
    /// Core `0x02` packets received in the session.
    stay: u32,
    /// Between an arena's `0x02` and the next arena's player id.
    in_stay: bool,
    /// The greatest `seq` applied for each file in this stay.
    seqs: BTreeMap<String, u32>,
    /// The arena's level files: the listed ones in the zone's order, then
    /// the ones swaps added, in the order they came.
    files: Vec<HeldFile>,
    /// The level files the arena listed on entry, in the zone's order,
    /// whether or not they have arrived yet.
    listed: Vec<String>,
    /// Files swaps added that the arena did not list, in the order added.
    added: Vec<String>,
    /// Files a swap or removal has decided in this arena: a copy of one
    /// that the entry download brings afterwards, under that name or the
    /// entry listing's short one, is not used.
    decided: BTreeSet<String>,
    /// Files a swap or removal decided while two or more of the arena's
    /// files, listed or arrived, had entry-listing names that start its
    /// name: only a copy under the full name loses to it.
    decided_full: BTreeSet<String>,
    /// Swaps refused since the session began.
    refused: u32,
    /// Frames logged since the session began: refusals, and names that two
    /// or more of the arena's files matched.
    logged: u32,
}

impl LevelFiles {
    /// No arena yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A new arena's player id: the old arena's files are gone, and no frame
    /// applies until this arena's `0x02`.
    pub fn leave(&mut self) {
        self.in_stay = false;
        self.files.clear();
        self.listed.clear();
        self.added.clear();
        self.decided.clear();
        self.decided_full.clear();
        self.seqs.clear();
    }

    /// The arena's list of level files, in the zone's order, as it came
    /// with the map: the arena's files are kept in this order whatever order
    /// they arrive in, and a file a swap adds comes after all of them, ones
    /// still downloading included.
    pub fn listed(&mut self, names: impl IntoIterator<Item = String>) {
        self.listed = names.into_iter().take(MAX_PER_STAY).collect();
        self.sort();
    }

    /// Where `name` stands in the entry listing: the full name, or else the
    /// one listed name that starts it, unless two or more of the arena's
    /// files have names that start it (as [`LevelFiles::apply`] decides).
    fn listed_at(&self, name: &str) -> Option<usize> {
        let names: Vec<&str> = self.listed.iter().map(String::as_str).collect();
        match find(&names, name) {
            Match::One(i) if names[i] == name || self.short_names(name) < 2 => Some(i),
            Match::One(_) | Match::None | Match::Ambiguous => None,
        }
    }

    /// Where a file goes in [`LevelFiles::files`].
    fn rank(&self, name: &str) -> usize {
        match self.listed_at(name) {
            Some(i) => i,
            None => {
                self.listed.len()
                    + self
                        .added
                        .iter()
                        .position(|n| n == name)
                        .unwrap_or(self.added.len())
            }
        }
    }

    fn sort(&mut self) {
        // ranked with every file still held, since a rank may depend on them
        let ranks: Vec<usize> = self.files.iter().map(|f| self.rank(&f.name)).collect();
        let mut ranked: Vec<(usize, HeldFile)> = ranks
            .into_iter()
            .zip(std::mem::take(&mut self.files))
            .collect();
        ranked.sort_by_key(|(rank, _)| *rank);
        self.files = ranked.into_iter().map(|(_, f)| f).collect();
    }

    /// The core `0x02` (entering arena) packet: the next stay begins, with
    /// no `seq` kept.
    pub fn entered(&mut self) {
        self.stay = self.stay.wrapping_add(1);
        self.in_stay = true;
        self.seqs.clear();
    }

    /// One of the arena's listed level files arrived, cached or downloaded.
    /// Returns `false`, keeping nothing, when a swap or removal in this arena
    /// has already decided that file: the swap wins.
    pub fn entry_file(&mut self, name: &str, data: &[u8]) -> bool {
        self.entry_file_hashed(name, sha256(data), data.to_vec())
    }

    /// As [`LevelFiles::entry_file`], with the file's SHA-256 given.
    pub fn entry_file_hashed(&mut self, name: &str, sha256: [u8; 32], data: Vec<u8>) -> bool {
        if self.decided(name) {
            return false;
        }
        let file = HeldFile {
            name: name.to_owned(),
            sha256,
            data,
        };
        match self.files.iter().position(|f| f.name == name) {
            Some(i) => self.files[i] = file,
            None if self.files.len() >= MAX_PER_STAY => {
                log::warn!("{name}: the arena already has {MAX_PER_STAY} level files; left out");
                return false;
            }
            None => {
                if self.listed_at(name).is_none() {
                    self.added.push(name.to_owned());
                }
                self.files.push(file);
                self.sort();
            }
        }
        true
    }

    /// Whether a swap or removal in this arena decided the file `name`, which
    /// may be the shortened name the entry listing gave it ([`names_file`]).
    pub fn decided(&self, name: &str) -> bool {
        self.decided_full.contains(name) || self.decided.iter().any(|d| names_file(name, d))
    }

    /// How many of the arena's files, the listed ones whether or not they
    /// have arrived and the ones held, have a shortened entry-listing name
    /// that starts `name` ([`names_file`]), the full name itself not counted.
    fn short_names(&self, name: &str) -> usize {
        let names: BTreeSet<&str> = self
            .listed
            .iter()
            .chain(self.files.iter().map(|f| &f.name))
            .map(String::as_str)
            .filter(|n| *n != name && names_file(n, name))
            .collect();
        names.len()
    }

    /// Records that a swap or removal decided `name`; `full_only` when two
    /// or more of the arena's files have entry-listing names that start it,
    /// so that only a copy under the full name loses to the decision.
    fn decide(&mut self, name: &str, full_only: bool) {
        if full_only {
            self.decided_full.insert(name.to_owned());
        } else {
            self.decided.insert(name.to_owned());
        }
    }

    /// Applies a decoded `LEVEL_FILE`. Only call it when the zone granted
    /// `level_file_swap`: without the grant every frame is ignored.
    pub fn apply(&mut self, m: &LevelFile) -> Applied {
        if !self.in_stay || m.stay != self.stay {
            return Applied::Unchanged;
        }
        if self.seqs.get(&m.name).is_some_and(|&kept| m.seq <= kept) {
            return Applied::Unchanged;
        }
        if !self.seqs.contains_key(&m.name)
            && !self.decided.contains(&m.name)
            && !self.decided_full.contains(&m.name)
            && (self.seqs.len() >= MAX_PER_STAY
                || self.decided.len() + self.decided_full.len() >= MAX_PER_STAY)
        {
            log::warn!(
                "live swap of {} dropped: {MAX_PER_STAY} files were swapped in this arena already",
                m.name
            );
            return Applied::Unchanged;
        }
        let names: Vec<&str> = self.files.iter().map(|f| f.name.as_str()).collect();
        // Whether two or more of the arena's files, listed or arrived, have
        // entry-listing names that start this name: then a decision about
        // it is about the file of the full name only.
        let full_only = self.short_names(&m.name) >= 2;
        let found = match find(&names, &m.name) {
            Match::One(i) if full_only && self.files[i].name != m.name => Match::Ambiguous,
            Match::None if full_only => Match::Ambiguous,
            found => found,
        };
        let ambiguous = found == Match::Ambiguous;
        let held = match found {
            Match::One(i) => Some(i),
            Match::None | Match::Ambiguous => None,
        };
        match &m.action {
            LevelFileAction::Swap { sha256: want, file } => {
                if held.is_some_and(|i| self.files[i].sha256 == *want) {
                    self.seqs.insert(m.name.clone(), m.seq);
                    return Applied::Unchanged;
                }
                let reason = if sha256(file) != *want {
                    Some("its SHA-256 is not the one the zone sent")
                } else if !level_ok(file) {
                    Some("it fails the level file check")
                } else {
                    None
                };
                if let Some(reason) = reason {
                    self.refused = self.refused.saturating_add(1);
                    self.logged = self.logged.saturating_add(1);
                    return Applied::Refused {
                        name: m.name.clone(),
                        reason,
                    };
                }
                if ambiguous {
                    self.log_ambiguous(&m.name);
                }
                self.seqs.insert(m.name.clone(), m.seq);
                self.decide(&m.name, full_only);
                let new = HeldFile {
                    name: m.name.clone(),
                    sha256: *want,
                    data: file.clone(),
                };
                match held {
                    Some(i) => self.files[i] = new,
                    None if self.files.len() >= MAX_PER_STAY => {
                        log::warn!(
                            "{}: the arena already has {MAX_PER_STAY} level files; swap left out",
                            m.name
                        );
                        return Applied::Unchanged;
                    }
                    None => {
                        if self.listed_at(&m.name).is_none() {
                            self.added.push(m.name.clone());
                        }
                        self.files.push(new);
                        self.sort();
                    }
                }
                Applied::Changed
            }
            LevelFileAction::Remove => {
                if ambiguous {
                    self.log_ambiguous(&m.name);
                }
                self.seqs.insert(m.name.clone(), m.seq);
                self.decide(&m.name, full_only);
                self.added.retain(|n| *n != m.name);
                match held {
                    Some(i) => {
                        self.files.remove(i);
                        Applied::Changed
                    }
                    None => Applied::Unchanged,
                }
            }
        }
    }

    /// The arena's level files, in the order to load them.
    pub fn files(&self) -> &[HeldFile] {
        &self.files
    }

    /// Swaps refused since the session began.
    pub fn refused(&self) -> u32 {
        self.refused
    }

    /// Frames logged since the session began: refusals, and names two or
    /// more of the arena's files matched.
    pub fn logged(&self) -> u32 {
        self.logged
    }

    fn log_ambiguous(&mut self, name: &str) {
        self.logged = self.logged.saturating_add(1);
        log::warn!(
            "live swap of {name}: more than one of the arena's files has a name that starts it; \
             none is replaced or removed"
        );
    }

    /// The current stay: core `0x02` packets received in the session.
    pub fn stay(&self) -> u32 {
        self.stay
    }
}

/// The SHA-256 of `data`, as a `LEVEL_FILE` swap carries it.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

/// The most all of a level file's sections may unpack to: 16 MiB.
const LEVEL_UNPACKED_MAX: u64 = 16 * 1024 * 1024;

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// One level file section from its headers: its unpacked length and its
/// packed bytes.
struct Section<'a> {
    unpacked: u32,
    packed: &'a [u8],
}

/// Whether `data` passes the zone link's level file check: rules 1 to 5 from
/// the headers alone, then each section unpacked, never past its own length.
pub fn level_ok(data: &[u8]) -> bool {
    level_sections(data).is_some_and(|sections| {
        sections
            .iter()
            .all(|s| zlib_exact(s.packed, u64::from(s.unpacked)))
    })
}

/// The sections of a level file whose headers pass rules 1 to 5.
fn level_sections(data: &[u8]) -> Option<Vec<Section<'_>>> {
    if !data.starts_with(b"CONT") {
        return None;
    }
    let count = u32_at(data, 4)?;
    if !(1..=1024).contains(&count) {
        return None;
    }
    let mut at = 8usize;
    let mut total = 0u64;
    let mut out = Vec::new();
    for _ in 0..count {
        if data.get(at..at.checked_add(4)?)? != b"CONT" {
            return None;
        }
        let unpacked = u32_at(data, at + 4)?;
        let packed_len = u32_at(data, at + 12)? as usize;
        let name_at = at + 16;
        let rest = data.get(name_at..)?;
        let nul = rest.iter().take(256).position(|&b| b == 0)?;
        let name = &rest[..nul];
        if name
            .iter()
            .any(|&b| b < 0x20 || b == b'/' || b == b'\\' || b == b':')
            || name == b"."
            || name == b".."
        {
            return None;
        }
        let body_at = name_at + nul + 1;
        let packed = data.get(body_at..body_at.checked_add(packed_len)?)?;
        total += u64::from(unpacked);
        if total > LEVEL_UNPACKED_MAX {
            return None;
        }
        out.push(Section { unpacked, packed });
        at = body_at + packed_len;
    }
    (at == data.len()).then_some(out)
}

/// Whether `packed` is one complete zlib stream, all of it, that unpacks to
/// exactly `want` bytes. Unpacking stops as soon as it gives more.
fn zlib_exact(packed: &[u8], want: u64) -> bool {
    let mut d = Decompress::new(true);
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let (inn, out) = (d.total_in(), d.total_out());
        let Some(input) = usize::try_from(inn).ok().and_then(|i| packed.get(i..)) else {
            return false;
        };
        // never more than one byte past `want`, so unpacking stops as soon
        // as the stream gives more than its length
        let room = (want + 1).saturating_sub(out).min(buf.len() as u64) as usize;
        let status = match d.decompress(input, &mut buf[..room], FlushDecompress::None) {
            Ok(s) => s,
            Err(_) => return false,
        };
        if d.total_out() > want {
            return false;
        }
        match status {
            Status::StreamEnd => {
                return d.total_out() == want && d.total_in() == packed.len() as u64;
            }
            _ if d.total_in() == inn && d.total_out() == out => return false,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const NAME: &str = "zlgfx-0123456789abcdef.lvz";

    /// A level file with one invented section that passes the check.
    fn level(art: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(art).unwrap();
        let packed = e.finish().unwrap();
        let mut out = b"CONT".to_vec();
        out.extend(1u32.to_le_bytes());
        out.extend(b"CONT");
        out.extend((art.len() as u32).to_le_bytes());
        out.extend(0u32.to_le_bytes());
        out.extend((packed.len() as u32).to_le_bytes());
        out.extend(b"a.bm2\0");
        out.extend(packed);
        out
    }

    fn swap(stay: u32, seq: u32, file: &[u8]) -> LevelFile {
        LevelFile {
            version: 0,
            stay,
            seq,
            name: NAME.into(),
            action: LevelFileAction::Swap {
                sha256: sha256(file),
                file: file.to_vec(),
            },
        }
    }

    fn remove(stay: u32, seq: u32) -> LevelFile {
        LevelFile {
            version: 0,
            stay,
            seq,
            name: NAME.into(),
            action: LevelFileAction::Remove,
        }
    }

    #[test]
    fn the_check_takes_a_good_level_file_only() {
        let good = level(b"invented art");
        assert!(level_ok(&good));
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(!level_ok(&trailing));
        assert!(!level_ok(b"CONT"));
    }

    #[test]
    fn a_frame_between_a_new_arenas_id_and_its_entry_changes_nothing() {
        let mut lf = LevelFiles::new();
        lf.entered();
        // the new arena's player id: the old stay is over and the new one
        // not begun, so a late frame of the old stay is not applied to the
        // new arena's files
        lf.leave();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"old"))), Applied::Unchanged);
        assert!(lf.files().is_empty());
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"old"))), Applied::Unchanged);
        assert_eq!(lf.apply(&swap(2, 1, &level(b"new"))), Applied::Changed);
        assert_eq!(lf.files().len(), 1);
    }

    #[test]
    fn a_swap_wins_over_the_entry_download_that_ends_after_it() {
        let mut lf = LevelFiles::new();
        lf.leave();
        assert!(lf.entry_file("other.lvz", &level(b"other")));
        lf.entered();
        let swapped = level(b"swapped");
        assert_eq!(lf.apply(&swap(1, 1, &swapped)), Applied::Changed);
        assert!(lf.decided(NAME));
        // the download of the zone's entry copy finishes afterwards
        assert!(!lf.entry_file(NAME, &level(b"entry copy")));
        let names: Vec<_> = lf.files().iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["other.lvz", NAME]);
        assert_eq!(lf.files()[1].data, swapped);
        // the next arena takes its files from the zone again
        lf.leave();
        assert!(!lf.decided(NAME));
        assert!(lf.entry_file(NAME, &level(b"entry copy")));
    }

    #[test]
    fn a_removal_wins_over_the_entry_download_too() {
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.entered();
        assert_eq!(lf.apply(&remove(1, 1)), Applied::Unchanged);
        assert!(!lf.entry_file(NAME, &level(b"entry copy")));
        assert!(lf.files().is_empty());
    }

    #[test]
    fn a_swap_keeps_the_files_order_and_a_refusal_says_why() {
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.entry_file(NAME, &level(b"first"));
        lf.entry_file("after.lvz", &level(b"after"));
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"rebuilt"))), Applied::Changed);
        let names: Vec<_> = lf.files().iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, [NAME, "after.lvz"], "replaced in place");
        let mut bad = swap(1, 2, &level(b"next"));
        if let LevelFileAction::Swap { file, .. } = &mut bad.action {
            file.push(0);
        }
        assert!(matches!(
            lf.apply(&bad),
            Applied::Refused { reason, .. } if reason.contains("SHA-256")
        ));
        let not_level = b"not a level file".to_vec();
        assert!(matches!(
            lf.apply(&swap(1, 2, &not_level)),
            Applied::Refused { reason, .. } if reason.contains("level file check")
        ));
        assert_eq!(lf.refused(), 2);
        assert_eq!(lf.files()[0].data, level(b"rebuilt"));
    }

    fn names(lf: &LevelFiles) -> Vec<&str> {
        lf.files().iter().map(|f| f.name.as_str()).collect()
    }

    /// A file a swap adds goes after every file the arena listed, ones still
    /// downloading included; listed files keep the zone's order whatever
    /// order they arrive in.
    #[test]
    fn an_added_file_goes_after_the_listed_ones_even_still_downloading() {
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed(["one.lvz".to_owned(), "two.lvz".to_owned()]);
        lf.entered();
        lf.entry_file("two.lvz", &level(b"two"));
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Changed);
        lf.entry_file("one.lvz", &level(b"one"));
        assert_eq!(names(&lf), ["one.lvz", "two.lvz", NAME]);
    }

    /// The entry listing gives a graphics file's name cut to 16 bytes: a swap
    /// of the full name replaces that entry copy in place, and a late entry
    /// copy under the short name loses to it.
    #[test]
    fn the_listings_short_name_is_the_same_file() {
        let short = &NAME[..16];
        assert!(names_file(short, NAME));
        assert!(names_file(&NAME[..15], NAME));
        assert!(!names_file(&NAME[..14], NAME));
        assert!(!names_file(
            "other-0123456789",
            "other-0123456789abcdef.lvz"
        ));
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([short.to_owned(), "after.lvz".to_owned()]);
        lf.entry_file(short, &level(b"first"));
        lf.entry_file("after.lvz", &level(b"after"));
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"rebuilt"))), Applied::Changed);
        assert_eq!(names(&lf), [NAME, "after.lvz"], "replaced in place");
        assert!(lf.decided(short));
        assert!(!lf.entry_file(short, &level(b"late")));
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([short.to_owned()]);
        lf.entered();
        assert_eq!(lf.apply(&remove(1, 1)), Applied::Unchanged);
        assert!(!lf.entry_file(short, &level(b"late")), "the removal wins");
        assert!(lf.files().is_empty());
    }

    /// A swap whose name two entry files start is of a file not held: a copy
    /// of either that the entry download brings afterwards is still used.
    #[test]
    fn an_ambiguous_swap_leaves_the_entry_files_to_their_downloads() {
        let (a, b) = (&NAME[..16], &NAME[..15]);
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([a.to_owned(), b.to_owned()]);
        lf.entry_file(a, &level(b"a"));
        lf.entry_file(b, &level(b"b"));
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Changed);
        assert_eq!(names(&lf), [a, b, NAME], "added after them");
        assert_eq!(lf.logged(), 1);
        assert!(lf.decided(NAME));
        assert!(!lf.decided(a) && !lf.decided(b));
        assert!(lf.entry_file(a, &level(b"a again")));
    }

    /// After an ambiguous swap adds the file of the full name, a removal of
    /// that name takes it away: the decision is still of the full-name file
    /// only, so a late entry copy under either short name is used.
    #[test]
    fn removing_the_full_name_after_an_ambiguous_swap_decides_that_file_only() {
        let (a, b) = (&NAME[..16], &NAME[..15]);
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([a.to_owned(), b.to_owned()]);
        lf.entry_file(a, &level(b"a"));
        lf.entry_file(b, &level(b"b"));
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Changed);
        assert_eq!(lf.apply(&remove(1, 2)), Applied::Changed);
        assert_eq!(names(&lf), [a, b], "the full-name file taken away");
        assert_eq!(lf.logged(), 1, "the removal named one file: not logged");
        assert!(lf.decided(NAME));
        assert!(!lf.decided(a) && !lf.decided(b));
        assert!(lf.entry_file(a, &level(b"a again")));
        assert!(lf.entry_file(b, &level(b"b again")));
    }

    /// Ambiguity counts the files the arena listed, not only the ones that
    /// have arrived: with one of two matching files still downloading, a swap
    /// replaces neither, and both entry copies are still used.
    #[test]
    fn ambiguity_counts_the_listed_files_still_downloading() {
        let (a, b) = (&NAME[..16], &NAME[..15]);
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([a.to_owned(), b.to_owned()]);
        lf.entry_file(a, &level(b"a"));
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Changed);
        assert_eq!(names(&lf), [a, NAME], "a kept, the swap added");
        assert_eq!(lf.logged(), 1);
        assert!(!lf.decided(a) && !lf.decided(b));
        assert!(lf.entry_file(b, &level(b"b")));
        assert_eq!(names(&lf), [a, b, NAME]);
        // a removal while neither has arrived is logged and takes nothing
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([a.to_owned(), b.to_owned()]);
        lf.entered();
        assert_eq!(lf.apply(&remove(1, 1)), Applied::Unchanged);
        assert_eq!(lf.logged(), 1);
        assert!(lf.entry_file(a, &level(b"a")));
        assert!(lf.entry_file(b, &level(b"b")));
    }

    /// A swap ambiguous between a listed short name and an unlisted one that
    /// arrived goes after both, not in the listed file's place.
    #[test]
    fn an_ambiguous_swap_goes_after_a_listed_and_an_unlisted_match() {
        let (a, b) = (&NAME[..16], &NAME[..15]);
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.listed([a.to_owned()]);
        lf.entry_file(b, &level(b"b"));
        lf.entry_file(a, &level(b"a"));
        lf.entered();
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Changed);
        assert_eq!(names(&lf), [a, b, NAME]);
        assert_eq!(lf.logged(), 1);
    }

    /// Files, kept seqs and decided names are bounded per stay: past the cap
    /// a new file is left out, and the files held stay as they were.
    #[test]
    fn a_stay_keeps_at_most_the_cap_of_files() {
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.entered();
        for i in 0..MAX_PER_STAY {
            assert!(lf.entry_file(&format!("f{i}.lvz"), &level(b"x")));
        }
        assert!(!lf.entry_file("one-more.lvz", &level(b"x")));
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Unchanged);
        assert_eq!(lf.files().len(), MAX_PER_STAY);
        let mut lf = LevelFiles::new();
        lf.leave();
        lf.entered();
        for i in 0..MAX_PER_STAY {
            let mut m = remove(1, 1);
            m.name = format!("r{i}.lvz");
            lf.apply(&m);
        }
        assert_eq!(lf.apply(&swap(1, 1, &level(b"added"))), Applied::Unchanged);
        assert!(lf.files().is_empty());
        assert!(!lf.decided(NAME));
    }
}
