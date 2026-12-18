//! The zone link's checks on an arena's map and level files (the spec's
//! `zone-link` page, "Files"), which a mode bundle's `arena/` files pass
//! (feature-bundle 0.9.0, step 15).
//!
//! oss-formats reads these formats for a client and a server, and is lenient
//! where they are (a `.lvl` with an eLVL header or trailing bytes, a `.lvz`
//! section stored unpacked); the zone link's checks are stricter and differ in
//! those places, so they are written out here as the page has them.

use flate2::{Decompress, FlushDecompress, Status};

/// The most all of a level file's sections may unpack to: 16 MiB.
const LEVEL_UNPACKED_MAX: u64 = 16 * 1024 * 1024;

/// Which kind of arena file a name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A `.lvl` map.
    Map,
    /// A `.lvz` level file.
    Level,
}

impl Kind {
    /// The kind by a file name's extension, or `None` for neither.
    pub fn of(name: &str) -> Option<Self> {
        if name.ends_with(".lvl") {
            Some(Self::Map)
        } else if name.ends_with(".lvz") {
            Some(Self::Level)
        } else {
            None
        }
    }

    /// The kind as the page's message names it.
    pub fn noun(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Level => "level file",
        }
    }
}

/// A zone link file name: 1 to 32 of `a`-`z`, `0`-`9`, `_` and `-`, then
/// `.lvl` or `.lvz`, compared without regard to case. Never a path.
pub fn name_ok(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower
        .strip_suffix(".lvl")
        .or_else(|| lower.strip_suffix(".lvz"))
    else {
        return false;
    };
    (1..=32).contains(&stem.len())
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    let b = data.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// Whether `data` passes the zone link's map check.
pub fn map_ok(data: &[u8]) -> bool {
    let tiles_at = if data.starts_with(b"BM") {
        let Some(len) = u32_at(data, 2) else {
            return false;
        };
        let len = len as usize;
        if len < 14 || len > data.len() {
            return false;
        }
        len
    } else {
        0
    };
    let Some(tiles) = data.get(tiles_at..) else {
        return false;
    };
    let (entries, rest) = tiles.as_chunks::<4>();
    rest.is_empty()
        && entries.iter().all(|e| {
            let v = u32::from_le_bytes(*e);
            (v & 0xFFF) <= 1023 && ((v >> 12) & 0xFFF) <= 1023 && (v >> 24) != 0
        })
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

    fn zlib(data: &[u8]) -> Vec<u8> {
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    }

    fn level(sections: &[(&[u8], u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = b"CONT".to_vec();
        out.extend((sections.len() as u32).to_le_bytes());
        for (name, unpacked, packed) in sections {
            out.extend(b"CONT");
            out.extend(unpacked.to_le_bytes());
            out.extend(0u32.to_le_bytes());
            out.extend((packed.len() as u32).to_le_bytes());
            out.extend(*name);
            out.push(0);
            out.extend(packed);
        }
        out
    }

    #[test]
    fn names() {
        assert!(name_ok("rift.lvl"));
        assert!(name_ok("Rift_2-b.LVZ"));
        assert!(!name_ok("rift.v2.lvz"));
        assert!(!name_ok(".lvz"));
        assert!(!name_ok("rift.png"));
        assert!(!name_ok(&format!("{}.lvl", "a".repeat(33))));
        assert!(name_ok(&format!("{}.lvl", "a".repeat(32))));
    }

    #[test]
    fn maps() {
        let tile = |x: u32, y: u32, t: u32| (x | (y << 12) | (t << 24)).to_le_bytes();
        assert!(map_ok(&[]));
        assert!(map_ok(&tile(1, 2, 5)));
        assert!(!map_ok(&tile(1, 2, 0)), "tile 0");
        assert!(!map_ok(&tile(1024, 2, 5)), "x past 1023");
        assert!(!map_ok(&tile(1, 1024, 5)), "y past 1023");
        assert!(!map_ok(&[1, 2, 3]), "a part entry");
        let mut bm = b"BM".to_vec();
        bm.extend(14u32.to_le_bytes());
        bm.extend([0; 8]);
        bm.extend(tile(3, 4, 9));
        assert!(map_ok(&bm));
        let mut short = b"BM".to_vec();
        short.extend(13u32.to_le_bytes());
        short.extend([0; 8]);
        assert!(!map_ok(&short), "a tileset under 14 bytes");
        let mut long = b"BM".to_vec();
        long.extend(99u32.to_le_bytes());
        assert!(!map_ok(&long), "a tileset past the end");
    }

    #[test]
    fn levels() {
        let art = b"invented art";
        let good = level(&[(b"a.bm2", art.len() as u32, zlib(art))]);
        assert!(level_ok(&good));
        assert!(!level_ok(&level(&[])), "no sections");
        assert!(
            !level_ok(&level(&[(b"a.bm2", art.len() as u32 + 1, zlib(art))])),
            "a length the stream does not give"
        );
        assert!(
            !level_ok(&level(&[(b"a.bm2", art.len() as u32 - 1, zlib(art))])),
            "a stream that gives more"
        );
        assert!(
            !level_ok(&level(&[(b"a.bm2", art.len() as u32, art.to_vec())])),
            "stored, not a zlib stream"
        );
        let mut extra = zlib(art);
        extra.push(0);
        assert!(
            !level_ok(&level(&[(b"a.bm2", art.len() as u32, extra)])),
            "bytes after the stream"
        );
        for name in [&b"a/b"[..], b"a\\b", b"c:", b".", b"..", b"a\x01"] {
            assert!(
                !level_ok(&level(&[(name, art.len() as u32, zlib(art))])),
                "{name:?}"
            );
        }
        let mut trailing = good.clone();
        trailing.push(0);
        assert!(!level_ok(&trailing), "bytes after the last section");
        assert!(
            !level_ok(&level(&[(b"big", 16 * 1024 * 1024 + 1, zlib(art))])),
            "over 16 MiB unpacked"
        );
        assert!(!level_ok(&good[..good.len() - 1]), "truncated");
    }
}
