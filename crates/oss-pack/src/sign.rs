//! Detached Ed25519 signatures of feature bundles and packs.
//!
//! A secret key never comes from the command line or from this repository:
//! [`read_secret`] takes it from a file only its owner can read, or from an
//! environment variable a CI job fills from its secret store.

use std::path::Path;

use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use oss_session::pack;

use crate::feature::Bad;

/// The longest signature file.
pub const MAX_SIG_FILE: usize = 512;

struct Format {
    domain: &'static str,
    name: &'static str,
    signature: &'static str,
}

const BUNDLE: Format = Format {
    domain: "feature-bundle",
    name: "bundle",
    signature: "feature bundle signature",
};
const PACK: Format = Format {
    domain: "pack",
    name: "pack",
    signature: "pack signature",
};

/// The message signed for a feature bundle.
pub fn message(sha256: &[u8; 32]) -> Vec<u8> {
    BUNDLE.message(sha256)
}

fn lower_hex(s: &str, n: usize) -> Option<Vec<u8>> {
    (s.len() == 2 * n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
    .then(|| crate::parse_hex(s))
    .flatten()
}

/// A public key in hex, in either case: 64 digits.
pub fn parse_key(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    crate::parse_hex(&s.to_ascii_lowercase())?.try_into().ok()
}

/// The key and signature a feature bundle signature file holds.
pub fn parse_file(text: &[u8]) -> Result<([u8; 32], [u8; 64]), Bad> {
    BUNDLE.parse(text)
}

/// The key and signature a pack signature file holds.
pub fn parse_pack_file(text: &[u8]) -> Result<([u8; 32], [u8; 64]), Bad> {
    PACK.parse(text)
}

/// A pack signature checked as a zone checks the one a feature bundle carries
/// (feature-bundle 0.13.0, "The pack's signature"): against the pack archive's
/// SHA-256, with the key the file names as the one trusted key. It shows the
/// file is well formed and signed by that key, never that the key is trusted.
/// Returns that key.
pub fn verify_pack_signature_own(sha256: &[u8; 32], sig_file: &[u8]) -> Result<[u8; 32], Bad> {
    let (key, _) = PACK.parse(sig_file)?;
    PACK.verify(sha256, sig_file, &[key])
}

impl Format {
    fn message(&self, sha256: &[u8; 32]) -> Vec<u8> {
        format!("{}/1 sign\n{}\n", self.domain, pack::hex(sha256)).into_bytes()
    }

    fn parse(&self, text: &[u8]) -> Result<([u8; 32], [u8; 64]), Bad> {
        let bad_file = || Bad {
            code: "bad_signature_file",
            at: None,
            message: format!("The signature file is not a {}.", self.signature),
            inner: None,
        };
        if text.len() > MAX_SIG_FILE {
            return Err(bad_file());
        }
        let text = std::str::from_utf8(text).map_err(|_| bad_file())?;
        let body = text.strip_suffix('\n').ok_or_else(bad_file)?;
        let lines: Vec<&str> = body.split('\n').collect();
        let [header, key, sig] = lines.as_slice() else {
            return Err(bad_file());
        };
        if header.strip_suffix("-signature 1") != Some(self.domain) {
            return Err(bad_file());
        }
        let key = key
            .strip_prefix("key ")
            .and_then(|k| lower_hex(k, 32))
            .ok_or_else(bad_file)?;
        let sig = sig
            .strip_prefix("sig ")
            .and_then(|s| lower_hex(s, 64))
            .ok_or_else(bad_file)?;
        Ok((
            key.try_into().expect("32 bytes"),
            sig.try_into().expect("64 bytes"),
        ))
    }

    fn verify(
        &self,
        sha256: &[u8; 32],
        sig_file: &[u8],
        trusted: &[[u8; 32]],
    ) -> Result<[u8; 32], Bad> {
        let (key, sig) = self.parse(sig_file)?;
        if !trusted.contains(&key) {
            return Err(Bad {
                code: "untrusted_key",
                at: None,
                message: format!(
                    "The {} is signed with a key that is not trusted here.",
                    self.name
                ),
                inner: None,
            });
        }
        // RFC 8032 5.1.7, cofactorless, S below the group order: dalek's
        // `verify` refuses a non-canonical S and checks [S]B = R + [k]A. The
        // S < L refusal holds only while dalek's `legacy_compatibility` feature
        // stays off: it would accept S >= L (the s-plus-order vector catches it).
        let ok = VerifyingKey::from_bytes(&key).ok().is_some_and(|k| {
            k.verify(&self.message(sha256), &Signature::from_bytes(&sig))
                .is_ok()
        });
        if !ok {
            return Err(Bad {
                code: "bad_signature",
                at: None,
                message: format!("The signature does not match the {}.", self.name),
                inner: None,
            });
        }
        Ok(key)
    }

    fn sign(&self, sha256: &[u8; 32], secret: &[u8; 32]) -> String {
        let key = SigningKey::from_bytes(secret);
        let sig = key.sign(&self.message(sha256));
        format!(
            "{}-signature 1\nkey {}\nsig {}\n",
            self.domain,
            pack::hex(&key.verifying_key().to_bytes()),
            pack::hex(&sig.to_bytes())
        )
    }
}

/// Verifies the signature file `sig_file` for the archive whose SHA-256 is
/// `sha256` against `trusted`, in the page's order. Returns the key that
/// signed it.
pub fn verify(sha256: &[u8; 32], sig_file: &[u8], trusted: &[[u8; 32]]) -> Result<[u8; 32], Bad> {
    BUNDLE.verify(sha256, sig_file, trusted)
}

/// Verify a detached pack signature against the trusted public keys.
pub fn verify_pack_signature(
    sha256: &[u8; 32],
    sig_file: &[u8],
    trusted: &[[u8; 32]],
) -> Result<[u8; 32], Bad> {
    PACK.verify(sha256, sig_file, trusted)
}

/// The public key of a secret key (its 32-byte seed).
pub fn public_key(secret: &[u8; 32]) -> [u8; 32] {
    SigningKey::from_bytes(secret).verifying_key().to_bytes()
}

/// The signature file for the archive whose SHA-256 is `sha256`.
pub fn sign(sha256: &[u8; 32], secret: &[u8; 32]) -> String {
    BUNDLE.sign(sha256, secret)
}

/// The detached signature of a pack archive.
pub fn sign_pack(sha256: &[u8; 32], secret: &[u8; 32]) -> String {
    PACK.sign(sha256, secret)
}

/// A new secret key from the operating system's random source.
pub fn new_secret() -> std::io::Result<[u8; 32]> {
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).map_err(|e| std::io::Error::other(e.to_string()))?;
    Ok(seed)
}

/// The text of a secret key file.
pub fn secret_file(secret: &[u8; 32]) -> String {
    format!("feature-bundle-secret-key 1\nseed {}\n", pack::hex(secret))
}

/// The secret key in the text of a secret key file, or in the value of an
/// environment variable (the same text, or the 64 hex digits alone).
pub fn parse_secret(text: &str) -> Option<[u8; 32]> {
    let t = text.trim();
    let hex = match t.strip_prefix("feature-bundle-secret-key 1") {
        Some(rest) => rest.trim_start().strip_prefix("seed ")?.trim(),
        None => t,
    };
    lower_hex(&hex.to_ascii_lowercase(), 32)?.try_into().ok()
}

/// Where a secret key comes from.
pub enum SecretFrom<'a> {
    /// A key file.
    File(&'a Path),
    /// An environment variable, by name.
    Env(&'a str),
}

/// Reads a secret key. On Unix a key file that is a link, belongs to another
/// user, or that other users can read is refused, as ssh refuses one; on
/// Windows those checks are not made.
pub fn read_secret(from: SecretFrom<'_>) -> Result<[u8; 32], String> {
    match from {
        SecretFrom::File(path) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                // The file itself, not what a link points at.
                let meta = std::fs::symlink_metadata(path)
                    .map_err(|e| format!("{}: could not read it: {e}.", path.display()))?;
                if !meta.file_type().is_file() {
                    return Err(format!(
                        "{}: a key file must be a plain file, not a link or a folder.",
                        path.display()
                    ));
                }
                if meta.uid() != rustix::process::geteuid().as_raw() {
                    return Err(format!(
                        "{}: this key file belongs to another user; use a key file of your own.",
                        path.display()
                    ));
                }
                if meta.permissions().mode() & 0o077 != 0 {
                    return Err(format!(
                        "{}: other users can read this key file; make it private with `chmod 600`.",
                        path.display()
                    ));
                }
            }
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("{}: could not read it: {e}.", path.display()))?;
            parse_secret(&text).ok_or_else(|| {
                format!(
                    "{}: this is not a feature bundle secret key.",
                    path.display()
                )
            })
        }
        SecretFrom::Env(name) => {
            let text = std::env::var(name)
                .map_err(|_| format!("the environment variable {name} is not set."))?;
            parse_secret(&text).ok_or_else(|| {
                format!(
                    "the environment variable {name} does not hold a feature bundle secret key."
                )
            })
        }
    }
}

/// Writes a new secret key file at `path`, readable only by its owner; never
/// replaces a file that is there. Returns the public key.
pub fn write_secret(path: &Path, secret: &[u8; 32]) -> std::io::Result<[u8; 32]> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    f.write_all(secret_file(secret).as_bytes())?;
    f.sync_all()?;
    Ok(public_key(secret))
}
