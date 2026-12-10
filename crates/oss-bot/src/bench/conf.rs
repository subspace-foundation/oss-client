//! Arena settings from a zone's `.conf` text, for the bench.
//!
//! Each `Section:Key` the client settings packet carries (see
//! [`oss_proto::settings::layout`]) is written into a packet that starts as the
//! sandbox's settings, and the packet is read back as the simulation's
//! settings. Values are taken as the packet carries them: the few that a zone
//! scales on the way (for example the damage values, sent x1000) must be
//! written scaled. Keys the packet does not carry are listed, not refused, as a
//! zone's file has many the client never sees.

use oss_proto::ClientSettings;
use oss_sim::ArenaSettings;

/// The settings, and the keys that were not used.
pub struct Loaded {
    pub settings: ArenaSettings,
    pub unused: Vec<String>,
}

/// Reads `.conf` text: `[Section]` lines, then `Key=Value` lines; `;` and `#`
/// start comments. Section and key names are compared without regard to case.
pub fn load(text: &str) -> Result<Loaded, String> {
    let mut packet = Vec::new();
    ArenaSettings::sandbox()
        .to_client_settings()
        .encode(&mut packet);
    let layout = oss_proto::settings::layout();
    let mut unused = Vec::new();
    let mut section = String::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split([';', '#']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            section = s.trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err(format!("line {}: expected Key=Value", n + 1));
        };
        let name = format!("{section}:{}", key.trim());
        let places: Vec<_> = layout
            .iter()
            .filter(|l| l.name.eq_ignore_ascii_case(&name))
            .collect();
        if places.is_empty() {
            unused.push(name);
            continue;
        }
        let v: i64 = value
            .trim()
            .parse()
            .map_err(|_| format!("line {}: {name} is not a whole number", n + 1))?;
        for place in places {
            write_bits(&mut packet, place.bit_offset, place.bit_len, v);
        }
    }
    let cs = ClientSettings::decode(&packet).map_err(|e| format!("settings: {e:?}"))?;
    Ok(Loaded {
        settings: ArenaSettings::from_client_settings(&cs),
        unused,
    })
}

/// Writes the low `len` bits of `v` at bit `offset`, least significant first.
fn write_bits(packet: &mut [u8], offset: u32, len: u32, v: i64) {
    for k in 0..len {
        let at = (offset + k) as usize;
        let (byte, bit) = (at / 8, at % 8);
        if byte >= packet.len() {
            return;
        }
        if (v >> k) & 1 == 1 {
            packet[byte] |= 1 << bit;
        } else {
            packet[byte] &= !(1 << bit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setting_reaches_the_simulation() {
        let base = ArenaSettings::sandbox();
        let l = load(
            "; a comment\n[Warbird]\nMaximumSpeed = 4321 # top speed\n\n[Kill]\nEnterDelay=150\n[Nowhere]\nThing=1\n",
        )
        .expect("loads");
        assert_eq!(l.settings.ships[0].maximum_speed, 4321);
        assert_eq!(
            l.settings.ships[1].maximum_speed,
            base.ships[1].maximum_speed
        );
        assert_eq!(l.unused, vec!["Nowhere:Thing".to_string()]);
    }

    #[test]
    fn empty_text_is_the_sandbox() {
        let l = load("").expect("loads");
        assert_eq!(
            l.settings.ships[3].maximum_speed,
            ArenaSettings::sandbox().ships[3].maximum_speed
        );
    }

    #[test]
    fn bad_lines_are_refused() {
        assert!(load("[Warbird]\nMaximumSpeed=fast\n").is_err());
        assert!(load("[Warbird]\njust words\n").is_err());
    }
}
