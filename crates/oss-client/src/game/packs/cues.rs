//! The zone's `CUE` messages (spec page `pack-cues`): a pack's own sound or
//! music track played, looped or stopped at the server's word, with no
//! script needed. A cue plays under lua-client-api's API 2 sound rules,
//! whatever the pack's `api_version`, and shares the pack's limits with its
//! own script calls: 8 sound starts and 2 music changes a second (the
//! mixer keeps 16 of its sounds at once, stopping the oldest).

use std::collections::{BTreeMap, BTreeSet};

use oss_proto::ext::cues::{Cue, CueKind, CueOp};

use super::{Request, Track, sound_key};

/// The most missing cue names kept (and logged) for one pack: past them a
/// zone's flood of names costs nothing more.
pub(super) const MAX_UNKNOWN: usize = 64;

/// A pack with no script that the zone may cue: what its cues play from,
/// and its own sound and music limits (a pack with a script uses its
/// sandbox's, counted with its calls).
#[derive(Debug)]
pub(super) struct Quiet {
    pub pack_idx: u16,
    /// Its files directly in `sounds/`, the only ones a cue can name.
    pub files: BTreeMap<String, Vec<u8>>,
    pub sounds: (u64, u32),
    pub music: (u64, u32),
}

impl Quiet {
    pub fn new(pack_idx: u16, files: &BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            pack_idx,
            files: cue_files(files),
            sounds: (0, 0),
            music: (0, 0),
        }
    }
}

/// The pack files a cue can name: directly in `sounds/`, as `ogg`, `wav`
/// or `wa2`.
pub(super) fn cue_files(files: &BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
    files
        .iter()
        .filter(|(p, _)| {
            p.strip_prefix("sounds/").is_some_and(|stem| {
                !stem.contains('/')
                    && [".ogg", ".wav", ".wa2"]
                        .iter()
                        .any(|ext| stem.ends_with(ext))
            })
        })
        .map(|(p, b)| (p.clone(), b.clone()))
        .collect()
}

/// `sounds/<name>` as the pack has it: `ogg`, then `wav`, then `wa2`. The
/// first that exists is the cue's file, even one that fails to decode.
fn find<'a>(files: &'a BTreeMap<String, Vec<u8>>, name: &str) -> Option<(String, &'a [u8])> {
    ["ogg", "wav", "wa2"].iter().find_map(|ext| {
        let path = format!("sounds/{name}.{ext}");
        let data = files.get(&path)?;
        Some((path, data.as_slice()))
    })
}

/// The pack a cue plays from, and how it takes its limits.
pub(super) struct Cued<'a> {
    pub pack_id: &'a str,
    /// Its reloads, for the decode cache's key ([`sound_key`]).
    pub generation: u32,
    pub files: &'a BTreeMap<String, Vec<u8>>,
    /// Muted in the Packs menu: it starts nothing, but may stop its music.
    pub muted: bool,
    /// Takes one of this second's sound starts: `false` when they are used.
    pub take_sound: &'a mut dyn FnMut() -> bool,
    /// Takes one of this second's music changes.
    pub take_music: &'a mut dyn FnMut() -> bool,
}

/// What a cue asks of the audio, if anything: `None` for one the pack's
/// limits, its mute, "Allow pack music" off (`music_allowed`) or a name it
/// lacks drop. A missing name is logged once for each pack and name, in
/// `unknown`.
pub(super) fn play(
    p: Cued,
    cue: &Cue,
    music_allowed: bool,
    unknown: &mut BTreeSet<(String, String)>,
) -> Option<Request> {
    let pack = p.pack_id.to_string();
    let starts = cue.op != CueOp::Stop;
    if starts && p.muted {
        return None;
    }
    // a start names a file; a missing one is logged once, and takes none of
    // the limits
    let file = if starts {
        match find(p.files, &cue.name) {
            Some(f) => Some(f),
            None => {
                let kept = unknown
                    .range((pack.clone(), String::new())..)
                    .take_while(|(p, _)| *p == pack)
                    .take(MAX_UNKNOWN)
                    .count();
                if kept < MAX_UNKNOWN && unknown.insert((pack.clone(), cue.name.clone())) {
                    log::info!("[{pack}] cue: the pack has no sound {:?}", cue.name);
                }
                return None;
            }
        }
    } else {
        None
    };
    let looped = cue.op == CueOp::Loop;
    match cue.kind {
        CueKind::Sound => match file {
            None => Some(Request::StopSound {
                pack,
                name: cue.name.clone(),
            }),
            Some((path, data)) => (p.take_sound)().then(|| Request::Sound {
                key: sound_key(&pack, p.generation, &path),
                data: data.to_vec(),
                volume: 1.0,
                at: None,
                pitch: 1.0,
                name: Some(cue.name.clone()),
                ogg: path.ends_with(".ogg"),
                looped,
                pack,
            }),
        },
        // With pack music off a track is not started at all, to become
        // audible later; a stop still stops one.
        CueKind::Music if starts && !music_allowed => None,
        CueKind::Music => (p.take_music)().then(|| Request::Music {
            pack,
            track: file.map(|(path, data)| Track {
                data: data.to_vec(),
                ogg: path.ends_with(".ogg"),
                volume: 1.0,
                looped,
                fade: 0.0,
                crossfade: 0.0,
            }),
            fade: 0.0,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_sandbox::client::per_second;

    fn cue(op: CueOp, kind: CueKind, name: &str) -> Cue {
        Cue {
            version: 0,
            op,
            kind,
            name: name.into(),
        }
    }

    fn files(paths: &[&str]) -> BTreeMap<String, Vec<u8>> {
        paths
            .iter()
            .map(|p| (p.to_string(), p.as_bytes().to_vec()))
            .collect()
    }

    /// Plays `c` from `files`, with no limit reached.
    fn run(files: &BTreeMap<String, Vec<u8>>, c: &Cue, music: bool) -> Option<Request> {
        let (mut s, mut m) = (|| true, || true);
        let p = Cued {
            pack_id: "p",
            generation: 0,
            files,
            muted: false,
            take_sound: &mut s,
            take_music: &mut m,
        };
        play(p, c, music, &mut BTreeSet::new())
    }

    fn played(r: Option<Request>) -> (String, bool, bool) {
        match r {
            Some(Request::Sound {
                key, ogg, looped, ..
            }) => (key, ogg, looped),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_name_is_found_as_ogg_then_wav_then_wa2_and_only_directly_in_sounds() {
        let all = files(&["sounds/a.ogg", "sounds/a.wav", "sounds/a.wa2"]);
        let c = cue(CueOp::Play, CueKind::Sound, "a");
        assert_eq!(
            played(run(&cue_files(&all), &c, true)),
            ("pack:p:0:sounds/a.ogg".into(), true, false)
        );
        let two = files(&["sounds/a.wav", "sounds/a.wa2"]);
        assert_eq!(
            played(run(&cue_files(&two), &c, true)).0,
            "pack:p:0:sounds/a.wav"
        );
        let one = files(&["sounds/a.wa2"]);
        assert_eq!(
            played(run(&cue_files(&one), &c, true)).0,
            "pack:p:0:sounds/a.wa2"
        );
        // the first that exists is the file, even an empty one that will not
        // decode: the next is not tried
        let mut broken = files(&["sounds/a.wav"]);
        broken.insert("sounds/a.ogg".into(), Vec::new());
        assert_eq!(
            played(run(&cue_files(&broken), &c, true)).0,
            "pack:p:0:sounds/a.ogg"
        );
        // a subfolder, or a file outside sounds/, is not cued
        let deep = cue_files(&files(&["sounds/x/a.ogg", "assets/a.ogg", "sounds/a.txt"]));
        assert!(deep.is_empty(), "{deep:?}");
    }

    #[test]
    fn play_loop_and_stop_a_sound_keyed_by_its_name() {
        let f = cue_files(&files(&["sounds/hum.wav"]));
        let (_, _, looped) = played(run(&f, &cue(CueOp::Loop, CueKind::Sound, "hum"), true));
        assert!(looped);
        match run(&f, &cue(CueOp::Play, CueKind::Sound, "hum"), true) {
            Some(Request::Sound {
                name, volume, at, ..
            }) => assert_eq!((name.as_deref(), volume, at), (Some("hum"), 1.0, None)),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            run(&f, &cue(CueOp::Stop, CueKind::Sound, "hum"), true),
            Some(Request::StopSound {
                pack: "p".into(),
                name: "hum".into()
            })
        );
    }

    #[test]
    fn music_plays_once_or_loops_with_the_default_fades_and_stops() {
        let f = cue_files(&files(&["sounds/boss.ogg"]));
        let track = |r: Option<Request>| match r {
            Some(Request::Music { track, fade, .. }) => (track, fade),
            other => panic!("{other:?}"),
        };
        let (t, _) = track(run(&f, &cue(CueOp::Loop, CueKind::Music, "boss"), true));
        let t = t.expect("a track");
        assert!(t.looped && t.ogg);
        assert_eq!((t.volume, t.fade, t.crossfade), (1.0, 0.0, 0.0));
        let (t, _) = track(run(&f, &cue(CueOp::Play, CueKind::Music, "boss"), true));
        assert!(!t.expect("a track").looped);
        // a stop, whatever its name says
        assert_eq!(
            track(run(&f, &cue(CueOp::Stop, CueKind::Music, ""), true)),
            (None, 0.0)
        );
        assert_eq!(
            track(run(&f, &cue(CueOp::Stop, CueKind::Music, "other"), true)),
            (None, 0.0)
        );
    }

    #[test]
    fn with_pack_music_off_a_music_start_is_dropped_and_sounds_play() {
        let f = cue_files(&files(&["sounds/boss.ogg"]));
        assert_eq!(
            run(&f, &cue(CueOp::Loop, CueKind::Music, "boss"), false),
            None
        );
        assert_eq!(
            run(&f, &cue(CueOp::Play, CueKind::Music, "boss"), false),
            None
        );
        assert!(matches!(
            run(&f, &cue(CueOp::Play, CueKind::Sound, "boss"), false),
            Some(Request::Sound { .. })
        ));
    }

    #[test]
    fn a_missing_name_is_dropped_logged_once_and_takes_no_start() {
        let f = cue_files(&files(&["sounds/a.wav"]));
        let mut unknown = BTreeSet::new();
        let mut starts = 0;
        for _ in 0..3 {
            let mut s = || {
                starts += 1;
                true
            };
            let mut m = || true;
            let p = Cued {
                pack_id: "p",
                generation: 0,
                files: &f,
                muted: false,
                take_sound: &mut s,
                take_music: &mut m,
            };
            assert_eq!(
                play(
                    p,
                    &cue(CueOp::Play, CueKind::Sound, "b"),
                    true,
                    &mut unknown
                ),
                None
            );
        }
        assert_eq!(starts, 0);
        assert_eq!(unknown.len(), 1, "one entry for the pack and name");
    }

    /// A flood of names a pack lacks keeps (and logs) at most
    /// [`MAX_UNKNOWN`] of them for that pack; another pack's still count.
    #[test]
    fn missing_names_are_kept_up_to_a_cap_a_pack() {
        let f = cue_files(&files(&["sounds/a.wav"]));
        let mut unknown = BTreeSet::new();
        let mut miss = |pack: &str, name: String| {
            let (mut s, mut m) = (|| true, || true);
            let p = Cued {
                pack_id: pack,
                generation: 0,
                files: &f,
                muted: false,
                take_sound: &mut s,
                take_music: &mut m,
            };
            play(
                p,
                &cue(CueOp::Play, CueKind::Sound, &name),
                true,
                &mut unknown,
            );
        };
        for i in 0..MAX_UNKNOWN + 10 {
            miss("p", format!("n{i}"));
        }
        miss("q", "n0".into());
        let kept = |pack: &str| unknown.iter().filter(|(p, _)| p == pack).count();
        assert_eq!(kept("p"), MAX_UNKNOWN);
        assert_eq!(kept("q"), 1);
    }

    #[test]
    fn a_muted_pack_starts_nothing_but_may_stop() {
        let f = cue_files(&files(&["sounds/a.wav"]));
        let (mut s, mut m) = (|| true, || true);
        let mut muted = |c: &Cue| {
            let p = Cued {
                pack_id: "p",
                generation: 0,
                files: &f,
                muted: true,
                take_sound: &mut s,
                take_music: &mut m,
            };
            play(p, c, true, &mut BTreeSet::new())
        };
        assert_eq!(muted(&cue(CueOp::Play, CueKind::Sound, "a")), None);
        assert_eq!(muted(&cue(CueOp::Loop, CueKind::Music, "a")), None);
        assert!(muted(&cue(CueOp::Stop, CueKind::Sound, "a")).is_some());
        assert!(muted(&cue(CueOp::Stop, CueKind::Music, "")).is_some());
    }

    #[test]
    fn the_limits_drop_sounds_past_eight_and_music_changes_past_two_a_second() {
        let f = cue_files(&files(&["sounds/a.wav"]));
        let (mut sounds, mut music) = ((0, 0), (0, 0));
        let mut count = |c: &Cue, now: u64| {
            let mut s = || per_second(&mut sounds, now, 8);
            let mut m = || per_second(&mut music, now, 2);
            let p = Cued {
                pack_id: "p",
                generation: 0,
                files: &f,
                muted: false,
                take_sound: &mut s,
                take_music: &mut m,
            };
            play(p, c, true, &mut BTreeSet::new()).is_some()
        };
        let sound = cue(CueOp::Play, CueKind::Sound, "a");
        let started = (0..9).filter(|_| count(&sound, 1000)).count();
        assert_eq!(started, 8);
        assert!(count(&sound, 2000), "a new second");
        // stops count as music changes, as oss.music counts them
        let changes = [
            cue(CueOp::Loop, CueKind::Music, "a"),
            cue(CueOp::Stop, CueKind::Music, ""),
            cue(CueOp::Play, CueKind::Music, "a"),
        ];
        let made: Vec<bool> = changes.iter().map(|c| count(c, 3000)).collect();
        assert_eq!(made, [true, true, false]);
        // a sound stop takes nothing
        assert!(count(&cue(CueOp::Stop, CueKind::Sound, "a"), 1000));
    }
}
