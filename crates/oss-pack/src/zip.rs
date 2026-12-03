//! Writes pack archives.
//!
//! The same files always make the same bytes: entries in path order, no
//! timestamps (every entry says 1980-01-01 00:00), no extra fields and no
//! file attributes. An archive's SHA-256 is the pack's identity, so packing
//! an unchanged folder again gives the same pack, not a new one.

use std::io::Write;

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
