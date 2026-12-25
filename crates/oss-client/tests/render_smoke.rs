//! The render smoke: the client run as a program, in a window, with
//! `--screenshot`, and the frame it saves checked for being a picture.
//!
//! Three runs: `--sandbox` on the built-in map, `--replay` of the recorded
//! regression case in `../oss-session/tests/replays/`, and the start-up screen
//! (the lobby) with no zone directory asked. Each must leave by
//! itself, with success, within the time limit, and save a PNG that is a
//! frame of the game rather than an empty one. Two more find a large ship's
//! frame, and a pack's item rows, where they must be on the screen.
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

/// The start-up screen, the lobby, draws with no arguments: its fonts are
/// rasterised, its cover and panel textures painted, and the frame holds them.
/// The settings turn the zone directory off, so the run asks no server and the
/// lobby shows its empty state.
#[test]
#[ignore = "needs a display and a GPU or software driver; CI runs it under xvfb"]
fn the_lobby_draws_a_frame() {
    let scratch = Scratch::new("lobby-settings");
    let settings = scratch.0.join("settings.ini");
    std::fs::write(&settings, "[directory]\nservers = none\n").expect("write the settings");
    let settings = settings.to_str().expect("a UTF-8 path");
    let frame = screenshot("lobby", &["--config", settings, "--no-music"]);
    assert_drawn("lobby", frame);
}

/// A ship whose frames are larger than the stock 36 by 36 is drawn centred on
/// the ship (#17): an LVZ replaces ship 1 with a 96 by 96 sheet of one colour,
/// and that colour's patch on the screen is centred where the camera is, on
/// the player's own ship. Drawn from a 36 by 36 frame's corner, as before, it
/// sat 30 game pixels down and to the right.
#[test]
#[ignore = "needs a display and a GPU or software driver; CI runs it under xvfb"]
fn a_large_ship_is_centred_on_the_screen() {
    let scratch = Scratch::new("large-ship-lvz");
    let lvz = scratch.0.join("large-ship.lvz");
    let bytes = oss_formats::Lvz {
        sections: vec![oss_formats::Section::new(
            b"ship1.bmp",
            0,
            &one_colour_bmp(960, 384, SHIP_COLOUR),
        )],
    }
    .to_bytes();
    std::fs::write(&lvz, bytes).expect("write the LVZ");
    let lvz = lvz.to_str().expect("a UTF-8 path");
    let ((width, height, rgba), log) = screenshot_with(
        "large-ship",
        &["--sandbox", "--ship", "1", "--lvz", lvz],
        &[],
    );
    assert!(
        log.contains("replaces the standard ship1"),
        "the LVZ's ship1 was not taken\n{log}"
    );
    let centre = (width / 2, height / 2);
    let [x0, y0, x1, y1] = patch_near(width, height, &rgba, centre)
        .unwrap_or_else(|| panic!("no ship of the LVZ's colour on the screen\n{log}"));
    let (w, h) = (x1 - x0 + 1, y1 - y0 + 1);
    eprintln!("large-ship: {width}x{height}, ship at {x0},{y0} {w}x{h}");
    // The sheet's frames are square; one game pixel is `scale` screen pixels.
    assert!(w == h && w % 96 == 0, "drawn {w}x{h}, not a 96x96 frame");
    let scale = w / 96;
    let (cx, cy) = ((x0 + x1).div_ceil(2), (y0 + y1).div_ceil(2));
    let off = (cx.abs_diff(centre.0), cy.abs_diff(centre.1));
    assert!(
        off.0 <= 2 * scale && off.1 <= 2 * scale,
        "the ship's centre ({cx}, {cy}) is {off:?} from the screen's ({}, {})",
        centre.0,
        centre.1
    );
}

/// Item rows (lua-client-api 0.20.0), at the smallest window and a large one,
/// with the item column where the client puts it and moved by the player (a
/// pin in the settings file): a pack draws two rows with a one-colour icon,
/// counts 3 and 12, and prints the rects `ui.item_row` returned. Each row
/// must be where the column ends, one under the other; in it, the client's
/// own art: its empty-slot marker at the left, and the count tab where it
/// puts its own items' counts, the frame for the count (10 for 10 or more);
/// and the pack's icon in the rest.
#[test]
#[ignore = "needs a display and a GPU or software driver; CI runs it under xvfb"]
fn item_rows_continue_the_item_column_at_both_window_sizes() {
    let marker = client_graphic("Icons").crop(152, 120, 4, 24);
    let door = client_graphic("icondoor");
    // The count tab: an 11 by 13 frame of `icondoor` for the count, drawn 23
    // right and 5 down of the row's corner (`ITEM_COUNT_AT` in game/hud.rs).
    let tab = |n: u32| {
        let cols = door.width / 11;
        door.crop((n % cols) * 11, (n / cols) * 13, 11, 13)
    };
    for (w, h) in [(640u32, 480u32), (1440, 900)] {
        for moved in [false, true] {
            let name = format!("item-rows-{w}x{h}{}", if moved { "-moved" } else { "" });
            let scratch = Scratch::new(&format!("{name}-pack"));
            let pack = scratch.0.join("rows");
            rows_pack(&pack);
            let config = scratch.0.join("settings.ini");
            std::fs::write(&config, "[hud]\npin.items = at=tl,300,40\n").expect("settings");
            let size = format!("{w}x{h}");
            let mut args = vec![
                "--sandbox",
                "--ship",
                "1",
                "--scale",
                "1",
                "--window",
                &size,
                "--pack",
                pack.to_str().expect("a UTF-8 path"),
            ];
            if moved {
                args.extend(["--config", config.to_str().expect("a UTF-8 path")]);
            }
            let ((width, height, rgba), log) = screenshot_with(&name, &args, &[]);
            assert_eq!((width, height), (w, h), "{name}: the window's size\n{log}");
            let line = log
                .lines()
                .rev()
                .find_map(|l| l.split_once("[test.item-rows] rows ").map(|(_, r)| r))
                .unwrap_or_else(|| panic!("{name}: the pack printed no rows\n{log}"));
            // Where the column ends. As the client lays it out (`icons_top`
            // in game/hud.rs): seven items of 25 from its top, 26 wide, at
            // the left edge; pinned, its top left corner at (300, 40).
            let top = (h as f32 * 0.57 + 1.0 - 100.0).floor() as u32 - 20;
            let first = if moved {
                (300, 40 + 7 * 25)
            } else {
                (0, top + 7 * 25)
            };
            let rows: Vec<&str> = line.split(' ').collect();
            assert_eq!(rows.len(), 2, "{name}: {line}");
            for (k, row) in rows.iter().enumerate() {
                let (x, y) = (first.0, first.1 + 25 * k as u32);
                assert_eq!(*row, format!("{x},{y},26,25"), "{name}: row {k} returned");
                // The icon, 22 by 24, fills the area right of the marker.
                let [x0, y0, x1, y1] = patch_near(width, height, &rgba, (x + 15, y + 12))
                    .unwrap_or_else(|| panic!("{name}: no icon on the screen\n{log}"));
                assert_eq!(
                    [x0, y0, x1, y1],
                    [x + 4, y, x + 25, y + 23],
                    "{name}: row {k}'s icon"
                );
                let what = format!("{name}: row {k}'s");
                assert_art(&what, "marker", (width, &rgba), &marker, (x, y));
                let count = [3, 12][k];
                assert_art(
                    &what,
                    "count tab",
                    (width, &rgba),
                    &tab(count.min(10)),
                    (x + 23, y + 5),
                );
            }
        }
    }
}

/// The art the item rows' screenshots are checked against has opaque pixels
/// to check, without a GPU: the empty-slot marker and both count tabs.
#[test]
fn the_item_rows_art_has_pixels_to_check() {
    let opaque = |img: &oss_assets::Image| img.rgba.chunks(4).filter(|p| p[3] != 0).count();
    assert!(opaque(&client_graphic("Icons").crop(152, 120, 4, 24)) >= 12);
    let door = client_graphic("icondoor");
    let cols = door.width / 11;
    for n in [3u32, 10] {
        let tab = door.crop((n % cols) * 11, (n / cols) * 13, 11, 13);
        assert!(opaque(&tab) >= 12, "tab {n}: {}", opaque(&tab));
    }
}

/// One of the client's own graphics, as the sandbox draws it: from the
/// bundled classic set, black transparent.
fn client_graphic(name: &str) -> oss_assets::Image {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/classic/graphics")
        .join(format!("{name}.bm2"));
    let mut img = oss_assets::image::decode_image(&std::fs::read(&path).expect("the graphic"))
        .expect("decodes");
    img.key_black_transparent();
    img
}

/// Every opaque pixel of `art` is on the screen (`width` wide, `rgba`) with
/// its top left corner at `at`, to within a few levels of each colour; and
/// there are enough of them for that to say something.
fn assert_art(
    what: &str,
    part: &str,
    (width, rgba): (u32, &[u8]),
    art: &oss_assets::Image,
    at: (u32, u32),
) {
    let mut checked = 0;
    for ay in 0..art.height {
        for ax in 0..art.width {
            let a = ((ay * art.width + ax) * 4) as usize;
            if art.rgba[a + 3] == 0 {
                continue;
            }
            let i = (((at.1 + ay) * width + at.0 + ax) * 4) as usize;
            let (want, got) = (&art.rgba[a..a + 3], &rgba[i..i + 3]);
            assert!(
                want.iter().zip(got).all(|(w, g)| w.abs_diff(*g) <= 8),
                "{what} {part}: pixel ({ax}, {ay}) at ({}, {}) is {got:?}, not {want:?}",
                at.0 + ax,
                at.1 + ay
            );
            checked += 1;
        }
    }
    assert!(checked >= 12, "{what} {part}: only {checked} opaque pixels");
}

/// The item rows' pack loads as `--pack` loads it, so a run that prints no
/// rows is about the drawing, not a pack the client refused (which it says
/// only in its chat).
#[test]
fn the_item_rows_pack_loads() {
    let scratch = Scratch::new("item-rows-pack-loads");
    let pack = scratch.0.join("rows");
    rows_pack(&pack);
    let loaded = oss_session::pack::load_local(&pack).expect("the pack loads");
    assert_eq!(loaded.manifest.pack_id, "test.item-rows");
}

/// A pack, written to `dir`, whose HUD draws two item rows with a 22 by 24
/// icon of [`SHIP_COLOUR`], counts 3 and 12, and prints the rects they returned when they
/// change: `rows x,y,w,h x,y,w,h`, or `nil` for a row not drawn.
fn rows_pack(dir: &Path) {
    use oss_session::pack::{hex, sha256};
    let script = b"local last\n\
function on_draw_hud(ui)\n\
  local out = {}\n\
  for k = 1, 2 do\n\
    local x, y, w, h = ui.item_row('assets/icon.png', { count = k == 1 and 3 or 12 })\n\
    out[k] = x and (x .. ',' .. y .. ',' .. w .. ',' .. h) or 'nil'\n\
  end\n\
  local line = table.concat(out, ' ')\n\
  if line ~= last then print('rows ' .. line) last = line end\n\
end\n";
    let mut icon = Vec::new();
    {
        let mut e = png::Encoder::new(&mut icon, 22, 24);
        e.set_color(png::ColorType::Rgba);
        let mut w = e.write_header().expect("PNG header");
        let [r, g, b] = SHIP_COLOUR;
        w.write_image_data(&[r, g, b, 255].repeat(22 * 24))
            .expect("PNG data");
    }
    std::fs::create_dir_all(dir.join("scripts")).expect("pack folder");
    std::fs::create_dir_all(dir.join("assets")).expect("pack folder");
    std::fs::write(dir.join("scripts/main.lua"), script).expect("script");
    std::fs::write(dir.join("assets/icon.png"), &icon).expect("icon");
    let manifest = format!(
        "pack_id = \"test.item-rows\"\nversion = \"1.0.0\"\napi_version = 2\n\
         name = \"Item rows\"\ndescription = \"Two item rows.\"\n\
         authors = [\"Open SubSpace contributors\"]\nlicense = \"GPL-2.0-or-later\"\n\n[files]\n\
         \"assets/icon.png\" = \"{}\"\n\"scripts/main.lua\" = \"{}\"\n",
        hex(&sha256(&icon)),
        hex(&sha256(script)),
    );
    std::fs::write(dir.join("manifest.toml"), manifest).expect("manifest");
}

/// The ship colour of [`a_large_ship_is_centred_on_the_screen`]: one nothing
/// in the built-in arena uses. Also the icon of the item rows' pack.
const SHIP_COLOUR: [u8; 3] = [255, 0, 255];

/// A 24-bit BMP of `width` by `height` pixels of one colour.
fn one_colour_bmp(width: u32, height: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
    let row = (width * 3).div_ceil(4) * 4;
    let mut v = Vec::new();
    v.extend_from_slice(b"BM");
    v.extend_from_slice(&(54 + row * height).to_le_bytes());
    v.extend_from_slice(&[0; 4]);
    v.extend_from_slice(&54u32.to_le_bytes());
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&(width as i32).to_le_bytes());
    v.extend_from_slice(&(height as i32).to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&24u16.to_le_bytes());
    v.extend_from_slice(&[0; 24]);
    for _ in 0..height {
        for _ in 0..width {
            v.extend_from_slice(&[b, g, r]);
        }
        v.resize(v.len() + (row - width * 3) as usize, 0);
    }
    v
}

/// The bounding box (x0, y0, x1, y1, inclusive) of the patch of
/// [`SHIP_COLOUR`] nearest `centre`: the pixels of that colour joined to the
/// nearest one. Other ships of the same kind elsewhere on the screen are left
/// out.
fn patch_near(width: u32, height: u32, rgba: &[u8], centre: (u32, u32)) -> Option<[u32; 4]> {
    let is_ship = |x: u32, y: u32| {
        let i = (y as usize * width as usize + x as usize) * 4;
        let [r, g, b] = SHIP_COLOUR;
        rgba[i].abs_diff(r) < 24 && rgba[i + 1].abs_diff(g) < 24 && rgba[i + 2].abs_diff(b) < 24
    };
    let start = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .filter(|&(x, y)| is_ship(x, y))
        .min_by_key(|&(x, y)| {
            let (dx, dy) = (x.abs_diff(centre.0) as u64, y.abs_diff(centre.1) as u64);
            dx * dx + dy * dy
        })?;
    let mut seen = vec![false; width as usize * height as usize];
    let mut todo = vec![start];
    let mut bbox = [start.0, start.1, start.0, start.1];
    seen[(start.1 * width + start.0) as usize] = true;
    while let Some((x, y)) = todo.pop() {
        bbox = [
            bbox[0].min(x),
            bbox[1].min(y),
            bbox[2].max(x),
            bbox[3].max(y),
        ];
        let near = [
            (x.wrapping_sub(1), y),
            (x + 1, y),
            (x, y.wrapping_sub(1)),
            (x, y + 1),
        ];
        for (nx, ny) in near {
            if nx < width && ny < height {
                let k = (ny * width + nx) as usize;
                if !seen[k] && is_ship(nx, ny) {
                    seen[k] = true;
                    todo.push((nx, ny));
                }
            }
        }
    }
    Some(bbox)
}

#[test]
fn a_patch_is_found_by_colour_nearest_the_centre() {
    let (w, h) = (40u32, 20u32);
    let mut rgba = [0u8, 0, 0, 255].repeat((w * h) as usize);
    let mut paint = |x0: u32, y0: u32, x1: u32, y1: u32| {
        for y in y0..=y1 {
            for x in x0..=x1 {
                let i = ((y * w + x) * 4) as usize;
                rgba[i..i + 3].copy_from_slice(&SHIP_COLOUR);
            }
        }
    };
    paint(1, 1, 3, 3);
    paint(15, 6, 24, 13);
    assert_eq!(patch_near(w, h, &rgba, (20, 10)), Some([15, 6, 24, 13]));
    assert_eq!(
        patch_near(w, h, &[0, 0, 0, 255].repeat(800), (20, 10)),
        None
    );
}

#[test]
fn a_one_colour_frame_is_refused() {
    let blank = (640, 480, [0u8, 0, 0, 255].repeat(640 * 480));
    let refused = std::panic::catch_unwind(|| assert_drawn("blank", blank));
    assert!(refused.is_err(), "an empty frame passed the check");
}
