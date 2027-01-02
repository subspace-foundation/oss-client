use oss_session::BANNER_BYTES;
use winit::keyboard::KeyCode;

use super::*;

/// An invented palette: index 1 white, 2 near black, 3 team yellow, 4 a dull
/// green, the rest greys.
fn palette() -> Palette {
    let mut p = [[0u8; 3]; 256];
    for (i, c) in p.iter_mut().enumerate() {
        let v = (i * 7 % 200) as u8 + 20;
        *c = [v, v, v];
    }
    p[0] = [0, 0, 0];
    p[1] = [255, 255, 255];
    p[2] = [20, 20, 20];
    p[3] = [255, 240, 0];
    p[4] = [60, 120, 60];
    p
}

fn key(code: KeyCode) -> Stroke {
    Stroke::press(code)
}

fn ch(c: char) -> Stroke {
    let code = match c {
        ' ' => KeyCode::Space,
        _ => return Stroke::text(c),
    };
    Stroke::press(code).typing(c)
}

fn press(ed: &mut BannerEditor, strokes: &[Stroke]) -> Action {
    ed.input(strokes, false, false)
}

fn ctrl(ed: &mut BannerEditor, code: KeyCode) -> Action {
    ed.input(&[key(code)], false, true)
}

fn editor() -> BannerEditor {
    BannerEditor::new(&palette(), None, 16)
}

fn centre(r: Rect) -> (f32, f32) {
    (r.x + r.w / 2.0, r.y + r.h / 2.0)
}

/// The spec's art-rule vectors (`check-art.txt`): each banner is valid or
/// flashing, with or without the team-colour warning, as the kit says.
#[test]
fn the_art_rules_match_the_spec_vectors() {
    let text = include_str!("check-art.txt");
    let mut pal = [[0u8; 3]; 256];
    let mut cases = 0;
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let mut words = line.split_whitespace();
        let first = words.next().unwrap();
        if first == "palette" {
            for (i, hex) in words.enumerate() {
                let v = u32::from_str_radix(hex, 16).unwrap();
                pal[i] = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
            }
            continue;
        }
        let id = format!("{first} banner {}", words.next().unwrap());
        let hold: u8 = words.next().unwrap().parse().unwrap();
        let verdict = words.next().unwrap();
        let warning = words.next().unwrap();
        let frames: Vec<Frame> = words
            .map(|hex| {
                let mut f = [0u8; BANNER_BYTES];
                for (i, px) in f.iter_mut().enumerate() {
                    *px = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap();
                }
                f
            })
            .collect();
        let seq = Sequence::new(hold, frames).expect(&id);
        match (check(&seq, &pal), verdict) {
            (Ok(w), "valid") => {
                assert_eq!(w.is_some(), warning == "team_colour", "{id}: warning");
            }
            (Err(fault), "flashing") => {
                assert!(fault.text.contains("flash"), "{id}: {}", fault.text);
                assert_eq!(fault.frames.len(), 2, "{id}: names two frames");
            }
            (got, want) => panic!("{id}: want {want}, got {got:?}"),
        }
        cases += 1;
    }
    assert_eq!(cases, 12, "every vendored banner was checked");
}

/// A refusal for flashing names the two frames of the first swing in the
/// worst second, the step from the last frame to the first included.
#[test]
fn flashing_names_the_frames_at_fault() {
    let p = palette();
    let still = [4u8; BANNER_BYTES];
    let white = [1u8; BANNER_BYTES];
    // Frames 1-3 alike, then a white frame: swings 3->4 and 4->1. At 0.1 s a
    // frame a second is 10 steps, and the worst, from frame 3, holds 6.
    let seq = Sequence::new(10, vec![still, still, still, white]).unwrap();
    let fault = check(&seq, &p).unwrap_err();
    assert_eq!(fault.frames, vec![2, 3]);
    assert!(
        fault.text.starts_with("Frames 3 and 4 flash"),
        "{}",
        fault.text
    );
    // Slowed to 0.5 s a frame it is two swings a second, and allowed.
    let slow = Sequence::new(50, seq.frames.clone()).unwrap();
    assert_eq!(check(&slow, &p), Ok(None));
    // A see-through frame is brightness 0: blinking white flashes.
    assert_eq!(brightness(&[0; BANNER_BYTES], &p), 0.0);
    let blink = Sequence::new(10, vec![white, [0; BANNER_BYTES]]).unwrap();
    assert!(check(&blink, &p).is_err());
    assert_eq!(swings(&[white], 10, &p), None, "one frame never swings");
}

/// Mostly team yellow is a warning, and the sequence can still be saved.
#[test]
fn team_colours_warn_but_save() {
    let mut ed = editor();
    press(&mut ed, &[ch('>'), ch('<'), ch('.')]);
    assert_eq!(ed.colour(), 2, "1, a row on, a row back, one on");
    ed.colour = 3;
    for row in 0..8 {
        for col in 0..12 {
            ed.cursor = (col, row);
            press(&mut ed, &[ch(' ')]);
        }
    }
    match ctrl(&mut ed, KeyCode::KeyS) {
        Action::Save(seq, Some(warning)) => {
            assert_eq!(seq.frames, vec![[3u8; BANNER_BYTES]]);
            assert!(warning.contains("team names"), "{warning}");
        }
        other => panic!("{other:?}"),
    }
}

/// The editor starts on the palette's brightest colour, not colour 1 (a
/// dark grey in the game's own palette).
#[test]
fn it_starts_on_a_bright_colour() {
    let mut p = palette();
    p[1] = [40, 40, 40];
    p[200] = [250, 250, 250];
    assert_eq!(BannerEditor::new(&p, None, 16).colour(), 200);
    assert_eq!(editor().colour(), 1, "white in the test palette");
}

/// Painting from the keyboard: the arrows move the cell, Space paints it,
/// Backspace clears it, E picks the colour under it.
#[test]
fn the_keyboard_paints() {
    let mut ed = editor();
    assert_eq!(ed.colour(), 1);
    press(
        &mut ed,
        &[
            key(KeyCode::ArrowRight),
            key(KeyCode::ArrowRight),
            key(KeyCode::ArrowDown),
            ch(' '),
        ],
    );
    assert_eq!(ed.sequence().frames[0][BANNER_WIDTH + 2], 1);
    press(&mut ed, &[ch('.'), ch('.'), ch('k')]);
    assert_eq!(ed.tool(), Tool::Pick);
    press(&mut ed, &[ch(' ')]);
    assert_eq!(ed.colour(), 1, "picked back from the cell");
    assert_eq!(ed.tool(), Tool::Pencil, "and back to the pencil");
    press(&mut ed, &[key(KeyCode::Backspace)]);
    assert_eq!(ed.sequence().frames[0][BANNER_WIDTH + 2], 0);
    // The cell stops at the edges.
    for _ in 0..20 {
        press(&mut ed, &[key(KeyCode::ArrowLeft), key(KeyCode::ArrowUp)]);
    }
    assert_eq!(ed.cursor, (0, 0));
    // The colour wraps around the palette.
    press(&mut ed, &[ch(','), ch(',')]);
    assert_eq!(ed.colour(), 255);
}

/// Frames: N adds a blank one after the picked one, D a copy, X deletes,
/// Tab and Shift+Tab step round; none is added past the zone's limit.
#[test]
fn frames_are_added_copied_and_deleted() {
    let mut ed = BannerEditor::new(&palette(), None, 3);
    press(&mut ed, &[ch(' ')]);
    press(&mut ed, &[ch('d')]);
    assert_eq!(ed.current(), 1);
    assert_eq!(ed.sequence().frames[1][0], 1, "a copy");
    press(&mut ed, &[ch('n')]);
    assert_eq!(ed.sequence().frames.len(), 3);
    assert_eq!(ed.sequence().frames[2], [0; BANNER_BYTES], "blank");
    press(&mut ed, &[ch('n')]);
    assert_eq!(ed.sequence().frames.len(), 3, "the zone takes 3");
    assert!(ed.status().unwrap().contains("at most 3"));
    press(&mut ed, &[key(KeyCode::Tab)]);
    assert_eq!(ed.current(), 0, "round to the first");
    ed.input(&[key(KeyCode::Tab)], true, false);
    assert_eq!(ed.current(), 2, "Shift+Tab goes back");
    press(&mut ed, &[ch('x'), ch('x')]);
    assert_eq!(ed.sequence().frames.len(), 1);
    press(&mut ed, &[ch('x')]);
    assert_eq!(ed.sequence().frames.len(), 1, "at least one");
    assert!(ed.status().unwrap().contains("at least one"));
}

/// Ctrl+C and Ctrl+V copy one frame over another; C clears a frame.
#[test]
fn a_frame_is_copied_and_pasted() {
    let mut ed = editor();
    ctrl(&mut ed, KeyCode::KeyV);
    assert!(ed.status().unwrap().contains("Nothing copied"));
    press(&mut ed, &[ch(' ')]);
    ctrl(&mut ed, KeyCode::KeyC);
    press(&mut ed, &[ch('n')]);
    ctrl(&mut ed, KeyCode::KeyV);
    assert_eq!(ed.sequence().frames[1], ed.sequence().frames[0]);
    press(&mut ed, &[ch('c')]);
    assert_eq!(ed.sequence().frames[1], [0; BANNER_BYTES]);
    assert_eq!(ed.sequence().frames[0][0], 1, "only the picked frame");
}

/// The hold steps by 1 and 10 and stays in 10-255; O turns the onion skin
/// off and on.
#[test]
fn hold_and_onion_skin() {
    let mut ed = editor();
    assert_eq!(ed.hold(), banner_seq::DEFAULT_HOLD);
    press(&mut ed, &[ch('='), ch('+'), ch('-')]);
    assert_eq!(ed.hold(), banner_seq::DEFAULT_HOLD + 1);
    for _ in 0..30 {
        press(&mut ed, &[ch(']')]);
    }
    assert_eq!(ed.hold(), 255);
    for _ in 0..30 {
        press(&mut ed, &[ch('[')]);
    }
    assert_eq!(ed.hold(), 10);
    assert!(ed.onion());
    press(&mut ed, &[ch('o')]);
    assert!(!ed.onion());
}

/// Ctrl+S runs the art rules: a flashing sequence is not saved, the editor
/// shows the frame at fault and says why; once fixed it saves.
#[test]
fn a_flashing_banner_is_not_saved() {
    let mut ed = editor();
    for row in 0..8 {
        for col in 0..12 {
            ed.cursor = (col, row);
            press(&mut ed, &[ch(' ')]);
        }
    }
    press(&mut ed, &[ch('n'), ch('['), ch('['), ch('[')]);
    assert_eq!(ed.hold(), 10);
    press(&mut ed, &[key(KeyCode::Tab)]);
    assert_eq!(ctrl(&mut ed, KeyCode::KeyS), Action::None);
    assert!(ed.status().unwrap().starts_with("Frames 1 and 2 flash"));
    assert_eq!(ed.current(), 0, "shows the first frame at fault");
    for _ in 0..4 {
        press(&mut ed, &[ch(']')]);
    }
    let Action::Save(seq, None) = ctrl(&mut ed, KeyCode::KeyS) else {
        panic!("saves at 0.5 s a frame");
    };
    assert_eq!(seq.hold, 50);
    assert_eq!(seq.frames.len(), 2);
    assert!(ed.changed(), "until the game says it is saved");
    ed.saved(&seq);
    assert!(!ed.changed());
}

/// Esc with unsaved changes warns once; a second Esc closes. With nothing
/// changed one Esc closes. L asks for the banner file.
#[test]
fn closing_and_loading_the_file() {
    let mut ed = editor();
    assert_eq!(press(&mut ed, &[key(KeyCode::Escape)]), Action::Close);
    press(&mut ed, &[ch(' ')]);
    assert_eq!(press(&mut ed, &[key(KeyCode::Escape)]), Action::None);
    assert!(ed.status().unwrap().contains("Esc again"));
    assert_eq!(press(&mut ed, &[key(KeyCode::Escape)]), Action::Close);
}

/// L loads the banner file at once with nothing to lose; over an unsaved
/// drawing it warns first, as Esc does, and a second L loads. Any other key
/// between starts the warning again.
#[test]
fn loading_the_file_warns_over_a_drawing() {
    let mut ed = editor();
    assert_eq!(press(&mut ed, &[ch('l')]), Action::LoadFile);
    press(&mut ed, &[ch(' ')]);
    assert_eq!(press(&mut ed, &[ch('l')]), Action::None);
    assert!(ed.status().unwrap().contains("L again"));
    press(&mut ed, &[key(KeyCode::ArrowRight)]);
    assert_eq!(press(&mut ed, &[ch('l')]), Action::None, "warned again");
    assert_eq!(press(&mut ed, &[ch('L')]), Action::LoadFile);
    let seq = ed.sequence();
    ed.saved(&seq);
    assert_eq!(
        press(&mut ed, &[ch('l')]),
        Action::LoadFile,
        "saved: no warning"
    );
}

/// The preview plays the frames, but holds still on the first where
/// banners don't animate, and while the drawing flashes.
#[test]
fn the_preview_holds_still_when_it_should() {
    let calm = Sequence::new(25, vec![[4; BANNER_BYTES], [5; BANNER_BYTES]]).unwrap();
    let ed = BannerEditor::new(&palette(), Some(&calm), 16);
    assert_eq!(ed.preview_frame(0, true), 0);
    assert_eq!(ed.preview_frame(250, true), 1, "plays");
    assert_eq!(ed.preview_frame(250, false), 0, "animation off");
    let strobe = Sequence::new(10, vec![[1; BANNER_BYTES], [2; BANNER_BYTES]]).unwrap();
    let ed = BannerEditor::new(&palette(), Some(&strobe), 16);
    assert_eq!(ed.preview_frame(100, true), 0, "flashing: still");
}

/// A sequence that is calm as a whole but flashes when cut to the zone's
/// frames is refused for that zone, with why.
#[test]
fn the_zones_cut_is_checked_too() {
    let (w, d, g) = ([1; BANNER_BYTES], [2; BANNER_BYTES], [4; BANNER_BYTES]);
    // White, dark, then 14 frames of green: over the whole loop at 0.1 s a
    // frame, at most 3 swings a second; cut to the first 2 frames, 10.
    let mut frames = vec![w, d];
    frames.extend([g; 14]);
    let seq = Sequence::new(10, frames).unwrap();
    assert!(check(&seq, &palette()).is_ok(), "whole: calm");
    let fault = check_for_zone(&seq, &palette(), 2).unwrap_err();
    assert!(fault.text.contains("first 2 frames"), "{}", fault.text);
    assert!(check_for_zone(&seq, &palette(), 16).is_ok());
    let ed = BannerEditor::new(&palette(), Some(&seq), 2);
    let mut ed = ed;
    press(&mut ed, &[ch(' ')]);
    assert_eq!(ctrl(&mut ed, KeyCode::KeyS), Action::None, "not saved here");
}

/// The player's own sequence opens in the editor; one longer than the zone
/// takes keeps its frames, and the editor says how many show here.
#[test]
fn the_own_sequence_opens() {
    let own = Sequence::new(
        25,
        vec![[1; BANNER_BYTES], [4; BANNER_BYTES], [2; BANNER_BYTES]],
    )
    .unwrap();
    let ed = BannerEditor::new(&palette(), Some(&own), 2);
    assert_eq!(ed.sequence(), own);
    assert!(!ed.changed());
    assert_eq!(ed.max_frames(), 2);
    assert!(ed.status().unwrap().contains("first 2 frames of your 3"));
    assert_eq!(BannerEditor::new(&palette(), None, 0).max_frames(), 1);
    assert_eq!(BannerEditor::new(&palette(), None, 99).max_frames(), 16);
}

/// The pointer: a cell takes the picked tool, the right button erases; a
/// swatch picks; a slot picks its frame and the last one adds a frame; the
/// slider sets the hold; the buttons press.
#[test]
fn the_pointer_edits() {
    let mut ed = editor();
    ed.lay_out(640.0, 480.0);
    let l = *ed.layout();
    let cell = |col: f32, row: f32| (l.grid.x + col * 16.0 + 3.0, l.grid.y + row * 16.0 + 3.0);
    let (x, y) = cell(5.0, 3.0);
    ed.click(x, y);
    assert_eq!(ed.sequence().frames[0][3 * 12 + 5], 1);
    ed.click(x, y);
    assert_eq!(
        ed.sequence().frames[0][3 * 12 + 5],
        1,
        "the pencil keeps painting"
    );
    ed.pointer_down(x, y, true);
    ed.pointer_up();
    assert_eq!(
        ed.sequence().frames[0][3 * 12 + 5],
        0,
        "right button erases"
    );

    ed.click(l.palette.x + 3.0 * 8.0 + 1.0, l.palette.y + 2.0 * 8.0 + 1.0);
    assert_eq!(ed.colour(), 2 * 16 + 3);

    let (px, py) = centre(l.slot(1));
    ed.click(px, py);
    assert_eq!(ed.sequence().frames.len(), 2, "the + slot adds");
    assert_eq!(ed.current(), 1);
    let (px, py) = centre(l.slot(0));
    ed.click(px, py);
    assert_eq!(ed.current(), 0);

    ed.click(l.slider.x, l.slider.y + 2.0);
    assert_eq!(ed.hold(), 10);
    ed.click(l.slider.x + l.slider.w - 0.1, l.slider.y + 2.0);
    assert_eq!(ed.hold(), 255);

    let (fx, fy) = centre(spot(&ed, Foot::Onion));
    ed.click(fx, fy);
    assert!(!ed.onion());
    let (sx, sy) = centre(spot(&ed, Foot::Save));
    assert!(matches!(ed.click(sx, sy), Action::Save(..)));
}

/// Where button `foot` was laid out.
fn spot(ed: &BannerEditor, foot: Foot) -> Rect {
    ed.spots
        .iter()
        .find(|s| s.foot == foot)
        .unwrap_or_else(|| panic!("no {foot:?} button"))
        .rect
}

/// Clicks button `foot`.
fn tap(ed: &mut BannerEditor, foot: Foot) -> Action {
    let (x, y) = centre(spot(ed, foot));
    ed.click(x, y)
}

/// The centre of cell (`col`, `row`) of the picked frame.
fn cell_centre(ed: &BannerEditor, col: usize, row: usize) -> (f32, f32) {
    let g = ed.layout().grid;
    (
        g.x + col as f32 * CELL + CELL / 2.0,
        g.y + row as f32 * CELL + CELL / 2.0,
    )
}

/// Held down, the left button paints every cell the pointer crosses, and
/// stops when let go; the right button erases the same way. The slider
/// follows a drag.
#[test]
fn dragging_paints_and_erases() {
    let mut ed = editor();
    let (x, y) = cell_centre(&ed, 0, 2);
    ed.pointer_down(x, y, false);
    for col in 1..6 {
        let (x, y) = cell_centre(&ed, col, 2);
        ed.pointer_move(x, y);
    }
    ed.pointer_up();
    let (x, y) = cell_centre(&ed, 8, 2);
    ed.pointer_move(x, y);
    let row: Vec<u8> = ed.sequence().frames[0][2 * 12..3 * 12].to_vec();
    assert_eq!(row, [1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0], "{row:?}");

    let (x, y) = cell_centre(&ed, 1, 2);
    ed.pointer_down(x, y, true);
    for col in 2..4 {
        let (x, y) = cell_centre(&ed, col, 2);
        ed.pointer_move(x, y);
    }
    ed.pointer_up();
    let row: Vec<u8> = ed.sequence().frames[0][2 * 12..3 * 12].to_vec();
    assert_eq!(row, [1, 0, 0, 0, 1, 1, 0, 0, 0, 0, 0, 0], "{row:?}");

    let s = ed.layout().slider;
    ed.pointer_down(s.x, s.y + 2.0, false);
    ed.pointer_move(s.x + s.w, s.y + 2.0);
    ed.pointer_up();
    assert_eq!(ed.hold(), 255);
}

/// The tool buttons, and their keys: the eraser clears cells, fill paints
/// the touching cells of one colour, pick takes a colour and goes back to
/// the tool before.
#[test]
fn the_tools() {
    let mut ed = editor();
    // A wall of colour 1 down column 4.
    for row in 0..8 {
        let (x, y) = cell_centre(&ed, 4, row);
        ed.click(x, y);
    }
    tap(&mut ed, Foot::Tool(Tool::Fill));
    assert_eq!(ed.tool(), Tool::Fill);
    ed.colour = 4;
    let (x, y) = cell_centre(&ed, 0, 0);
    ed.click(x, y);
    let f = ed.sequence().frames[0];
    assert!(
        (0..8).all(|r| (0..4).all(|c| f[r * 12 + c] == 4)),
        "left side filled"
    );
    assert!((0..8).all(|r| f[r * 12 + 4] == 1), "the wall stays");
    assert!(
        (0..8).all(|r| (5..12).all(|c| f[r * 12 + c] == 0)),
        "right side not"
    );

    tap(&mut ed, Foot::Tool(Tool::Eraser));
    let (x, y) = cell_centre(&ed, 4, 0);
    ed.click(x, y);
    assert_eq!(ed.sequence().frames[0][4], 0);

    tap(&mut ed, Foot::Tool(Tool::Pick));
    let (x, y) = cell_centre(&ed, 4, 1);
    ed.click(x, y);
    assert_eq!(ed.colour(), 1);
    assert_eq!(ed.tool(), Tool::Eraser, "back to the tool before");

    for (c, tool) in [
        ('f', Tool::Fill),
        ('p', Tool::Pencil),
        ('e', Tool::Eraser),
        ('k', Tool::Pick),
    ] {
        press(&mut ed, &[ch(c)]);
        assert_eq!(ed.tool(), tool, "{c}");
    }
}

/// Undo takes back each change (a stroke, a clear, a new or deleted frame),
/// redo puts it back, and a new change after undo drops what redo had. The
/// buttons and Ctrl+Z / Ctrl+Y / Ctrl+Shift+Z do the same.
#[test]
fn undo_and_redo() {
    let mut ed = editor();
    tap(&mut ed, Foot::Undo);
    assert_eq!(ed.status(), Some("Nothing to undo"));
    let (x, y) = cell_centre(&ed, 0, 0);
    ed.pointer_down(x, y, false);
    let (x2, y2) = cell_centre(&ed, 3, 0);
    ed.pointer_move(x2, y2);
    ed.pointer_up();
    let stroke = ed.sequence();
    assert_eq!(stroke.frames[0][..4], [1, 1, 1, 1]);
    tap(&mut ed, Foot::Clear);
    assert_eq!(ed.sequence().frames[0], [0; BANNER_BYTES]);
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(ed.sequence(), stroke, "clear undone");
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(
        ed.sequence().frames[0],
        [0; BANNER_BYTES],
        "the whole stroke undone at once"
    );
    ctrl(&mut ed, KeyCode::KeyY);
    assert_eq!(ed.sequence(), stroke, "redone");
    ed.input(&[key(KeyCode::KeyZ)], true, true);
    assert_eq!(
        ed.sequence().frames[0],
        [0; BANNER_BYTES],
        "Ctrl+Shift+Z redoes the clear"
    );
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(ed.sequence(), stroke);

    tap(&mut ed, Foot::NewFrame);
    assert_eq!((ed.sequence().frames.len(), ed.current()), (2, 1));
    tap(&mut ed, Foot::Undo);
    assert_eq!((ed.sequence().frames.len(), ed.current()), (1, 0));
    tap(&mut ed, Foot::Redo);
    assert_eq!(ed.sequence().frames.len(), 2);
    tap(&mut ed, Foot::DeleteFrame);
    assert_eq!(ed.sequence().frames.len(), 1);
    tap(&mut ed, Foot::Undo);
    assert_eq!(ed.sequence().frames.len(), 2, "delete undone");

    tap(&mut ed, Foot::Undo);
    ed.colour = 4;
    press(&mut ed, &[ch(' ')]);
    tap(&mut ed, Foot::Redo);
    assert_eq!(ed.status(), Some("Nothing to redo"), "a change drops redo");

    // A change that changes nothing (a clear of a blank frame, a pencil on
    // a cell of its colour) keeps what redo has.
    let mut ed = editor();
    let (x, y) = cell_centre(&ed, 0, 0);
    ed.click(x, y);
    ctrl(&mut ed, KeyCode::KeyZ);
    tap(&mut ed, Foot::Clear);
    ctrl(&mut ed, KeyCode::KeyY);
    assert_eq!(
        ed.sequence().frames[0][0],
        1,
        "clear on a blank frame kept redo"
    );
    ed.click(x, y);
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(ed.sequence().frames[0][0], 0);
    ctrl(&mut ed, KeyCode::KeyY);
    assert_eq!(ed.sequence().frames[0][0], 1);

    // A pencil on a cell of its own colour changes nothing, and one undo
    // takes back the paint before it, not that.
    let mut ed = editor();
    let (x, y) = cell_centre(&ed, 0, 0);
    ed.click(x, y);
    ed.click(x, y);
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(ed.sequence().frames[0][0], 0, "one undo shows a change");
}

/// Everything sits inside the panel and the panel inside the view, at the
/// smallest window (640x480) and a large one (1440x900), for the most frames.
#[test]
fn it_fits_at_640x480_and_1440x900() {
    for (w, h) in [(640.0, 480.0), (1440.0, 900.0)] {
        let mut ed = BannerEditor::new(&palette(), None, 16);
        ed.lay_out(w, h);
        let l = *ed.layout();
        let p = l.panel;
        assert!(p.x >= 3.0 && p.y >= 3.0 && p.x + p.w + 3.0 <= w && p.y + p.h + 3.0 <= h);
        let inside =
            |r: Rect| r.x >= p.x && r.y >= p.y && r.x + r.w <= p.x + p.w && r.y + r.h <= p.y + p.h;
        for (name, r) in [
            ("grid", l.grid),
            ("palette", l.palette),
            ("preview 1x", l.preview1),
            ("preview 2x", l.preview2),
            ("slider", l.slider),
            ("16th slot", l.slot(15)),
        ] {
            assert!(inside(r), "{name} at {w}x{h}");
        }
        for s in &ed.spots {
            assert!(inside(s.rect), "{:?} at {w}x{h}", s.foot);
            if s.rect.y < l.grid.y {
                assert!(s.rect.y + s.rect.h < l.grid.y, "{:?} over the grid", s.foot);
            }
        }
        for (i, a) in ed.spots.iter().enumerate() {
            for b in &ed.spots[i + 1..] {
                let apart = a.rect.x + a.rect.w <= b.rect.x
                    || b.rect.x + b.rect.w <= a.rect.x
                    || a.rect.y + a.rect.h <= b.rect.y
                    || b.rect.y + b.rect.h <= a.rect.y;
                assert!(apart, "{:?} and {:?} at {w}x{h}", a.foot, b.foot);
            }
        }
        assert!(l.grid.x + l.grid.w < l.palette.x, "grid beside the palette");
        assert!(
            l.palette.x + l.palette.w < l.preview1.x,
            "palette beside the side"
        );
        assert!(l.grid.y + l.grid.h < l.slots.y, "slots under the grid");
        assert!(l.slots.y + l.slots.h < l.status_y, "status under the slots");
        assert!(
            l.status_y + STATUS_LINES as f32 * LINE <= l.legend_y,
            "keys under the status"
        );
        assert!(l.legend_y + LINE <= l.foot_y, "buttons under the keys");
    }
}

/// A banner picture written for the import tests: `n` frames side by side,
/// frame f filled with palette colour `first + f`.
fn strip(path: &std::path::Path, n: usize, first: usize) {
    let p = palette();
    let (w, h) = (12 * n as u32, 8);
    let mut rgba = Vec::new();
    for _y in 0..h {
        for x in 0..w {
            let [r, g, b] = p[first + x as usize / 12];
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().unwrap();
    wr.write_image_data(&rgba).unwrap();
    wr.finish().unwrap();
    std::fs::write(path, out).unwrap();
}

/// I opens the file line; a strip, or separate files split by `;`, replace
/// the frames, matched to the palette. Too many frames for the zone, or a
/// file that isn't a banner, is refused with the reason, and Esc goes back.
#[test]
fn pictures_are_imported() {
    let dir = std::env::temp_dir().join(format!("oss-banner-editor-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let three = dir.join("three.png");
    let one = dir.join("one.png");
    strip(&three, 3, 1);
    strip(&one, 1, 4);

    let mut ed = editor();
    let mut typing: Vec<Stroke> = vec![ch('i')];
    let list = format!("{}; \"{}\"", three.display(), one.display());
    typing.extend(list.chars().map(Stroke::text));
    typing.push(key(KeyCode::Enter));
    press(&mut ed, &typing);
    let frames = ed.sequence().frames;
    assert_eq!(frames.len(), 4);
    assert_eq!(
        frames.iter().map(|f| f[0]).collect::<Vec<_>>(),
        vec![1, 2, 3, 4]
    );
    assert_eq!(ed.status(), Some("Imported 4 frames"));

    let mut small = BannerEditor::new(&palette(), None, 2);
    small.import(&three.display().to_string());
    assert!(small.status().unwrap().contains("this zone takes 2"));
    assert_eq!(small.sequence().frames.len(), 1, "unchanged");

    let bad = dir.join("bad.png");
    std::fs::write(&bad, b"nope").unwrap();
    small.import(&bad.display().to_string());
    assert!(small.status().unwrap().contains("isn't a PNG or BMP"));
    small.import("  ;  ");
    assert!(small.status().unwrap().contains("Type a picture"));

    // Typing, Backspace, then Esc: back to drawing, nothing imported.
    let mut ed = editor();
    press(
        &mut ed,
        &[
            ch('i'),
            Stroke::text('x'),
            key(KeyCode::Backspace),
            key(KeyCode::Escape),
        ],
    );
    assert_eq!(ed.mode, Mode::Draw);
    assert_eq!(ed.sequence().frames.len(), 1);
    // In the file line letters type, they don't edit the banner.
    press(&mut ed, &[ch('i'), Stroke::text('n'), Stroke::text('x')]);
    assert_eq!(ed.mode, Mode::Import("nx".into()));
    assert_eq!(ed.sequence().frames.len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Every line of text the editor draws stays inside the box, clear of
/// its sides, at 640x480 and 1440x900: with the line of keys or any
/// button's hint, a long message, and on the import line.
#[test]
fn all_text_stays_inside_the_box() {
    // The longest messages: a zone's cut that flashes, at two-digit frames
    // and a three-digit count; and a save's answer with its warning.
    let mut frames = vec![[2; BANNER_BYTES]; 10];
    for i in 0..6 {
        frames.push([if i % 2 == 0 { 1 } else { 2 }; BANNER_BYTES]);
    }
    let strobe = Sequence::new(10, frames).unwrap();
    let fault = check(&strobe, &palette()).unwrap_err().text;
    assert!(fault.starts_with("Frames 10 and 11 flash"), "{fault}");
    let flash = format!("This zone shows the first 15 frames, and {fault}");
    let team = check(
        &Sequence::new(30, vec![[3; BANNER_BYTES]]).unwrap(),
        &palette(),
    )
    .unwrap()
    .unwrap()
    .text;
    let answer =
        format!("Sent to the zone. If it refuses a change this soon, it says so here. {team}");
    for (w, h) in [(640.0, 480.0), (1440.0, 900.0)] {
        for long in [&flash, &answer] {
            let mut ed = BannerEditor::new(&palette(), None, 16);
            ed.tell(long.as_str(), color::RED);
            ed.colour = 255;
            ed.lay_out(w, h);
            let p = ed.layout().panel;
            let check = |ed: &BannerEditor, hover: Option<Foot>| {
                let texts = ed.texts(hover);
                assert!(texts.len() > 5);
                for (x, y, _, text) in texts {
                    let right = x + text.chars().count() as f32 * CHAR_W;
                    assert!(x >= p.x + PAD, "{text:?} at {w}x{h}");
                    assert!(right <= p.x + p.w - PAD, "{text:?} at {w}x{h}: {right}");
                    assert!(y >= p.y + 2.0, "{text:?} at {w}x{h}: top");
                    assert!(y + LINE <= p.y + p.h - PAD, "{text:?} at {w}x{h}: bottom");
                    // Nothing is cut to fit: every word shows. (The import
                    // line scrolls instead, and never ends in "..".)
                    assert!(!text.ends_with(".."), "{text:?} cut at {w}x{h}");
                }
            };
            let mut hovers: Vec<Option<Foot>> = ed.spots.iter().map(|s| Some(s.foot)).collect();
            hovers.push(None);
            for &hover in &hovers {
                check(&ed, hover);
            }
            // The message wraps rather than running off, and all of it shows.
            let lines = ed.texts(None);
            let shown: Vec<&str> = lines
                .iter()
                .filter(|t| t.1 >= ed.layout().status_y && t.1 < ed.layout().legend_y)
                .map(|t| t.3.as_str())
                .collect();
            assert_eq!(shown.join(" "), long.as_str(), "at {w}x{h}");
            press(&mut ed, &[ch('i')]);
            for _ in 0..200 {
                press(&mut ed, &[ch('a')]);
            }
            ed.lay_out(w, h);
            check(&ed, None);
            check(&ed, Some(Foot::Accept));
        }
    }
}

/// Over a button, the line of keys shows what it does and its key.
#[test]
fn a_button_says_what_it_does() {
    let ed = editor();
    let legend_y = ed.layout().legend_y;
    let at = |hover| {
        ed.texts(hover)
            .into_iter()
            .find(|t| t.1 == legend_y)
            .map(|t| t.3)
            .unwrap()
    };
    assert!(at(None).contains("Right-drag erase"));
    assert_eq!(at(Some(Foot::Tool(Tool::Fill))), "Fill (F)");
    assert_eq!(at(Some(Foot::Undo)), "Undo (Ctrl+Z)");
    assert_eq!(at(Some(Foot::Onion)), "Onion skin: on (O)");
}

/// A banner of a personal pack, `n` frames of colour `index`.
fn pack_banner(name: &str, n: usize, index: u8, hold: u8) -> PackBanner {
    PackBanner {
        pack: "Mine".into(),
        name: name.into(),
        hold,
        frames: vec![[index; BANNER_BYTES]; n],
    }
}

/// From pack (B, or its button) loads a personal pack's banner, frames and
/// hold, in place of the drawing; undo takes both back, and redo puts them
/// again. Each press loads the next, round again after the last, with no
/// warning between them. Saving it runs the art rules and hands the game the
/// sequence, as a drawing's.
#[test]
fn from_pack_loads_a_personal_pack_banner() {
    let mut ed = editor();
    ed.offer_pack_banners(vec![
        pack_banner("Star", 2, 1, 40),
        pack_banner("Moon", 1, 4, 20),
    ]);
    press(&mut ed, &[ch('b')]);
    assert_eq!(ed.sequence().frames, vec![[1; BANNER_BYTES]; 2]);
    assert_eq!(ed.hold(), 40);
    assert!(ed.status().unwrap().starts_with("Star from Mine (1 of 2)"));
    assert!(ed.changed(), "loaded, not saved");
    tap(&mut ed, Foot::FromPack);
    assert_eq!(ed.sequence().frames, vec![[4; BANNER_BYTES]]);
    assert_eq!(ed.hold(), 20);
    press(&mut ed, &[ch('B')]);
    assert!(
        ed.status().unwrap().starts_with("Star from Mine (1 of 2)"),
        "round again"
    );
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(ed.sequence().frames, vec![[4; BANNER_BYTES]], "undone");
    assert_eq!(ed.hold(), 20, "with its hold");
    ctrl(&mut ed, KeyCode::KeyY);
    assert_eq!(ed.hold(), 40, "redone, with its hold");
    ctrl(&mut ed, KeyCode::KeyZ);
    let Action::Save(seq, None) = ctrl(&mut ed, KeyCode::KeyS) else {
        panic!("a banner within the art rules saves");
    };
    assert_eq!(seq.hold, 20);
    assert_eq!(seq.frames, vec![[4; BANNER_BYTES]]);
    // A change that sets no hold leaves the slider's alone on undo.
    press(&mut ed, &[ch(']')]);
    press(&mut ed, &[ch(' ')]);
    ctrl(&mut ed, KeyCode::KeyZ);
    assert_eq!(ed.hold(), 30, "the slider's change stays");
}

/// B over an unsaved drawing warns first, as L does, and a second B loads;
/// any other key between starts the warning again. Over a saved banner it
/// loads at once.
#[test]
fn from_pack_warns_over_a_drawing() {
    let mut ed = editor();
    ed.offer_pack_banners(vec![pack_banner("Star", 1, 1, 40)]);
    press(&mut ed, &[ch(' ')]);
    press(&mut ed, &[ch('b')]);
    assert!(ed.status().unwrap().contains("B again"));
    assert_ne!(ed.sequence().frames, vec![[1; BANNER_BYTES]], "not loaded");
    press(&mut ed, &[key(KeyCode::ArrowLeft), ch('b')]);
    assert!(ed.status().unwrap().contains("B again"), "warned again");
    press(&mut ed, &[ch('b')]);
    assert_eq!(ed.sequence().frames, vec![[1; BANNER_BYTES]], "loaded");
    let mut ed = editor();
    ed.offer_pack_banners(vec![pack_banner("Star", 1, 1, 40)]);
    tap(&mut ed, Foot::FromPack);
    assert_eq!(
        ed.sequence().frames,
        vec![[1; BANNER_BYTES]],
        "nothing to lose"
    );
}

/// A pack's banner that flashes loads but isn't saved: the art rules hold
/// it back as they do a drawing.
#[test]
fn a_flashing_pack_banner_is_not_saved() {
    let mut ed = editor();
    let mut flash = pack_banner("Flash", 2, 1, 10);
    flash.frames[1] = [2; BANNER_BYTES];
    ed.offer_pack_banners(vec![flash]);
    press(&mut ed, &[ch('b')]);
    assert_eq!(ed.sequence().frames.len(), 2);
    assert_eq!(ctrl(&mut ed, KeyCode::KeyS), Action::None);
    assert!(ed.status().unwrap().contains("flash"));
}

/// With no pack banner, From pack says where they come from; one with more
/// frames than the zone takes is not loaded, and the drawing stays.
#[test]
fn from_pack_with_none_or_too_many_frames() {
    let mut ed = editor();
    press(&mut ed, &[ch('b')]);
    assert!(ed.status().unwrap().contains("personal-packs folder"));
    assert!(!ed.changed());
    let mut ed = BannerEditor::new(&palette(), None, 2);
    ed.offer_pack_banners(vec![pack_banner("Long", 3, 1, 40)]);
    press(&mut ed, &[ch('b')]);
    assert!(
        ed.status()
            .unwrap()
            .contains("has 3 frames, and this zone takes 2")
    );
    assert!(!ed.changed(), "the drawing stays");
}

/// A strip PNG of `n` 12x8 frames, frame `f` all index `f + 1`.
fn strip_png(n: usize) -> Vec<u8> {
    let w = 12 * n;
    let mut px = vec![0u8; w * 8];
    for y in 0..8 {
        for x in 0..w {
            px[y * w + x] = (x / 12 + 1) as u8;
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w as u32, 8);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette((0..=255u8).flat_map(|i| [i, i, i]).collect::<Vec<u8>>());
        enc.write_header().unwrap().write_image_data(&px).unwrap();
    }
    out
}

/// An example pack given the banner `key`: cosmetic (`cosmetic`) or not.
pub(crate) fn pack_with_banner(name: &str, key: &str, cosmetic: bool) -> oss_session::pack::Pack {
    let examples = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let mut pack = oss_session::pack::load_local(&examples.join("big-ship")).expect("example");
    pack.manifest.name = name.into();
    pack.manifest.cosmetic = cosmetic;
    pack.files.insert("assets/b.png".into(), strip_png(3));
    pack.manifest.banners = vec![oss_session::banner_pack::BannerDecl {
        id: Some(1),
        key: Some(key.into()),
        name: Some(key.into()),
        frames: Some("assets/b.png".into()),
        hold: Some(30),
    }];
    pack
}

/// The personal packs' banners come from cosmetic packs only, in the byte
/// order of the packs' entry names, with their frames and hold.
#[test]
fn personal_pack_banners_come_from_cosmetic_packs_in_name_order() {
    let b = pack_with_banner("Bee", "bee", true);
    let a = pack_with_banner("Ant", "ant", true);
    let plain = pack_with_banner("Plain", "plain", false);
    let got = personal_pack_banners([("b.zip", &b), ("a.zip", &a), ("c.zip", &plain)]);
    let names: Vec<(&str, &str)> = got
        .iter()
        .map(|p| (p.pack.as_str(), p.name.as_str()))
        .collect();
    assert_eq!(names, [("Ant", "ant"), ("Bee", "bee")]);
    assert_eq!(got[0].hold, 30);
    assert_eq!(
        got[0].frames,
        vec![[1; BANNER_BYTES], [2; BANNER_BYTES], [3; BANNER_BYTES]]
    );
}

/// Writes a cosmetic pack folder `mine` into the personal-packs folder
/// `dir`, with the banner "Star" of two frames (index 1, then 2) at hold 30.
pub(crate) fn write_folder_pack(dir: &std::path::Path) {
    let pack = dir.join("mine");
    std::fs::create_dir_all(pack.join("assets")).unwrap();
    std::fs::write(
        pack.join("manifest.toml"),
        "pack_id = \"example.mine\"\nversion = \"1.0.0\"\napi_version = 1\nname = \"Mine\"\n\
         description = \"A banner.\"\nauthors = [\"A\"]\nlicense = \"MIT\"\ncosmetic = true\n\n[[banner]]\nid = 1\nkey = \"star\"\nname = \"Star\"\n\
         frames = \"assets/star.png\"\nhold = 30\n",
    )
    .unwrap();
    std::fs::write(pack.join("assets/star.png"), strip_png(2)).unwrap();
}

/// The start-up screen reads the personal-packs folder itself: a cosmetic
/// pack there offers its banners, a missing folder none.
#[test]
fn the_folder_offers_its_packs_banners() {
    let dir = std::env::temp_dir().join(format!(
        "oss-banner-folder-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    write_folder_pack(&dir);
    for e in oss_session::personal::scan(&dir) {
        e.pack.as_ref().expect("the pack loads");
    }
    let got = personal_folder_banners(&dir);
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(
        (got[0].pack.as_str(), got[0].name.as_str()),
        ("Mine", "Star")
    );
    assert_eq!(got[0].frames, vec![[1; BANNER_BYTES], [2; BANNER_BYTES]]);
    assert!(personal_folder_banners(&dir.join("none")).is_empty());
    std::fs::remove_dir_all(&dir).ok();
}
