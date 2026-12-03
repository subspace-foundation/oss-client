//! The render smoke: the client run as a program, in a window, with
//! `--screenshot`, and the frame it saves checked for being a picture.
//!
//! Two runs: `--sandbox` on the built-in map, and `--replay` of the recorded
//! regression case in `../oss-session/tests/replays/`. Each must leave by
//! itself, with success, within the time limit, and save a PNG that is a
//! frame of the game rather than an empty one.
//!
//! These tests need a display and a GPU, or a software driver, so they are
//! `#[ignore]`d and CI runs them on Linux under a virtual X server with Mesa's
//! software Vulkan and GL drivers:
//!
//! ```text
//! xvfb-run -a cargo test -p oss-client --test render_smoke -- --ignored
//! ```
//!
//! On a desktop they run as they are, with a window opening for a few seconds.
//! They need the window to be shown: a process that has no access to the
//! screen (a background job on macOS, for one) gets a window that is never
//! asked to redraw, so it never takes the screenshot and the run times out.
//!
//! **The check is structural, not a comparison with a stored image.** The
//! screenshot is taken by wall-clock time, so which simulation tick it shows
//! depends on how fast the machine is, and a software rasteriser is not
//! promised to produce the same bytes from one Mesa release to the next. A
//! stored "gold" image would fail for those reasons rather than for a fault in
//! the client. What is checked is what a broken frame gets wrong: the file
//! decodes, it is the size of a window, and it is not one colour (a frame that
//! drew nothing) but holds the many colours of tiles, ships, text and the HUD.
//! The replay's content is compared exactly, without rendering, by
//! `oss-session`'s `replay_regression` test.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long a run may take before it counts as hung. Generous, because a
/// software renderer on a shared CI machine is slow to start.
const LIMIT: Duration = Duration::from_secs(120);

/// The fewest different colours a frame of the game is expected to hold. The
/// built-in arena's tiles, the ship, the HUD and its text use far more than
/// this; a frame that drew only a clear colour, or a blank texture, has one or
/// two.
const MIN_COLOURS: usize = 16;

/// A folder of the run's own: every place the client keeps its files points
/// here, so the run neither reads nor writes the machine's settings.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "oss-client-render-smoke-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch folder");
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs the client with `args` and `--screenshot`, and returns the saved frame
/// as (width, height, RGBA pixels).
fn screenshot(name: &str, args: &[&str]) -> (u32, u32, Vec<u8>) {
    screenshot_with(name, args, &[]).0
}

/// [`screenshot`] with extra environment, also returning the client's log.
fn screenshot_with(
    name: &str,
    args: &[&str],
    env: &[(&str, &str)],
) -> ((u32, u32, Vec<u8>), String) {
    let scratch = Scratch::new(name);
    let shot = scratch.0.join("frame.png");
    let mut child = Command::new(env!("CARGO_BIN_EXE_oss-client"))
        .args(args)
        .args(["--mute", "--screenshot-at", "3", "--screenshot"])
        .arg(&shot)
        .env("APPDATA", &scratch.0)
        .env("LOCALAPPDATA", &scratch.0)
        .env("HOME", &scratch.0)
        .env("XDG_CONFIG_HOME", &scratch.0)
        .env("XDG_CACHE_HOME", &scratch.0)
        .env("XDG_DATA_HOME", &scratch.0)
        .env("RUST_LOG", "info")
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start oss-client");

    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("wait for oss-client") {
            break status;
        }
        if started.elapsed() > LIMIT {
            let _ = child.kill();
            let out = child.wait_with_output().expect("collect output");
            panic!(
                "{name}: still running after {LIMIT:?}\n{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let out = child.wait_with_output().expect("collect output");
    let log = String::from_utf8_lossy(&out.stderr);
    // The adapter it chose, so a CI log says which driver drew the frame.
    if let Some(gpu) = log.lines().find(|l| l.contains("GPU:")) {
        eprintln!("{name}: {gpu}");
    }
    assert!(status.success(), "{name}: exited with {status}\n{log}");
    assert!(shot.exists(), "{name}: left without saving a frame\n{log}");
    (decode(&shot), log.into_owned())
}

fn decode(path: &Path) -> (u32, u32, Vec<u8>) {
    let file = std::fs::File::open(path).expect("open the frame");
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().expect("the frame is a PNG");
    let mut buf = vec![0; reader.output_buffer_size().expect("a frame of sane size")];
    let info = reader.next_frame(&mut buf).expect("the frame decodes");
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        other => panic!("the frame is {other:?}, not RGB or RGBA"),
    };
    (info.width, info.height, rgba)
}

/// Asserts that a frame looks like a frame of the game: window-sized, and
/// holding many colours rather than one.
fn assert_drawn(name: &str, (width, height, rgba): (u32, u32, Vec<u8>)) {
    assert!(
        width >= 320 && height >= 240,
        "{name}: a {width}x{height} frame is not a window"
    );
    assert_eq!(rgba.len(), width as usize * height as usize * 4);
    let colours: std::collections::HashSet<[u8; 3]> = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&[r, g, b, _]| [r, g, b])
        .collect();
    eprintln!("{name}: {width}x{height}, {} colours", colours.len());
    assert!(
        colours.len() >= MIN_COLOURS,
        "{name}: only {} colours in the frame; nothing was drawn",
        colours.len()
    );
}

#[test]
#[ignore = "needs a display and a GPU or software driver; CI runs it under xvfb"]
fn the_sandbox_draws_a_frame() {
    let frame = screenshot("sandbox", &["--sandbox"]);
    assert_drawn("sandbox", frame);
}

/// Vsync can change while the game runs (#7): with `OSS_GFX_VSYNC_FLIP` the
/// renderer turns it on and off every frame, reconfiguring the surface each
/// time, and frames keep being drawn. A surface that offers only `Fifo` (some
/// software drivers) has nothing to switch to, which the log then shows.
#[test]
#[ignore = "needs a display and a GPU or software driver; CI runs it under xvfb"]
fn vsync_switches_while_running() {
    let (frame, log) =
        screenshot_with("vsync-flip", &["--sandbox"], &[("OSS_GFX_VSYNC_FLIP", "1")]);
    assert_drawn("vsync-flip", frame);
    let switches = log
        .lines()
        .filter(|l| l.contains("present mode ") && l.contains(" -> "))
        .count();
    let modes = log
        .lines()
        .find(|l| l.contains("surface format"))
        .unwrap_or_default();
    eprintln!("vsync-flip: {switches} present-mode switches; {modes}");
    if modes.contains("Mailbox") || modes.contains("Immediate") {
        assert!(
            switches >= 2,
            "vsync-flip: the present mode never changed\n{log}"
        );
    }
}

#[test]
#[ignore = "needs a display and a GPU or software driver; CI runs it under xvfb"]
fn a_replay_plays_and_draws_a_frame() {
    let case =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../oss-session/tests/replays/two-bots.ossr");
    assert!(case.exists(), "the regression case {case:?} is missing");
    let case = case.to_str().expect("a UTF-8 path");
    let frame = screenshot("replay", &["--replay", case]);
    assert_drawn("replay", frame);
}

#[test]
fn a_one_colour_frame_is_refused() {
    let blank = (640, 480, [0u8, 0, 0, 255].repeat(640 * 480));
    let refused = std::panic::catch_unwind(|| assert_drawn("blank", blank));
    assert!(refused.is_err(), "an empty frame passed the check");
}
