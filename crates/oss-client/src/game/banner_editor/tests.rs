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
        Action::Save(seq) => assert_eq!(seq.frames, vec![[3u8; BANNER_BYTES]]),
        other => panic!("{other:?}"),
    }
    assert!(ed.status().unwrap().contains("team names"));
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
    press(&mut ed, &[ch('.'), ch('.'), ch('e')]);
    assert_eq!(ed.colour(), 1, "picked back from the cell");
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
    let Action::Save(seq) = ctrl(&mut ed, KeyCode::KeyS) else {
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
    assert_eq!(press(&mut ed, &[ch('l')]), Action::LoadFile);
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

/// The pointer: a cell paints, and clears when it already has the colour; a
/// swatch picks; a slot picks its frame and the last one adds a frame; the
/// slider sets the hold; the keys at the foot are buttons.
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
    assert_eq!(ed.sequence().frames[0][3 * 12 + 5], 0, "same colour clears");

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

    ed.lay_out(640.0, 480.0);
    let onion = ed
        .foot_spots
        .iter()
        .find(|s| s.foot == Foot::Onion)
        .unwrap()
        .rect;
    let (fx, fy) = centre(onion);
    ed.click(fx, fy);
    assert!(!ed.onion());
    let save = ed
        .foot_spots
        .iter()
        .find(|s| s.foot == Foot::Save)
        .unwrap()
        .rect;
    let (sx, sy) = centre(save);
    assert!(matches!(ed.click(sx, sy), Action::Save(_)));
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
        for s in &ed.foot_spots {
            assert!(inside(s.rect), "{:?} at {w}x{h}", s.foot);
        }
        assert!(l.grid.x + l.grid.w < l.palette.x, "grid beside the palette");
        assert!(
            l.palette.x + l.palette.w < l.preview1.x,
            "palette beside the side"
        );
        assert!(l.grid.y + l.grid.h < l.slots.y, "slots under the grid");
        assert!(l.slots.y + l.slots.h < l.status_y, "status under the slots");
        assert!(l.status_y + LINE <= l.foot_y, "keys under the status");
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

/// The foot keys wrap into lines no wider than the panel.
#[test]
fn the_foot_keys_wrap() {
    let ed = editor();
    let keys = ed.foot_keys();
    let lines = foot_lines(&keys, PANEL_W - 8.0);
    assert!(lines.len() >= 2);
    assert_eq!(lines.iter().map(Vec::len).sum::<usize>(), keys.len());
    for line in &lines {
        let w: f32 = line
            .iter()
            .map(|&i| keys[i].0.chars().count() as f32 * 8.0)
            .sum::<f32>()
            + 16.0 * (line.len() as f32 - 1.0);
        assert!(w <= PANEL_W - 8.0, "{w}");
    }
}
