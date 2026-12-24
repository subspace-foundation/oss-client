//! Pack signatures: the spec's `pack-format` page, "Signatures" (since
//! 0.15.0). A publisher signs a pack's archive hash with an Ed25519 key; a
//! zone may pass the key and signature along with the pack's entry
//! (`extension-packet`, "Signed pack entries"). The client decides for itself
//! whether a pack is signed by a key it trusts: [`signed`] applies every
//! condition the spec sets before a client may treat a pack as signed.

use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use oss_proto::ext::AckPack;

use crate::pack::{self, Pack};

/// The SubSpace Foundation's publishing key, the client's default trusted
/// key: the key that signs the Foundation's feature bundles and packs.
pub const FOUNDATION_KEY: [u8; 32] = [
    0xac, 0xdb, 0x59, 0xaf, 0x9c, 0x06, 0xa1, 0xdf, 0xf8, 0x3e, 0xbb, 0x60, 0xcc, 0x0e, 0x84, 0xea,
    0x88, 0x93, 0x15, 0xa8, 0x45, 0x40, 0x78, 0xb1, 0x5c, 0x98, 0x5d, 0xe3, 0xb0, 0xd8, 0x0a, 0xad,
];

/// The longest signature file.
pub const MAX_SIG_FILE: usize = 512;

/// The first line of a pack signature file.
const HEADER: &str = "pack-signature 1";

/// Why a signature does not count, with the spec's code and message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Problem {
    pub code: &'static str,
    pub message: &'static str,
}

const BAD_FILE: Problem = Problem {
    code: "bad_signature_file",
    message: "The signature file is not a pack signature.",
};
const UNTRUSTED: Problem = Problem {
    code: "untrusted_key",
    message: "The pack is signed with a key that is not trusted here.",
};
const BAD_SIGNATURE: Problem = Problem {
    code: "bad_signature",
    message: "The signature does not match the pack.",
};

/// The message signed for an archive whose SHA-256 is `sha256`. The `pack/1`
/// prefix keeps it apart from a feature bundle signature over the same hash.
pub fn message(sha256: &[u8; 32]) -> Vec<u8> {
    format!("pack/1 sign\n{}\n", pack::hex(sha256)).into_bytes()
}

/// `n` bytes from exactly `2 * n` hex digits, `upper` allowing either case.
fn parse_hex<const N: usize>(s: &str, upper: bool) -> Option<[u8; N]> {
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' if upper => Some(b - b'A' + 10),
        _ => None,
    };
    let s = s.as_bytes();
    if s.len() != 2 * N {
        return None;
    }
    let mut out = [0; N];
    for (o, pair) in out.iter_mut().zip(s.chunks(2)) {
        *o = digit(pair[0])? << 4 | digit(pair[1])?;
    }
    Some(out)
}

/// A trusted key written in hex, in either case: 64 digits.
pub fn parse_key(s: &str) -> Option<[u8; 32]> {
    parse_hex(s, true)
}

/// The key and signature a signature file holds: exactly three lines, each
/// ending in a line feed, hex in lower case.
pub fn parse_file(text: &[u8]) -> Result<([u8; 32], [u8; 64]), Problem> {
    if text.len() > MAX_SIG_FILE {
        return Err(BAD_FILE);
    }
    let text = std::str::from_utf8(text).map_err(|_| BAD_FILE)?;
    let body = text.strip_suffix('\n').ok_or(BAD_FILE)?;
    let lines: Vec<&str> = body.split('\n').collect();
    let [header, key, sig] = lines.as_slice() else {
        return Err(BAD_FILE);
    };
    if *header != HEADER {
        return Err(BAD_FILE);
    }
    let key = key
        .strip_prefix("key ")
        .and_then(|k| parse_hex(k, false))
        .ok_or(BAD_FILE)?;
    let sig = sig
        .strip_prefix("sig ")
        .and_then(|s| parse_hex(s, false))
        .ok_or(BAD_FILE)?;
    Ok((key, sig))
}

/// Steps 2 and 3 of the spec's "Verifying", for a key and signature already
/// read (from a file, or from a signed pack entry): the key must be one of
/// `trusted`, then the signature must verify over [`message`].
pub fn verify(
    sha256: &[u8; 32],
    key: &[u8; 32],
    sig: &[u8; 64],
    trusted: &[[u8; 32]],
) -> Result<(), Problem> {
    if !trusted.contains(key) {
        return Err(UNTRUSTED);
    }
    // RFC 8032 5.1.7, cofactorless, S below the group order: dalek's
    // `verify` refuses a non-canonical S and checks [S]B = R + [k]A. The
    // S < L refusal holds only while dalek's `legacy_compatibility` feature
    // stays off (the spec's s-plus-order vector catches it).
    let ok = VerifyingKey::from_bytes(key).is_ok_and(|k| {
        k.verify(&message(sha256), &Signature::from_bytes(sig))
            .is_ok()
    });
    if ok { Ok(()) } else { Err(BAD_SIGNATURE) }
}

/// The spec's "Verifying" for a signature file. Returns the key that signed.
pub fn verify_file(
    sha256: &[u8; 32],
    text: &[u8],
    trusted: &[[u8; 32]],
) -> Result<[u8; 32], Problem> {
    let (key, sig) = parse_file(text)?;
    verify(sha256, &key, &sig, trusted)?;
    Ok(key)
}

/// Whether the client may treat `pack`, which arrived for `listing`, as signed
/// by one of `trusted` (spec page `pack-format`, "Where a signature
/// travels"). All of these must hold:
///
/// 1. The entry carries a signature that verifies against `trusted`, which
///    are the client's own keys and never anything the zone sent.
/// 2. `pack` is archive bytes the client hashed itself (a [`Pack`] from
///    [`pack::validate_archive`] records that hash) and found equal to the
///    entry's hash.
/// 3. `pack` passed the archive checks (it is a [`Pack`] at all), and its
///    manifest's `pack_id` and `version` are the entry's: the signature covers
///    the bytes, not the name the zone put on them.
pub fn signed(listing: &AckPack, pack: &Pack, trusted: &[[u8; 32]]) -> bool {
    let Some(s) = &listing.signature else {
        return false;
    };
    let entry = &listing.pack;
    let [a, b, c] = entry.version;
    pack.archive_sha256 == Some(entry.sha256)
        && pack.manifest.pack_id == entry.id
        && pack.manifest.version == format!("{a}.{b}.{c}")
        && verify(&entry.sha256, &s.key, &s.sig, trusted).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_foundation_key_is_the_published_one() {
        assert_eq!(
            pack::hex(&FOUNDATION_KEY),
            "acdb59af9c06a1dff83ebb60cc0e84ea889315a8454078b15c985de3b0d80aad"
        );
    }

    #[test]
    fn keys_parse_in_either_case_and_files_only_in_lower() {
        let k = "acdb59af9c06a1dff83ebb60cc0e84ea889315a8454078b15c985de3b0d80aad";
        assert_eq!(parse_key(k), Some(FOUNDATION_KEY));
        assert_eq!(parse_key(&k.to_ascii_uppercase()), Some(FOUNDATION_KEY));
        assert_eq!(parse_key(&k[1..]), None);
        let file = format!(
            "{HEADER}\nkey {}\nsig {}\n",
            k.to_ascii_uppercase(),
            "00".repeat(64)
        );
        assert_eq!(parse_file(file.as_bytes()), Err(BAD_FILE));
    }
}
