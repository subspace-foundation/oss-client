//! Arena settings by `?quickfix`: the `server.set` file a zone sends, and the
//! C2S `0x1D` packets that change settings.
//!
//! This follows ASSS (`src/core/quickfix.c`), which Subspace Server .NET and
//! oss-server copy:
//!
//! - `?quickfix [text]` (or `?getsettings`) makes the zone send a file named
//!   `server.set` (S2C `0x10`, not compressed). Each line is
//!   `Section:Key:Value:Min:Max:Help` ending in `\r\n`. `Value` is `<unset>` when
//!   the arena has none. `Min` and `Max` are empty when the key has no range, and
//!   `Help` is the rest of the line, colons and all.
//! - C2S `0x1D` carries NUL-terminated `Section:Key:Value` entries and ends with
//!   an empty string. `Value` is everything after the second colon.
//!   `__pragma:perm:0` makes the changes after it in **that packet** temporary:
//!   ASSS starts every packet as permanent again.
//! - The zone never acknowledges a change. It answers only with
//!   [`REFUSAL`], in chat, when the player may not change settings. Keys the
//!   client uses come back in the arena settings packet (S2C `0x0F`).
//!
//! Both need the zone's `changesettings` capability.

use oss_proto::c2s::SettingChange;

/// The name the zone gives the settings file.
pub const FILE_NAME: &str = "server.set";

/// What ASSS, Subspace Server .NET and oss-server say in chat, word for word,
/// when a player without `changesettings` asks for or sends settings.
pub const REFUSAL: &str = "You are not authorized to view or change settings in this arena.";

/// What a `server.set` line holds for an arena with no value for the key.
const UNSET: &str = "<unset>";

/// The most bytes one `0x1D` packet carries, type byte included. ASSS takes
/// packets of up to 512 bytes, reliable header and all, so this leaves room.
pub const MAX_PACKET: usize = 480;

/// How long after `?quickfix` a `server.set` counts as asked for.
pub const ASK_WINDOW_MS: u64 = 30_000;

/// How long after changes are sent [`REFUSAL`] counts as refusing them.
pub const REFUSAL_WINDOW_MS: u64 = 5_000;

/// The section and key that carry a pragma rather than a setting.
const PRAGMA: &str = "__pragma";

/// One line of `server.set`: a setting the player may change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SettingLine {
    pub section: String,
    pub key: String,
    /// The arena's value; `None` when the zone wrote `<unset>`.
    pub value: Option<String>,
    /// The lower end of the key's range, as written; empty when it has none.
    pub min: String,
    /// The upper end of the key's range, as written; empty when it has none.
    pub max: String,
    pub help: String,
}

impl SettingLine {
    /// The key's range, when both ends are whole numbers. ASSS splits the range
    /// at its first `-`, so a negative lower end can't be written; anything that
    /// doesn't read as two numbers is treated as no range.
    pub fn range(&self) -> Option<(i64, i64)> {
        let min = self.min.trim().parse().ok()?;
        let max = self.max.trim().parse().ok()?;
        (min <= max).then_some((min, max))
    }

    /// Whether `value` is a whole number outside [`Self::range`]. False when the
    /// key has no range or the value isn't a number: ASSS takes any text.
    pub fn out_of_range(&self, value: &str) -> bool {
        match (self.range(), value.trim().parse::<i64>()) {
            (Some((min, max)), Ok(v)) => v < min || v > max,
            _ => false,
        }
    }
}

/// Reads a `server.set` file. Lines end in `\r\n` or `\n`; a last line without
/// one is read too. Lines with fewer than five colons, or an empty section or
/// key, are skipped. Text that isn't UTF-8 is read as Latin-1, the Windows code
/// page zones write in.
pub fn parse_server_set(data: &[u8]) -> Vec<SettingLine> {
    let text = match std::str::from_utf8(data) {
        Ok(t) => t.to_owned(),
        Err(_) => data.iter().map(|&b| b as char).collect(),
    };
    text.split('\n')
        .filter_map(|line| parse_line(line.strip_suffix('\r').unwrap_or(line)))
        .collect()
}

fn parse_line(line: &str) -> Option<SettingLine> {
    let mut parts = line.splitn(6, ':');
    let section = parts.next()?;
    let key = parts.next()?;
    let value = parts.next()?;
    let min = parts.next()?;
    let max = parts.next()?;
    let help = parts.next()?;
    if section.is_empty() || key.is_empty() {
        return None;
    }
    Some(SettingLine {
        section: section.to_owned(),
        key: key.to_owned(),
        value: (value != UNSET).then(|| value.to_owned()),
        min: min.to_owned(),
        max: max.to_owned(),
        help: help.to_owned(),
    })
}

/// One setting to change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub section: String,
    pub key: String,
    pub value: String,
}

impl Change {
    pub fn new(section: &str, key: &str, value: &str) -> Self {
        Self {
            section: section.to_owned(),
            key: key.to_owned(),
            value: value.to_owned(),
        }
    }
}

/// Why changes can't be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChangeError {
    /// The section or key is empty, holds `:` or NUL, or is `__pragma`.
    BadName(String),
    /// The value holds a NUL.
    BadValue(String),
    /// A character the zone's code page (Latin-1) can't hold.
    NotLatin1(String),
    /// One change is too long to fit in a packet.
    TooLong(String),
}

impl std::fmt::Display for ChangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadName(s) => write!(f, "{s}: not a section and key the zone can take"),
            Self::BadValue(s) => write!(f, "{s}: the value can't hold a NUL"),
            Self::NotLatin1(s) => write!(f, "{s}: holds a character the zone can't store"),
            Self::TooLong(s) => write!(f, "{s}: too long to send"),
        }
    }
}

impl std::error::Error for ChangeError {}

fn latin1(s: &str, what: &str) -> Result<Vec<u8>, ChangeError> {
    s.chars()
        .map(|c| u8::try_from(u32::from(c)).map_err(|_| ChangeError::NotLatin1(what.to_owned())))
        .collect()
}

/// The `0x1D` packets that make `changes`, in order, each at most
/// [`MAX_PACKET`] bytes. With `permanent` false every packet starts with
/// `__pragma:perm:0`, since ASSS reads each packet as permanent until told
/// otherwise. No changes gives no packets.
pub fn encode_changes(
    changes: &[Change],
    permanent: bool,
) -> Result<Vec<SettingChange>, ChangeError> {
    let lead: Vec<Vec<u8>> = if permanent {
        Vec::new()
    } else {
        vec![format!("{PRAGMA}:perm:0").into_bytes()]
    };
    // Type byte, the closing empty string, and each lead entry with its NUL.
    let base = 2 + lead.iter().map(|e| e.len() + 1).sum::<usize>();
    let mut packets = Vec::new();
    let mut entries = lead.clone();
    let mut size = base;
    for c in changes {
        let what = format!("{}:{}", c.section, c.key);
        let bad_name = |s: &str| s.is_empty() || s.contains([':', '\0']);
        if bad_name(&c.section) || bad_name(&c.key) || c.section == PRAGMA {
            return Err(ChangeError::BadName(what));
        }
        if c.value.contains('\0') {
            return Err(ChangeError::BadValue(what));
        }
        let mut entry = latin1(&c.section, &what)?;
        entry.push(b':');
        entry.extend(latin1(&c.key, &what)?);
        entry.push(b':');
        entry.extend(latin1(&c.value, &what)?);
        if base + entry.len() + 1 > MAX_PACKET {
            return Err(ChangeError::TooLong(what));
        }
        if size + entry.len() + 1 > MAX_PACKET {
            packets.push(SettingChange {
                entries: std::mem::replace(&mut entries, lead.clone()),
            });
            size = base;
        }
        size += entry.len() + 1;
        entries.push(entry);
    }
    if entries.len() > lead.len() {
        packets.push(SettingChange { entries });
    }
    Ok(packets)
}

/// Whether a `?quickfix` or `?getsettings` command is in `text`, a line the
/// player sends.
pub fn is_settings_command(text: &str) -> bool {
    let text = text.trim_start();
    let Some(rest) = text.strip_prefix('?') else {
        return false;
    };
    let word = rest.split(char::is_whitespace).next().unwrap_or("");
    word.eq_ignore_ascii_case("quickfix") || word.eq_ignore_ascii_case("getsettings")
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_proto::Packet;

    /// A `server.set` as ASSS writes it: invented values, real keys and help.
    const ASSS_FILE: &[u8] = b"Bomb:BombDamageLevel:7500:::Amount of damage a bomb causes at its center point (for all bomb levels)\r\n\
Bomb:EBombShutdownTime:<unset>:::Maximum time recharge is stopped on players hit with an EMP bomb\r\n\
Warbird:InitialBombs:1:0:3:Initial level a ship's bombs fire\r\n\
Javelin:InitialBombs:2:0:3:Initial level a ship's bombs fire\r\n\
Misc:Example:x:a:b:Help: with colons: in it\r\n";

    #[test]
    fn reads_an_asss_file() {
        let lines = parse_server_set(ASSS_FILE);
        assert_eq!(lines.len(), 5);
        assert_eq!(
            lines[0],
            SettingLine {
                section: "Bomb".into(),
                key: "BombDamageLevel".into(),
                value: Some("7500".into()),
                min: String::new(),
                max: String::new(),
                help: "Amount of damage a bomb causes at its center point (for all bomb levels)"
                    .into(),
            }
        );
        assert_eq!(lines[0].range(), None);
        assert_eq!(lines[1].value, None);
        assert_eq!(lines[2].range(), Some((0, 3)));
        // The All expansion: the same key under each ship's section.
        assert_eq!(lines[3].section, "Javelin");
        assert_eq!(lines[4].help, "Help: with colons: in it");
        assert_eq!(lines[4].range(), None);
    }

    #[test]
    fn reads_odd_line_ends_latin1_and_skips_bad_lines() {
        let mut data =
            b"A:B:\xe9t\xe9:::bare newline\nnot a line\r\n:K:v:::no section\r\nC:D:v:1:2:".to_vec();
        data.push(b'h');
        let lines = parse_server_set(&data);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].value.as_deref(), Some("été"));
        assert_eq!(lines[0].help, "bare newline");
        assert_eq!(lines[1].section, "C");
        assert_eq!(lines[1].help, "h");
    }

    #[test]
    fn reads_a_dotnet_file() {
        // Subspace Server .NET writes the same format, with CR and LF in help
        // turned into spaces.
        let data = b"Warbird:MaxBombs:3:0:3:Maximum level a ship's bombs can  fire\r\n";
        let lines = parse_server_set(data);
        assert_eq!(lines[0].range(), Some((0, 3)));
        assert!(lines[0].out_of_range("5"));
        assert!(!lines[0].out_of_range("2"));
        assert!(!lines[0].out_of_range("lots"));
    }

    /// ASSS's `p_settingchange` loop, ported: what the zone makes of a packet.
    fn asss_reads(pkt: &[u8]) -> Vec<(String, String, String, bool)> {
        assert_eq!(pkt[0], 0x1D);
        let mut out = Vec::new();
        let mut permanent = true;
        let mut pos = 1;
        while pos < pkt.len() {
            let end = pos + pkt[pos..].iter().position(|&b| b == 0).unwrap();
            let s: String = pkt[pos..end].iter().map(|&b| b as char).collect();
            let mut parts = s.splitn(3, ':');
            let (Some(sec), Some(key), Some(val)) = (parts.next(), parts.next(), parts.next())
            else {
                panic!("badly formatted setting change: {s:?}");
            };
            if sec == "__pragma" {
                if key == "perm" {
                    permanent = val.parse::<i32>().unwrap_or(0) != 0;
                }
            } else {
                out.push((sec.into(), key.into(), val.into(), permanent));
            }
            pos = end + 1;
            if pkt[pos] == 0 {
                break;
            }
        }
        out
    }

    fn bytes(p: &SettingChange) -> Vec<u8> {
        let mut out = Vec::new();
        p.encode(&mut out);
        out
    }

    #[test]
    fn asss_reads_the_changes_sent() {
        let changes = [
            Change::new("Bomb", "BombExplodeDelay", "120"),
            Change::new("Misc", "Greeting", "a:b"),
            Change::new("Misc", "Empty", ""),
        ];
        for permanent in [true, false] {
            let packets = encode_changes(&changes, permanent).unwrap();
            assert_eq!(packets.len(), 1);
            let got = asss_reads(&bytes(&packets[0]));
            let want: Vec<_> = changes
                .iter()
                .map(|c| (c.section.clone(), c.key.clone(), c.value.clone(), permanent))
                .collect();
            assert_eq!(got, want);
        }
    }

    #[test]
    fn splits_long_lists_and_repeats_the_pragma() {
        let changes: Vec<_> = (0..200)
            .map(|i| Change::new("Warbird", &format!("Key{i}"), &i.to_string()))
            .collect();
        for permanent in [true, false] {
            let packets = encode_changes(&changes, permanent).unwrap();
            assert!(packets.len() > 1);
            let mut got = Vec::new();
            for p in &packets {
                let b = bytes(p);
                assert!(b.len() <= MAX_PACKET, "{} bytes", b.len());
                if !permanent {
                    assert_eq!(p.entries[0], b"__pragma:perm:0");
                }
                got.extend(asss_reads(&b));
            }
            assert_eq!(got.len(), 200);
            assert!(got.iter().all(|g| g.3 == permanent));
            assert_eq!(got[199].1, "Key199");
        }
    }

    #[test]
    fn refuses_what_the_zone_cant_take() {
        let bad = |c: Change| encode_changes(&[c], true).unwrap_err();
        assert!(matches!(
            bad(Change::new("A:B", "K", "v")),
            ChangeError::BadName(_)
        ));
        assert!(matches!(
            bad(Change::new("A", "", "v")),
            ChangeError::BadName(_)
        ));
        assert!(matches!(
            bad(Change::new("__pragma", "flush", "1")),
            ChangeError::BadName(_)
        ));
        assert!(matches!(
            bad(Change::new("A", "K", "v\0")),
            ChangeError::BadValue(_)
        ));
        assert!(matches!(
            bad(Change::new("A", "K", "☃")),
            ChangeError::NotLatin1(_)
        ));
        assert!(matches!(
            bad(Change::new("A", "K", &"x".repeat(MAX_PACKET))),
            ChangeError::TooLong(_)
        ));
        assert!(encode_changes(&[], false).unwrap().is_empty());
        // Latin-1 goes as one byte each.
        let p = encode_changes(&[Change::new("A", "K", "été")], true).unwrap();
        assert_eq!(p[0].entries[0], b"A:K:\xe9t\xe9");
    }

    #[test]
    fn knows_the_settings_commands() {
        assert!(is_settings_command("?quickfix"));
        assert!(is_settings_command("?QuickFix bomb"));
        assert!(is_settings_command("  ?getsettings"));
        assert!(!is_settings_command("?quickfixer"));
        assert!(!is_settings_command("quickfix"));
        assert!(!is_settings_command("?help quickfix"));
    }
}
