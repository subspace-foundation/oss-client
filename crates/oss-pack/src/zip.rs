//! Writes pack and feature bundle archives, and reads them back.
//!
//! The same files always make the same bytes: entries in path order, no
//! timestamps (every entry says 1980-01-01 00:00), no extra fields and no
//! file attributes. An archive's SHA-256 is the pack's identity, so packing
//! an unchanged folder again gives the same pack, not a new one.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::write::DeflateEncoder;

/// The DOS date of 1980-01-01, the earliest a zip can say.
const DOS_DATE: u16 = (1 << 5) | 1;

/// A zip archive of `files` (path, contents), in the order given: each entry
/// deflated, or stored when deflating does not make it smaller. Sizes and
/// counts must fit the classic (non-Zip64) format, which every pack does.
pub fn write(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let deflated = {
            let mut e = DeflateEncoder::new(Vec::new(), Compression::best());
            e.write_all(data).expect("writing to memory cannot fail");
            e.finish().expect("writing to memory cannot fail")
        };
        let (method, body): (u16, &[u8]) = if deflated.len() < data.len() {
            (8, &deflated)
        } else {
            (0, data)
        };
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        // Local file header.
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut out, method, crc, body.len(), data.len(), name);
        out.extend_from_slice(&0u16.to_le_bytes()); // extra length
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(body);
        // Central directory entry.
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // made by: 2.0, MS-DOS
        common(&mut central, method, crc, body.len(), data.len(), name);
        central.extend_from_slice(&0u16.to_le_bytes()); // extra length
        central.extend_from_slice(&0u16.to_le_bytes()); // comment length
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&0u32.to_le_bytes()); // external attributes
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let central_at = out.len() as u32;
    out.extend_from_slice(&central);
    let count = files.len() as u16;
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // this disk
    out.extend_from_slice(&0u16.to_le_bytes()); // disk with the directory
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&central_at.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment length
    out
}

/// The fields a local header and a central entry share, from "version
/// needed" to the name length.
fn common(out: &mut Vec<u8>, method: u16, crc: u32, packed: usize, size: usize, name: &str) {
    out.extend_from_slice(&20u16.to_le_bytes()); // version needed: 2.0
    out.extend_from_slice(&0u16.to_le_bytes()); // flags
    out.extend_from_slice(&method.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // time 00:00
    out.extend_from_slice(&DOS_DATE.to_le_bytes());
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&(packed as u32).to_le_bytes());
    out.extend_from_slice(&(size as u32).to_le_bytes());
    out.extend_from_slice(&(name.len() as u16).to_le_bytes());
}

/// One entry of a zip's central directory.
#[derive(Debug, Clone)]
pub struct Entry {
    /// The name exactly as stored (a directory's ends in `/`).
    pub name: String,
    /// General purpose flags; bit 0 is encryption.
    pub flags: u16,
    /// Compression method: 0 stored, 8 deflate.
    pub method: u16,
    crc32: u32,
    compressed: u64,
    /// Declared uncompressed size.
    pub size: u64,
    /// External attributes; the high 16 bits are Unix mode bits.
    pub external: u32,
    local_offset: u64,
}

impl Entry {
    /// Whether this is a directory entry.
    pub fn is_dir(&self) -> bool {
        self.name.ends_with('/')
    }

    /// Whether the Unix mode bits say this is a symbolic link.
    pub fn is_symlink(&self) -> bool {
        (self.external >> 16) & 0xF000 == 0xA000
    }
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The central directory of `b`, or `None` when `b` is not a zip this reader
/// can follow (no end record, a directory outside the file, or Zip64).
pub fn entries(b: &[u8]) -> Option<Vec<Entry>> {
    const EOCD: u32 = 0x0605_4b50;
    const CENTRAL: u32 = 0x0201_4b50;
    let lowest = b.len().saturating_sub(22 + 0xFFFF);
    let eocd = (lowest..=b.len().checked_sub(22)?)
        .rev()
        .find(|&i| u32_at(b, i) == Some(EOCD))?;
    let count = usize::from(u16_at(b, eocd + 10)?);
    let cd_size = u32_at(b, eocd + 12)? as usize;
    let cd_offset = u32_at(b, eocd + 16)? as usize;
    if count == 0xFFFF || cd_offset == 0xFFFF_FFFF || cd_offset.checked_add(cd_size)? > eocd {
        return None;
    }
    let mut at = cd_offset;
    let mut out = Vec::with_capacity(count.min(1024));
    for _ in 0..count {
        if u32_at(b, at)? != CENTRAL {
            return None;
        }
        let name_len = usize::from(u16_at(b, at + 28)?);
        let extra_len = usize::from(u16_at(b, at + 30)?);
        let comment_len = usize::from(u16_at(b, at + 32)?);
        let name = b.get(at + 46..at + 46 + name_len)?;
        out.push(Entry {
            name: String::from_utf8_lossy(name).into_owned(),
            flags: u16_at(b, at + 8)?,
            method: u16_at(b, at + 10)?,
            crc32: u32_at(b, at + 16)?,
            compressed: u64::from(u32_at(b, at + 20)?),
            size: u64::from(u32_at(b, at + 24)?),
            external: u32_at(b, at + 38)?,
            local_offset: u64::from(u32_at(b, at + 42)?),
        });
        at += 46 + name_len + extra_len + comment_len;
    }
    Some(out)
}

/// An entry's contents, checked against its local header, declared size and
/// CRC-32, or `None` when they do not match. Inflating stops one byte past
/// the declared size.
pub fn read(b: &[u8], e: &Entry) -> Option<Vec<u8>> {
    const LOCAL: u32 = 0x0403_4b50;
    let at = usize::try_from(e.local_offset).ok()?;
    if u32_at(b, at)? != LOCAL {
        return None;
    }
    let name_len = usize::from(u16_at(b, at + 26)?);
    let extra_len = usize::from(u16_at(b, at + 28)?);
    if b.get(at + 30..at + 30 + name_len)? != e.name.as_bytes() {
        return None;
    }
    let start = at + 30 + name_len + extra_len;
    let data = b.get(start..start.checked_add(usize::try_from(e.compressed).ok()?)?)?;
    let out = match e.method {
        0 => data.to_vec(),
        8 => {
            let mut out = Vec::new();
            flate2::read::DeflateDecoder::new(data)
                .take(e.size + 1)
                .read_to_end(&mut out)
                .ok()?;
            out
        }
        _ => return None,
    };
    (out.len() as u64 == e.size && crc32fast::hash(&out) == e.crc32).then_some(out)
}
