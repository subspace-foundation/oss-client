//! What a login says about the computer it comes from: the machine id and the
//! timezone bias.
//!
//! Both go in every login packet, and a zone forwards both to its billing
//! server. **They are worth getting right, because zones act on them.** A zone
//! bans by machine id (ASSS `core/auth_ban.c`, subgame's `*kill <minutes>`),
//! links names that share one into aliases (ASSS `database/aliasdb.c`), and a
//! billing server refuses a login whose machine id or timezone bias no real
//! client could have sent (`InvalidMachineID` and `InvalidTimeZoneBias` in the
//! SSBilling 2 source). So a value every copy shares makes every player one
//! computer, and one ban takes them all out; ASSS's alias lookup already has to
//! skip one such value, `0x12345678`, which a chat client sent.
//!
//! **The machine id is the original SubSpace client's**: the volume serial
//! number of drive `C:`, as mervbot records it (`BOT_INFO::resetSystemInfo`,
//! `MervBot/botinfo.cpp`). Per computer, not per install: two copies on one
//! computer send the same id, as two copies of the original did. Only where no
//! serial can be read (no drive `C:`, or a system that has none) is a random
//! value kept beside the settings instead, in [`MACHINE_ID_FILE`]; that one is
//! per install, since there is nothing per computer to read.
//!
//! **The timezone bias is the standard one**, UTC minus local time in minutes
//! as Windows keeps it (`TIME_ZONE_INFORMATION::Bias`): 0 in London, 300 in New
//! York, -60 in Paris, all year. mervbot sends exactly that; nullspace adds the
//! daylight-saving shift while it is in force. Which the original did is not
//! recorded anywhere we hold, so this follows mervbot, the older of the two.
//!
//! **What it gives away.** The serial identifies the computer to every zone a
//! player visits and to its billing server, which is what the field is for: it
//! is the same number the original client sent. It reveals nothing else about
//! the machine — Windows picks it when the drive is formatted — and the bias
//! says no more than the player's timezone.

use std::path::Path;
use std::sync::OnceLock;

/// The file, in the settings folder, that keeps the machine id when the
/// computer has no volume serial to send.
pub const MACHINE_ID_FILE: &str = "machine_id.txt";

/// The machine id to log in with.
///
/// `fallback` is the file to keep a random id in when no serial can be read
/// (normally [`MACHINE_ID_FILE`] in the settings folder); with `None` such a
/// computer gets one random id per run instead.
pub fn machine_id(fallback: Option<&Path>) -> u32 {
    from_serial(volume_serial(), || match fallback {
        Some(path) => kept(path, random_id),
        None => *PER_RUN.get_or_init(random_id),
    })
}

/// This computer's standard timezone bias, in minutes (UTC minus local time);
/// 0 when the system cannot say.
pub fn timezone_bias() -> i16 {
    sys::timezone_bias()
        .and_then(|b| i16::try_from(b).ok())
        .unwrap_or(0)
}

static PER_RUN: OnceLock<u32> = OnceLock::new();
static SERIAL: OnceLock<Option<u32>> = OnceLock::new();

/// Drive `C:`'s volume serial, read once per run.
fn volume_serial() -> Option<u32> {
    *SERIAL.get_or_init(sys::volume_serial)
}

/// mervbot's rule, given what the drive reported: a serial of 0, 1 or all ones
/// means none, and then the fallback is used. Either way an id over
/// `0x7fffffff` has `0x7fffffff` added, wrapping, which folds most of the top
/// half into the positive range a billing server checks for.
fn from_serial(serial: Option<u32>, fallback: impl FnOnce() -> u32) -> u32 {
    let id = match serial {
        Some(s) if !matches!(s, 0 | 1 | u32::MAX) => s,
        _ => fallback(),
    };
    if id > 0x7FFF_FFFF {
        id.wrapping_add(0x7FFF_FFFF)
    } else {
        id
    }
}

/// The lowest id SSBilling 2 accepts (`InvalidMachineID` refuses anything
/// below 2000 but 101), and the highest positive one.
const RANDOM_RANGE: std::ops::RangeInclusive<u32> = 2000..=0x7FFF_FFFF;

/// The id kept in `path`, or a new one from `make` written there. A file that
/// cannot be read or holds anything else is replaced; one that cannot be
/// written still gives an id, just not a kept one.
fn kept(path: &Path, make: impl FnOnce() -> u32) -> u32 {
    let read = std::fs::read_to_string(path).ok().and_then(|s| {
        u32::from_str_radix(s.trim().trim_start_matches("0x"), 16)
            .ok()
            .filter(|id| RANDOM_RANGE.contains(id))
    });
    if let Some(id) = read {
        return id;
    }
    let id = make();
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, format!("{id:08x}\n")));
    if let Err(e) = written {
        log::warn!("machine id: could not keep it in {}: {e}", path.display());
    }
    id
}

/// A random id in [`RANDOM_RANGE`], from the standard library's per-process
/// random hash keys, the clock and (outside a browser) the process id.
fn random_id() -> u32 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    // A browser has no process ids (std panics there); the clock and the
    // hash keys are enough.
    #[cfg(not(target_arch = "wasm32"))]
    h.write_u32(std::process::id());
    let span = RANDOM_RANGE.end() - RANDOM_RANGE.start() + 1;
    RANDOM_RANGE.start() + (h.finish() % u64::from(span)) as u32
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod sys {
    use windows_sys::Win32::Storage::FileSystem::GetVolumeInformationW;
    use windows_sys::Win32::System::Time::{
        GetTimeZoneInformation, TIME_ZONE_ID_INVALID, TIME_ZONE_INFORMATION,
    };

    pub fn volume_serial() -> Option<u32> {
        let root: Vec<u16> = "C:\\".encode_utf16().chain(Some(0)).collect();
        let mut serial = 0u32;
        let (text, number) = (std::ptr::null_mut(), std::ptr::null_mut());
        // SAFETY: `root` is NUL-terminated and lives across the call; the only
        // out-pointer passed is `serial`, a valid `u32`; every buffer not
        // wanted is null with a size of 0, which the function documents.
        let ok = unsafe {
            GetVolumeInformationW(root.as_ptr(), text, 0, &mut serial, number, number, text, 0)
        };
        (ok != 0).then_some(serial)
    }

    pub fn timezone_bias() -> Option<i32> {
        let mut tzi = TIME_ZONE_INFORMATION::default();
        // SAFETY: `tzi` is a valid, writable `TIME_ZONE_INFORMATION`.
        let r = unsafe { GetTimeZoneInformation(&mut tzi) };
        (r != TIME_ZONE_ID_INVALID).then_some(tzi.Bias)
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod sys {
    /// No drive `C:` to read.
    pub fn volume_serial() -> Option<u32> {
        None
    }

    /// The standard offset is the smaller of two half a year apart, since
    /// daylight saving only ever adds; the bias is its negation.
    pub fn timezone_bias() -> Option<i32> {
        let now = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .ok()?
            .as_secs() as libc::time_t;
        let a = offset(now)?;
        let b = offset(now + 182 * 86_400)?;
        Some(super::standard_bias(a, b))
    }

    fn offset(t: libc::time_t) -> Option<i64> {
        // SAFETY: `libc::tm` is plain old data, for which all zeros is valid.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both pointers are to live, valid values for the call.
        let r = unsafe { libc::localtime_r(&t, &mut tm) };
        // `tm_gmtoff` is a `c_long`: already `i64` on 64-bit targets, `i32` on 32-bit ones.
        #[allow(clippy::useless_conversion)]
        let gmtoff = i64::from(tm.tm_gmtoff);
        (!r.is_null()).then_some(gmtoff)
    }
}

#[cfg(not(any(windows, unix)))]
mod sys {
    pub fn volume_serial() -> Option<u32> {
        None
    }
    pub fn timezone_bias() -> Option<i32> {
        None
    }
}

/// The standard bias from two UTC offsets in seconds, half a year apart.
#[cfg_attr(not(unix), allow(dead_code))]
fn standard_bias(a: i64, b: i64) -> i32 {
    (-(a.min(b)) / 60) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own under the system's temporary folder.
    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!(
            "oss-session-machine-{name}-{}-{}",
            std::process::id(),
            random_id()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_serial_is_the_id_whatever_the_settings_folder() {
        // The real method is per computer: two installs, one id.
        let a = from_serial(Some(0x1234_5678), || 7);
        let b = from_serial(Some(0x1234_5678), || 8);
        assert_eq!(a, 0x1234_5678);
        assert_eq!(a, b, "two settings folders on one computer");
    }

    #[test]
    fn no_usable_serial_falls_back() {
        for none in [None, Some(0), Some(1), Some(u32::MAX)] {
            assert_eq!(from_serial(none, || 0x0042_4242), 0x0042_4242, "{none:?}");
        }
    }

    #[test]
    fn the_top_half_is_folded_as_mervbot_folds_it() {
        assert_eq!(from_serial(Some(0x7FFF_FFFF), || 0), 0x7FFF_FFFF);
        assert_eq!(from_serial(Some(0x8000_0001), || 0), 0);
        assert_eq!(from_serial(Some(0xC000_0000), || 0), 0x3FFF_FFFF);
        assert_eq!(from_serial(None, || 0xFFFF_FFFE), 0x7FFF_FFFD);
    }

    #[test]
    fn one_install_keeps_its_id_and_two_installs_differ() {
        let one = scratch("one").join(MACHINE_ID_FILE);
        let two = scratch("two").join(MACHINE_ID_FILE);
        let first = kept(&one, || 0x0011_2233);
        assert_eq!(first, 0x0011_2233);
        // Every later run reads it back, whatever it would have made.
        assert_eq!(kept(&one, || 0x0044_5566), first);
        assert_eq!(kept(&one, || 0x0077_8899), first);
        // A second settings folder has its own.
        assert_eq!(kept(&two, || 0x0044_5566), 0x0044_5566);
        assert_ne!(kept(&one, random_id), kept(&two, random_id));
        let _ = std::fs::remove_dir_all(one.parent().unwrap());
        let _ = std::fs::remove_dir_all(two.parent().unwrap());
    }

    #[test]
    fn a_damaged_file_is_replaced() {
        let dir = scratch("damaged");
        let f = dir.join(MACHINE_ID_FILE);
        for junk in ["", "not hex", "00000001", "ffffffff"] {
            std::fs::write(&f, junk).unwrap();
            assert_eq!(kept(&f, || 0x0055_5555), 0x0055_5555, "{junk:?}");
            std::fs::remove_file(&f).unwrap();
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn random_ids_are_ones_a_billing_server_accepts() {
        for _ in 0..1000 {
            assert!(RANDOM_RANGE.contains(&random_id()));
        }
    }

    #[test]
    fn this_computer_gives_the_same_id_every_time() {
        let dir = scratch("same");
        let f = dir.join(MACHINE_ID_FILE);
        let a = machine_id(Some(&f));
        assert_eq!(machine_id(Some(&f)), a);
        assert_eq!(machine_id(None), machine_id(None));
        assert_ne!(a, 0x0C55_0C55);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_standard_bias_ignores_daylight_saving() {
        // London: +0 in winter, +1h in summer.
        assert_eq!(standard_bias(0, 3600), 0);
        assert_eq!(standard_bias(3600, 0), 0);
        // New York, either half of the year first.
        assert_eq!(standard_bias(-5 * 3600, -4 * 3600), 300);
        // Sydney: daylight saving in January.
        assert_eq!(standard_bias(11 * 3600, 10 * 3600), -600);
        // India, no daylight saving, half an hour.
        assert_eq!(standard_bias(19_800, 19_800), -330);
    }

    #[test]
    fn this_computers_bias_is_one_a_billing_server_accepts() {
        let b = timezone_bias();
        assert!((-780..=780).contains(&b), "{b}");
        assert_eq!(b % 15, 0, "a real timezone is whole quarter hours: {b}");
    }
}
