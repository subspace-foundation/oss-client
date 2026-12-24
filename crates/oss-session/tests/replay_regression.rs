//! The replay regression gate.
//!
//! Every `tests/replays/<case>.ossr` is played back through a headless
//! [`Session::playback`] and turned into a plain-text transcript: each event the
//! session raised, with the time it was raised and what the player it concerns
//! looked like at that moment, then the roster at the end. The transcript must equal
//! `tests/replays/<case>.expected` line for line. A change to the session layer
//! that makes an old recording play differently fails here, with the first line
//! that differs.
//!
//! When a change is *meant* to alter what a recording produces, rewrite the
//! expected files and review the difference like any other change:
//!
//! ```text
//! OSS_BLESS_REPLAYS=1 cargo test -p oss-session --test replay_regression
//! git diff crates/oss-session/tests/replays/
//! ```
//!
//! How to add a case, and how the bundled one was made, is in
//! `docs/replay-regression.md`. [`record_case`] (ignored by default) records a new
//! one against a local `oss-server`.
//!
//! **Tolerance: none.** Playback has no clock, no network and no randomness of its
//! own: the same bytes always produce the same events in the same order, on every
//! platform. So the comparison is exact, and any difference is a real one.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use oss_session::replay::{Player as ReplayPlayer, Recorder};
use oss_session::udp::UdpDriver;
use oss_session::{OwnPosition, SPECTATOR, Session, SessionConfig, SessionEvent, State, chat_type};

/// Where the cases live, relative to this crate.
const CASES: &str = "tests/replays";

/// Playback steps through the recording this many milliseconds at a time, as the
/// client's own replay screen does about once a frame. The step decides only which
/// records are handed over together, never what they produce.
const STEP_MS: u32 = 20;

/// The transcript of one recording.
fn transcript(bytes: &[u8]) -> Result<String, String> {
    let mut player = ReplayPlayer::from_bytes(bytes)?;
    if player.replay.truncated {
        return Err("the recording is cut short; a regression case must be whole".into());
    }
    let mut session = Session::playback(SessionConfig::default(), 0);
    let mut out = String::new();
    let end = player.duration_ms();
    let mut t = 0u32;
    loop {
        let due = player.due(t).to_vec();
        for r in &due {
            session.feed(u64::from(r.time_ms), r);
            while let Some(ev) = session.poll_event() {
                match &ev {
                    SessionEvent::MapNeeded { name, .. } => {
                        let data = player
                            .file(name)
                            .ok_or_else(|| format!("the recording has no map {name}"))?
                            .to_vec();
                        if !session.use_cached_map(&data) {
                            return Err(format!("the recording's {name} does not match"));
                        }
                    }
                    SessionEvent::FilesListed(files) => {
                        for f in files.clone() {
                            if let Some(d) = player.file(&f.name).map(<[u8]>::to_vec) {
                                session.use_cached_file(&f.name, &d);
                            }
                        }
                    }
                    _ => {}
                }
                let _ = writeln!(out, "{:>7} {}", r.time_ms, line(&session, &ev));
            }
        }
        if player.finished() || t >= end {
            break;
        }
        t = t.saturating_add(STEP_MS).min(end);
    }
    let _ = writeln!(out, "--- roster at the end");
    let mut pids: Vec<i16> = session.players().map(|p| p.pid).collect();
    pids.sort_unstable();
    for pid in pids {
        let _ = writeln!(out, "{}", player_line(&session, pid));
    }
    Ok(out)
}

/// One event, without the bulk of a file's bytes.
fn line(session: &Session, ev: &SessionEvent) -> String {
    match ev {
        SessionEvent::PlayerMoved { pid, .. } => format!("moved {}", player_line(session, *pid)),
        SessionEvent::MapReady { name, data, .. } => {
            format!("MapReady {name:?} {} bytes", data.len())
        }
        SessionEvent::FileReady { name, data, .. } => {
            format!("FileReady {name:?} {} bytes", data.len())
        }
        SessionEvent::Settings(_) => "Settings".into(),
        other => {
            let s = format!("{other:?}");
            // Long enough for a full `ExtGranted` grant; maps and other
            // bulk stay a length.
            if s.len() > 600 {
                let kind = s.split(['(', ' ', '{']).next().unwrap_or("");
                format!("{kind} ({} characters of detail)", s.len())
            } else {
                s
            }
        }
    }
}

fn player_line(session: &Session, pid: i16) -> String {
    let Some(p) = session.player(pid) else {
        return format!("pid {pid} (unknown)");
    };
    let pos = p.position.map_or("-".to_owned(), |q| {
        format!("{},{} r{} b{}", q.x, q.y, q.rotation, q.bounty)
    });
    format!(
        "pid {} {:?} ship {} freq {} kp {} fp {} w{}/l{} at {pos}",
        p.pid, p.name, p.ship, p.freq, p.kill_points, p.flag_points, p.wins, p.losses
    )
}

fn cases() -> Vec<PathBuf> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join(CASES);
    let mut found: Vec<PathBuf> = std::fs::read_dir(&dir)
        .map(|d| {
            d.flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "ossr"))
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
}

/// Where two transcripts first part, as a message a reader can act on.
fn first_difference(expected: &str, got: &str) -> Option<String> {
    let (e, g): (Vec<&str>, Vec<&str>) = (expected.lines().collect(), got.lines().collect());
    let n = e.iter().zip(&g).take_while(|(a, b)| a == b).count();
    if n == e.len() && n == g.len() {
        return None;
    }
    Some(format!(
        "line {}: expected {:?}, got {:?} ({} lines expected, {} played)",
        n + 1,
        e.get(n).copied().unwrap_or("<end>"),
        g.get(n).copied().unwrap_or("<end>"),
        e.len(),
        g.len()
    ))
}

#[test]
fn every_recording_plays_as_it_did() {
    let bless = std::env::var_os("OSS_BLESS_REPLAYS").is_some();
    let cases = cases();
    assert!(
        !cases.is_empty(),
        "no .ossr in {CASES}: the gate would pass on nothing"
    );
    let mut failures = Vec::new();
    for case in &cases {
        let bytes = std::fs::read(case).unwrap();
        let got = transcript(&bytes).unwrap_or_else(|e| panic!("{}: {e}", case.display()));
        let expected_path = case.with_extension("expected");
        if bless {
            std::fs::write(&expected_path, &got).unwrap();
            continue;
        }
        let expected = std::fs::read_to_string(&expected_path).unwrap_or_else(|e| {
            panic!(
                "{}: {e} (run with OSS_BLESS_REPLAYS=1 to write it)",
                expected_path.display()
            )
        });
        // Checked out on Windows, the expected file may have CRLF line ends.
        let expected = expected.replace("\r\n", "\n");
        if let Some(diff) = first_difference(&expected, &got) {
            failures.push(format!("{}: {diff}", case.display()));
        }
    }
    assert!(
        failures.is_empty(),
        "playback diverged from the expected transcript:\n{}\n\
         If the change is intended, rewrite the transcripts with \
         OSS_BLESS_REPLAYS=1 and review the diff.",
        failures.join("\n")
    );
}

/// The gate is only worth having if it notices a change: one altered byte in a
/// recorded chat line must show up in the transcript.
#[test]
fn a_changed_recording_is_caught() {
    let case = cases().into_iter().next().expect("a case");
    let bytes = std::fs::read(&case).unwrap();
    let want = transcript(&bytes).unwrap();
    let marker = b"BotAlpha reporting";
    let at = bytes
        .windows(marker.len())
        .position(|w| w == marker)
        .expect("the case's recorded chat line");
    let mut changed = bytes.clone();
    changed[at] ^= 0x20;
    let got = transcript(&changed).unwrap();
    assert!(first_difference(&want, &got).is_some());
}

// ---------------------------------------------------------------------------
// Recording a case
// ---------------------------------------------------------------------------

/// The line the recorder says in public, so a case always holds a chat it sent
/// as well as the bots' (one of which [`a_changed_recording_is_caught`] alters).
const CHAT_TEXT: &str = "regression case chat line";

/// The zone password every client in a recorded case logs in with. The bundled
/// zone generates one of its own unless it is given one; this one is made up, and
/// a recording carries a marker in place of the password anyway.
const LOGIN_PASSWORD: &str = "replay-case-only";

/// Records `tests/replays/<OSS_REPLAY_CASE or two-bots>.ossr`: a local
/// `oss-server` running its bundled zone, two `oss-bot` clients flying and
/// chatting, and a spectating recorder that says one line. Then run the gate with
/// `OSS_BLESS_REPLAYS=1` to write its transcript.
///
/// Needs `OSS_SERVER_BIN` (an `oss-server` binary) and `OSS_BOT_BIN` (this
/// workspace's `oss-bot`, by default `target/debug/oss-bot`).
#[test]
#[ignore = "records a new case against a local oss-server; see docs/replay-regression.md"]
fn record_case() {
    let server_bin = PathBuf::from(std::env::var_os("OSS_SERVER_BIN").expect("OSS_SERVER_BIN"));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bot_bin = std::env::var_os("OSS_BOT_BIN")
        .map_or_else(|| root.join("target/debug/oss-bot"), PathBuf::from);
    let secs: u64 = std::env::var("OSS_REPLAY_SECS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8);
    let name = std::env::var("OSS_REPLAY_CASE").unwrap_or_else(|_| "two-bots".into());
    let out = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(CASES)
        .join(format!("{name}.ossr"));
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();

    let zone_dir = std::env::temp_dir().join(format!("oss-replay-case-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&zone_dir);
    let zone = LocalZone::start(&server_bin, &zone_dir).unwrap();

    let arena = "regress";
    let mut bots: Vec<Child> = [("BotAlpha", "1"), ("BotBravo", "2")]
        .iter()
        .map(|&(bot, ship)| {
            Command::new(&bot_bin)
                .args(["--server", &zone.addr, "--name", bot, "--arena", arena])
                .args(["--ship", ship])
                .args(["--password", LOGIN_PASSWORD])
                .args(["--fly", "--chat", &format!("{bot} reporting")])
                .args(["--duration", &(secs + 4).to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap_or_else(|e| panic!("{}: {e}", bot_bin.display()))
        })
        .collect();

    let mut driver = UdpDriver::connect(&zone.addr).unwrap();
    let cfg = SessionConfig {
        name: "Recorder".into(),
        arena: Some(arena.into()),
        ship: SPECTATOR,
        machine_id: 0x0B07_1001,
        password: LOGIN_PASSWORD.into(),
        ..Default::default()
    };
    let start = driver.now_ms();
    let mut session = Session::new(cfg, start, 0x5EED);
    let rec = Recorder::create(
        &out,
        start,
        &[
            ("zone", "local test zone"),
            ("player", "Recorder"),
            ("arena", arena),
            ("client", "replay_regression"),
        ],
    )
    .unwrap();
    session.record_to(rec, start);

    let began = Instant::now();
    let mut said = false;
    let mut playing_at = None;
    let mut next_camera = 0u64;
    while began.elapsed() < Duration::from_secs(secs + 2) {
        driver.pump(&mut session).unwrap();
        while let Some(ev) = session.poll_event() {
            match ev {
                SessionEvent::MapNeeded { .. } => session.download_map(),
                SessionEvent::FilesListed(files) => {
                    for f in files {
                        session.download_file(&f.name);
                    }
                }
                SessionEvent::Playing => playing_at = Some(Instant::now()),
                _ => {}
            }
        }
        if let Some(at) = playing_at {
            // A spectator is sent the positions near where its camera is, so
            // the recorder's camera follows the first ship it hears of (the
            // map's centre until then), as a player watching would.
            let now = driver.now_ms();
            if now >= next_camera {
                next_camera = now + 100;
                let target = session
                    .players()
                    .filter(|p| Some(p.pid) != session.pid() && p.ship != SPECTATOR)
                    .filter_map(|p| p.position)
                    .find(|q| (q.x, q.y) != (0, 0))
                    .map_or((8192, 8192), |q| (q.x, q.y));
                let camera = OwnPosition {
                    x: target.0,
                    y: target.1,
                    ..Default::default()
                };
                session.send_position(now, &camera);
            }
            if !said && at.elapsed() > Duration::from_secs(2) {
                session.send_chat(chat_type::PUBLIC, -1, CHAT_TEXT);
                said = true;
            }
            if at.elapsed() > Duration::from_secs(secs) {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(playing_at.is_some(), "the recorder never entered the arena");
    assert!(said, "the recorder never got to say its line");
    session.disconnect();
    for _ in 0..20 {
        let _ = driver.pump(&mut session);
        if session.state() == State::Closed {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    drop(session);
    for b in &mut bots {
        let _ = b.kill();
        let _ = b.wait();
    }
    drop(zone);
    println!(
        "recorded {} ({} bytes); now run OSS_BLESS_REPLAYS=1 cargo test -p oss-session --test replay_regression",
        out.display(),
        std::fs::metadata(&out).map_or(0, |m| m.len())
    );
}

/// An `oss-server` running its own bundled zone on a free local port.
struct LocalZone {
    child: Child,
    addr: String,
    dir: PathBuf,
}

impl LocalZone {
    fn start(bin: &Path, dir: &Path) -> Result<Self, String> {
        let init = Command::new(bin)
            .arg("--init-zone")
            .arg(dir)
            .output()
            .map_err(|e| format!("{}: {e}", bin.display()))?;
        if !init.status.success() {
            return Err(String::from_utf8_lossy(&init.stderr).into_owned());
        }
        let port = free_port()?;
        let addr = format!("127.0.0.1:{port}");
        let child = Command::new(bin)
            .arg("--zone")
            .arg(dir)
            .arg("--bind")
            .arg(&addr)
            .arg("--zone-password")
            .arg(LOGIN_PASSWORD)
            .arg("--log")
            .arg("warn")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{}: {e}", bin.display()))?;
        // Give it a moment to bind before the first client knocks.
        std::thread::sleep(Duration::from_millis(500));
        Ok(Self {
            child,
            addr,
            dir: dir.to_path_buf(),
        })
    }
}

impl Drop for LocalZone {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A port where both the game port and the ping port (port + 1) are free.
fn free_port() -> Result<u16, String> {
    for _ in 0..64 {
        let s = std::net::UdpSocket::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
        let port = s.local_addr().map_err(|e| e.to_string())?.port();
        drop(s);
        if port < u16::MAX && std::net::UdpSocket::bind(("127.0.0.1", port + 1)).is_ok() {
            return Ok(port);
        }
    }
    Err("no free port pair".into())
}
