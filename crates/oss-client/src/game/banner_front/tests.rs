use winit::keyboard::KeyCode;

use super::*;
use crate::game::input::{InputState, Stroke};
use crate::game::login::{Choice, Login};

/// An invented palette: index 5 a bright red, the rest black.
fn palette() -> Palette {
    let mut p = [[0u8; 3]; 256];
    p[5] = [200, 10, 10];
    p
}

/// A settings file in a folder of its own, and the options read from it.
fn scratch(tag: &str) -> (std::path::PathBuf, Options) {
    let dir = std::env::temp_dir().join(format!(
        "oss-banner-front-{tag}-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::remove_dir_all(&dir).ok();
    std::fs::create_dir_all(&dir).unwrap();
    let settings = dir.join("settings.ini");
    std::fs::write(&settings, "[video]\nscale = 2\n").unwrap();
    let args = ["--config", settings.to_str().unwrap()];
    let o = crate::cli::options(args.iter().map(|s| s.to_string()))
        .unwrap()
        .unwrap();
    (dir, o)
}

fn key(
    front: &mut FrontBanner,
    o: &mut Options,
    held: &mut Option<Sequence>,
    code: KeyCode,
    ctrl: bool,
) -> bool {
    let stroke = match code {
        KeyCode::Space => Stroke::press(code).typing(' '),
        KeyCode::KeyL => Stroke::press(code).typing('l'),
        KeyCode::KeyB => Stroke::press(code).typing('b'),
        KeyCode::KeyC if !ctrl => Stroke::press(code).typing('c'),
        _ => Stroke::press(code),
    };
    let action = front.editor.input(&[stroke], false, ctrl);
    front.act(action, o, held)
}

/// Space paints the first cell in the starting colour, the brightest.
fn paint_and_save(front: &mut FrontBanner, o: &mut Options, held: &mut Option<Sequence>) {
    key(front, o, held, KeyCode::Space, false);
    assert!(front.editor.changed());
    key(front, o, held, KeyCode::KeyS, true);
}

fn dot(index: u8) -> crate::game::banner_seq::Frame {
    let mut f = [0u8; 96];
    f[0] = index;
    f
}

/// The start screen's F6, and the rail's Banner entry, are how the editor
/// opens there.
#[test]
fn f6_on_the_start_screen_opens_the_editor() {
    let mut login = Login::default();
    assert_eq!(
        login.input(&[Stroke::press(KeyCode::F6)], false),
        Some(Choice::Banner)
    );
    assert!(!crate::game::start_spots::Spot::Banner.hint().is_empty());
}

/// With no zone, a save writes the banner file beside the settings and
/// names it in `[profile]`, for this run and the next.
#[test]
fn a_save_keeps_the_file_and_the_settings() {
    let (dir, mut o) = scratch("save");
    let mut held = None;
    let mut front = FrontBanner::open(&palette(), &o, None);
    paint_and_save(&mut front, &mut o, &mut held);
    let file = dir.join(OWN_BANNER_FILE);
    let back = banner_profile::load(&file, &palette(), o.banner_hold).unwrap();
    assert_eq!(back.frames, vec![dot(5)]);
    assert_eq!(o.banner.as_deref(), Some(file.as_path()));
    assert_eq!(o.saved.banner.as_deref(), Some(OWN_BANNER_FILE));
    let text = std::fs::read_to_string(dir.join("settings.ini")).unwrap();
    assert!(
        text.contains(&format!("banner = {OWN_BANNER_FILE}")),
        "{text}"
    );
    assert!(
        text.contains("scale = 2"),
        "the rest of the file stays: {text}"
    );
    assert!(held.is_none());
    assert!(!front.editor.changed(), "counted as saved");
    let status = front.editor.status().unwrap();
    assert!(
        status.starts_with("Banner saved as oss-banner.png"),
        "{status}"
    );

    // Reopened, it shows the file, and Esc closes it.
    let mut front = FrontBanner::open(&palette(), &o, held.as_ref());
    assert_eq!(front.editor.sequence().frames, vec![dot(5)]);
    assert!(!front.editor.changed());
    assert!(
        key(&mut front, &mut o, &mut held, KeyCode::Escape, false),
        "Esc closes"
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// No settings folder: the banner is held for this run, and the editor
/// opens on it again.
#[test]
fn without_a_folder_it_is_held_for_this_run() {
    let (dir, mut o) = scratch("nofolder");
    o.settings_path = None;
    let mut held = None;
    let mut front = FrontBanner::open(&palette(), &o, None);
    paint_and_save(&mut front, &mut o, &mut held);
    assert_eq!(held.as_ref().map(|s| s.frames.clone()), Some(vec![dot(5)]));
    assert!(o.banner.is_none());
    assert!(!dir.join(OWN_BANNER_FILE).exists());
    assert!(
        front
            .editor
            .status()
            .unwrap()
            .contains("kept until you close the game"),
        "{:?}",
        front.editor.status()
    );
    let front = FrontBanner::open(&palette(), &o, held.as_ref());
    assert_eq!(front.editor.sequence().frames, vec![dot(5)]);
    std::fs::remove_dir_all(&dir).ok();
}

/// A file the editor didn't make is never replaced: the save is refused,
/// the old file and settings stay, and the banner is held. Reopened, the
/// editor shows it unsaved, so L warns before the file replaces it.
#[test]
fn a_failed_write_holds_the_banner() {
    let (dir, mut o) = scratch("failed");
    let theirs = dir.join(OWN_BANNER_FILE);
    let picture = [1u8; 96];
    let mut png = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png, 12, 8);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(vec![0u8; 768]);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&picture).unwrap();
    }
    std::fs::write(&theirs, &png).unwrap();
    o.banner = Some(theirs.clone());
    let run_hold = o.banner_hold;
    let before = std::fs::read_to_string(dir.join("settings.ini")).unwrap();
    let mut held = None;
    let mut front = FrontBanner::open(&palette(), &o, None);
    paint_and_save(&mut front, &mut o, &mut held);
    assert_eq!(std::fs::read(&theirs).unwrap(), png, "their file stays");
    assert_eq!(
        std::fs::read_to_string(dir.join("settings.ini")).unwrap(),
        before
    );
    assert_eq!(o.banner_hold, run_hold, "the old file's hold");
    assert!(front.editor.changed(), "not saved");
    let ours = held.clone().expect("held");
    assert_eq!(ours.frames, vec![dot(5)]);

    let mut front = FrontBanner::open(&palette(), &o, held.as_ref());
    assert_eq!(front.editor.sequence(), ours);
    assert!(front.editor.changed(), "still unsaved");
    assert!(!key(&mut front, &mut o, &mut held, KeyCode::KeyL, false));
    assert!(
        front.editor.status().unwrap().contains("L again"),
        "{:?}",
        front.editor.status()
    );
    assert_eq!(front.editor.sequence(), ours, "nothing loaded yet");
    std::fs::remove_dir_all(&dir).ok();
}

/// L loads the file back over changes once warned, and a held banner with
/// no file to load stays.
#[test]
fn l_loads_the_file() {
    let (dir, mut o) = scratch("load");
    let mut held = None;
    let mut front = FrontBanner::open(&palette(), &o, None);
    paint_and_save(&mut front, &mut o, &mut held);
    key(&mut front, &mut o, &mut held, KeyCode::KeyC, false);
    assert!(front.editor.changed(), "C clears the frame");
    key(&mut front, &mut o, &mut held, KeyCode::KeyL, false);
    key(&mut front, &mut o, &mut held, KeyCode::KeyL, false);
    assert_eq!(front.editor.sequence().frames, vec![dot(5)]);
    assert!(!front.editor.changed());
    assert!(
        front
            .editor
            .status()
            .unwrap()
            .starts_with("Banner loaded from its file"),
        "{:?}",
        front.editor.status()
    );

    o.banner = None;
    held = Some(Sequence {
        hold: o.banner_hold,
        frames: vec![dot(5)],
    });
    key(&mut front, &mut o, &mut held, KeyCode::KeyL, false);
    assert!(held.is_some());
    assert!(
        front.editor.status().unwrap().contains("stays as it is"),
        "{:?}",
        front.editor.status()
    );
    std::fs::remove_dir_all(&dir).ok();
}

/// oss-client#638: the start-up editor offers the banners of the packs in
/// the personal-packs folder beside the settings file, and still offers
/// them after L loads the banner file (which starts the editor afresh).
#[test]
fn the_start_up_editor_offers_pack_banners_after_l_too() {
    let (dir, mut o) = scratch("packs");
    crate::game::banner_editor::tests::write_folder_pack(&dir.join(oss_session::personal::FOLDER));
    let mut held = None;
    let mut front = FrontBanner::open(&palette(), &o, None);
    paint_and_save(&mut front, &mut o, &mut held);
    key(&mut front, &mut o, &mut held, KeyCode::KeyL, false);
    assert!(
        front
            .editor
            .status()
            .unwrap()
            .starts_with("Banner loaded from its file")
    );
    key(&mut front, &mut o, &mut held, KeyCode::KeyB, false);
    assert!(
        front.editor.status().unwrap().starts_with("Star from Mine"),
        "{:?}",
        front.editor.status()
    );
    assert_eq!(front.editor.sequence().frames, vec![[1; 96], [2; 96]]);
    std::fs::remove_dir_all(&dir).ok();
}

/// While it is open the editor takes every keystroke, so none reaches the
/// form under it (F5 would start the sandbox), and the pointer: a click
/// on a cell paints it.
#[test]
fn the_editor_takes_the_keys_and_the_pointer() {
    let (dir, mut o) = scratch("input");
    let mut held = None;
    let mut front = FrontBanner::open(&palette(), &o, None);
    let mut input = InputState::default();
    input.press(Stroke::press(KeyCode::F5));
    input.press(Stroke::press(KeyCode::Space).typing(' '));
    let closed = front.take_input(&mut input, None, Buttons::default(), &mut o, &mut held);
    assert!(!closed);
    assert!(input.take_strokes().is_empty(), "nothing left for the form");
    assert_eq!(
        front.editor.sequence().frames,
        vec![dot(5)],
        "Space painted"
    );

    let grid = front.editor.layout().grid;
    let cell = grid.w / 12.0;
    let at = Some((grid.x + cell * 1.5, grid.y + cell * 0.5));
    let press = Buttons {
        left_pressed: true,
        ..Buttons::default()
    };
    front.take_input(&mut input, at, press, &mut o, &mut held);
    let release = Buttons {
        left_released: true,
        ..Buttons::default()
    };
    front.take_input(&mut input, at, release, &mut o, &mut held);
    let mut both = dot(5);
    both[1] = 5;
    assert_eq!(
        front.editor.sequence().frames,
        vec![both],
        "the click painted"
    );

    // Unsaved, the first Esc warns; the second closes the editor, rather
    // than quitting from the start-up screen.
    input.press(Stroke::press(KeyCode::Escape));
    assert!(!front.take_input(&mut input, None, Buttons::default(), &mut o, &mut held));
    assert!(input.take_strokes().is_empty());
    input.press(Stroke::press(KeyCode::Escape));
    assert!(front.take_input(&mut input, None, Buttons::default(), &mut o, &mut held));
    assert!(input.take_strokes().is_empty(), "the form never sees Esc");
    std::fs::remove_dir_all(&dir).ok();
}
