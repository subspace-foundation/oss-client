//! The banner editor: where a player draws their own animated banner (spec
//! page `banners`, "The player's own"), frame by frame, in the game's
//! palette.
//!
//! Drawn in the game's box and font, like the arena settings window:
//! - a row of icon buttons: pencil, eraser, fill and pick colour; undo, redo
//!   and clear; new, duplicate and delete frame; copy, paste and onion skin.
//!   Each has a key, shown with what it does while the pointer is over it;
//! - the picked frame, large, with the previous frame faint beneath it
//!   (onion skin) where this one is see-through. The left button uses the
//!   picked tool and paints as it drags; the right button erases;
//! - the game's 256 colours (from `tiles.bm2`), index 0 see-through;
//! - the preview, playing at 1× and 2× as the player list and the player card
//!   show it;
//! - the hold, as a slider;
//! - a slot for every frame, up to what the zone allows (16 offline);
//! - two lines for messages, a short line of the keys no button shows, and
//!   the Import, Load file, From pack, Save and Close buttons.
//!
//! From pack (B) loads a banner from the player's own personal packs into
//! the editor, frames and hold (spec page `banners`, "A player's own
//! sequence from a personal pack"); each press loads the next. Saving it
//! makes it the player's own sequence, through the same art rules as a
//! drawing.
//!
//! Every line of text is cut to the room it has, so nothing
//! reaches the box's edge at any window size.
//!
//! Before it is saved the sequence goes through the creator kit's art rules
//! ([`check`]): no flashing, and a warning when much of it is the yellow or
//! blue of team names. A refusal names the frames at fault.
//!
//! The editor keeps its own state and works out each change; what it asks of
//! the game (save and send, load the banner file, close) comes back as an
//! [`Action`]. Nothing here draws but [`BannerEditor::draw`], so the rules
//! are tested without a window.

use oss_session::{BANNER_BYTES, BANNER_HEIGHT, BANNER_WIDTH};
use winit::keyboard::KeyCode;

use super::banner::{self, Palette};
use super::banner_seq::{self, Frame, HOLD_RANGE, MAX_FRAMES, Sequence};
use crate::game::input::Stroke;
use crate::game::start_spots::Rect;
use crate::game::view::{Canvas, color, ui_color};
use crate::gfx::Renderer;

/// A swing: a step between frames whose brightness changes by more than
/// this (the kit's `FLASH_STEP`).
pub const FLASH_STEP: f64 = 0.20;

/// The most swings a banner may have in any one second.
pub const FLASH_MAX: usize = 3;

/// The longest file list the import line takes.
const MAX_PATHS: usize = 1024;

/// What the editor asks the game to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    /// Keep this sequence as the player's own and send it to the zone. It
    /// has passed [`check`]; the text is its warning, if it has one (team
    /// colours), for the game to show with the save's result.
    Save(Sequence, Option<String>),
    /// Load the banner file named in the settings, as Esc+B did before the
    /// editor.
    LoadFile,
    Close,
}

/// A banner of one of the player's own personal packs, offered to From
/// pack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackBanner {
    /// The pack's name, as the player knows it.
    pub pack: String,
    /// The banner's name.
    pub name: String,
    pub hold: u8,
    pub frames: Vec<Frame>,
}

/// What From pack says with no banner to offer. The browser has no
/// personal-packs folder, so there it never has one, and no button shows.
#[cfg(not(target_arch = "wasm32"))]
const NO_PACK_BANNERS: &str = "None of your own packs has a banner: a cosmetic pack with \
    [[banner]] tables in your personal-packs folder adds its banners here";
#[cfg(target_arch = "wasm32")]
const NO_PACK_BANNERS: &str =
    "The browser has no personal-packs folder, so there are no pack banners here";

/// The file buttons on the left, in the drawing mode: From pack only where
/// there is a personal-packs folder (not the browser).
#[cfg(not(target_arch = "wasm32"))]
const LEFT_FEET: &[Foot] = &[Foot::Import, Foot::LoadFile, Foot::FromPack];
#[cfg(target_arch = "wasm32")]
const LEFT_FEET: &[Foot] = &[Foot::Import, Foot::LoadFile];

/// The banners From pack offers, from the player's personal packs given as
/// (entry name, pack) (spec page `banners`, "A player's own sequence from a
/// personal pack"). Taking one is the player's choice of their own art, so a
/// pack needn't be running, and no zone's grant is needed; each pack has
/// passed the archive checks, the image limits and the compatibility gates as
/// it was read. Only a cosmetic pack's valid banners are used
/// ([`oss_session::pack::Pack::banners`]). In the byte order of the entry
/// names, then the banners' ids. The art rules come when one is saved.
pub fn personal_pack_banners<'a>(
    packs: impl IntoIterator<Item = (&'a str, &'a oss_session::pack::Pack)>,
) -> Vec<PackBanner> {
    let mut packs: Vec<(&str, &oss_session::pack::Pack)> = packs.into_iter().collect();
    packs.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
    packs
        .into_iter()
        .flat_map(|(_, pack)| {
            pack.banners().into_values().map(|b| PackBanner {
                pack: pack.manifest.name.clone(),
                name: b.name,
                hold: b.hold,
                frames: b.frames,
            })
        })
        .collect()
}

/// The banners of the personal packs in `dir` (the personal-packs folder),
/// for an editor with no game behind it (the start-up screen): every pack
/// there that loads and passes its checks ([`oss_session::personal::scan`]).
pub fn personal_folder_banners(dir: &std::path::Path) -> Vec<PackBanner> {
    let packs: Vec<(String, oss_session::pack::Pack)> = oss_session::personal::scan(dir)
        .into_iter()
        .filter_map(|e| Some((e.name, e.pack.ok()?)))
        .collect();
    personal_pack_banners(packs.iter().map(|(name, pack)| (name.as_str(), pack)))
}

/// A fault that stops a sequence being saved, or a warning that doesn't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The frames at fault, counting from 0, where the finding has any.
    pub frames: Vec<usize>,
    /// What to tell the player.
    pub text: String,
}

/// A frame's brightness: the mean, over its pixels other than index 0, of
/// (0.2126 R + 0.7152 G + 0.0722 B) / 255 in `palette`'s colours, and 0 when
/// it has none (spec page `banners`, "The art rules").
pub fn brightness(frame: &Frame, palette: &Palette) -> f64 {
    let (sum, n) = frame
        .iter()
        .filter(|&&i| i != 0)
        .fold((0.0, 0usize), |(sum, n), &i| {
            let [r, g, b] = palette[i as usize].map(f64::from);
            (sum + (0.2126 * r + 0.7152 * g + 0.0722 * b) / 255.0, n + 1)
        });
    if n == 0 { 0.0 } else { sum / n as f64 }
}

/// The most swings in any one second of the banner played on a loop, and
/// the frame where the first swing of that second starts (it swings to the
/// frame after it, the last frame to the first). `None` for one frame, which
/// cannot swing.
///
/// A second holds `ceil(1000 / (hold × 10))` steps, counted from each frame
/// in turn and around the loop, as the kit counts them.
pub fn swings(frames: &[Frame], hold: u8, palette: &Palette) -> Option<(usize, usize)> {
    let n = frames.len();
    if n < 2 || hold == 0 {
        return None;
    }
    let lum: Vec<f64> = frames.iter().map(|f| brightness(f, palette)).collect();
    let swing: Vec<bool> = (0..n)
        .map(|i| (lum[(i + 1) % n] - lum[i]).abs() > FLASH_STEP)
        .collect();
    let window = 1000usize.div_ceil(usize::from(hold) * 10);
    let (count, start) = (0..n)
        .map(|k| ((0..window).filter(|j| swing[(k + j) % n]).count(), k))
        .max_by_key(|&(count, k)| (count, std::cmp::Reverse(k)))?;
    let first = (0..window)
        .map(|j| (start + j) % n)
        .find(|&i| swing[i])
        .unwrap_or(start);
    Some((count, first))
}

/// Whether a colour is close to the team name colours: a hue within 20° of
/// 60° (yellow) or 240° (blue), saturation at least 0.6, value at least 0.7.
fn team_like([r, g, b]: [u8; 3]) -> bool {
    let [r, g, b] = [r, g, b].map(|c| f64::from(c) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    if max < 0.7 || max == 0.0 || (max - min) / max < 0.6 {
        return false;
    }
    let d = max - min;
    let hue = if max == r {
        (60.0 * ((g - b) / d)).rem_euclid(360.0)
    } else if max == g {
        60.0 * ((b - r) / d) + 120.0
    } else {
        60.0 * ((r - g) / d) + 240.0
    };
    (hue - 60.0).abs() <= 20.0 || (hue - 240.0).abs() <= 20.0
}

/// Whether more than a third of the sequence's pixels other than index 0 are
/// close to the team name colours.
pub fn team_coloured(frames: &[Frame], palette: &Palette) -> bool {
    let opaque: Vec<u8> = frames
        .iter()
        .flatten()
        .copied()
        .filter(|&i| i != 0)
        .collect();
    let team = opaque
        .iter()
        .filter(|&&i| team_like(palette[i as usize]))
        .count();
    !opaque.is_empty() && team * 3 > opaque.len()
}

/// The kit's art rules for a player's own sequence: 1 to 16 frames, a hold
/// of 10 to 255, and no flashing. `Ok` carries a warning that does not stop
/// it being saved (team colours); `Err`, the fault that does, naming the
/// frames at fault.
pub fn check(seq: &Sequence, palette: &Palette) -> Result<Option<Finding>, Finding> {
    let n = seq.frames.len();
    if !(1..=MAX_FRAMES).contains(&n) {
        return Err(Finding {
            frames: Vec::new(),
            text: format!("A banner has 1 to {MAX_FRAMES} frames; this one has {n}"),
        });
    }
    if !HOLD_RANGE.contains(&seq.hold) {
        return Err(Finding {
            frames: Vec::new(),
            text: "Each frame shows for 0.10 to 2.55 seconds".into(),
        });
    }
    if let Some((count, at)) = swings(&seq.frames, seq.hold, palette)
        && count > FLASH_MAX
    {
        let next = (at + 1) % n;
        return Err(Finding {
            frames: vec![at, next],
            text: format!(
                "Frames {} and {} flash {count} times a second, and {FLASH_MAX} is the most. \
                 Make them closer in brightness, or slow the hold",
                at + 1,
                next + 1
            ),
        });
    }
    Ok(team_coloured(&seq.frames, palette).then(|| Finding {
        frames: Vec::new(),
        text: "Much of this banner is the yellow or blue of team names, so it may be \
               mistaken for one"
            .into(),
    }))
}

/// [`check`] for a zone that shows only the first `max_frames` frames: the
/// whole sequence, which other zones show, and the cut this zone plays.
pub fn check_for_zone(
    seq: &Sequence,
    palette: &Palette,
    max_frames: usize,
) -> Result<Option<Finding>, Finding> {
    let warning = check(seq, palette)?;
    if (1..seq.frames.len()).contains(&max_frames) {
        let cut = Sequence {
            hold: seq.hold,
            frames: seq.frames[..max_frames].to_vec(),
        };
        check(&cut, palette).map_err(|mut f| {
            f.text = format!(
                "This zone shows the first {max_frames} frames, and {}",
                f.text
            );
            f
        })?;
    }
    Ok(warning)
}

/// Frames from the files named in `list`, in order: each a 12x8 picture, or a
/// strip of them, matched to the nearest palette colour
/// ([`banner::frames_from_image`]). Names are split at `;` or a line break,
/// and may be quoted; `~/` is the home folder.
pub fn import_files(list: &str, palette: &Palette) -> Result<Vec<Frame>, String> {
    let names: Vec<&str> = list
        .split([';', '\n'])
        .map(|s| s.trim().trim_matches(['"', '\'']).trim())
        .filter(|s| !s.is_empty())
        .take(MAX_PATHS)
        .collect();
    if names.is_empty() {
        return Err("Type a picture's file name, or several separated by ;".into());
    }
    let mut frames = Vec::new();
    for name in names {
        let path = match (name.strip_prefix("~/"), std::env::var_os("HOME")) {
            (Some(rest), Some(home)) => std::path::Path::new(&home).join(rest),
            _ => std::path::PathBuf::from(name),
        };
        let img = banner::read_file(&path)?;
        frames.extend(banner::frames_from_image(&img, palette)?);
        if frames.len() > MAX_FRAMES {
            return Err(format!("Those pictures hold more than {MAX_FRAMES} frames"));
        }
    }
    Ok(frames)
}

/// The size of one pixel of the picked frame, in game pixels.
const CELL: f32 = 16.0;
/// The size of one palette swatch.
const SWATCH: f32 = 8.0;
/// A frame slot's banner is drawn at 2×, inside a box this much bigger.
const SLOT_PAD: f32 = 2.0;
/// Room from one frame slot to the next.
const SLOT_PITCH: f32 = 30.0;
/// The panel's width.
const PANEL_W: f32 = 528.0;
/// Space kept between anything drawn and the panel's sides.
const PAD: f32 = 8.0;
/// The side column's width.
const SIDE_W: f32 = 160.0;
/// The hold slider's width.
const SLIDER_W: f32 = 144.0;
/// A line of text.
const LINE: f32 = 12.0;
/// A character of the game's font.
const CHAR_W: f32 = 8.0;
/// A tool button, square.
const BUTTON: f32 = 20.0;
/// Room from one tool button to the next.
const BUTTON_PITCH: f32 = 22.0;
/// The height of a text button at the foot.
const TEXT_BUTTON_H: f32 = 14.0;
/// Lines for messages: enough for the longest refusal, or a save's result
/// with its warning, without cutting it.
const STATUS_LINES: usize = 3;
/// The most changes Ctrl+Z takes back.
const UNDO_DEPTH: usize = 64;

/// Where everything is, for a view of a given size: what the last frame drew,
/// so a click lands where the player saw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// The panel.
    pub panel: Rect,
    /// The row of tool buttons.
    pub tools_y: f32,
    /// The picked frame's 12x8 cells.
    pub grid: Rect,
    /// The 16x16 palette.
    pub palette: Rect,
    /// The preview at 1× and at 2×.
    pub preview1: Rect,
    pub preview2: Rect,
    /// The hold slider's bar.
    pub slider: Rect,
    /// The first frame slot; the others follow, 30 pixels apart.
    pub slots: Rect,
    /// The lines for messages, under the slots.
    pub status_y: f32,
    /// The line of keys (or, over a button, what it does).
    pub legend_y: f32,
    /// The row of text buttons at the foot.
    pub foot_y: f32,
}

impl Layout {
    /// The layout in a view `view_w` × `view_h` game pixels, the panel
    /// centred, or at the top left when the view is smaller than it.
    pub fn new(view_w: f32, view_h: f32) -> Self {
        let w = PANEL_W;
        let body = BANNER_HEIGHT as f32 * CELL;
        let h = 18.0
            + BUTTON
            + 6.0
            + body
            + 6.0
            + LINE
            + 2.0
            + 20.0
            + 6.0
            + STATUS_LINES as f32 * LINE
            + 2.0
            + LINE
            + 4.0
            + TEXT_BUTTON_H
            + PAD;
        let x = ((view_w - w) / 2.0).floor().max(4.0);
        let y = ((view_h - h) / 2.0).floor().max(4.0);
        let tools_y = y + 18.0;
        let top = tools_y + BUTTON + 6.0;
        let grid = Rect::new(x + PAD, top, BANNER_WIDTH as f32 * CELL, body);
        let pal_x = grid.x + grid.w + 12.0;
        let palette = Rect::new(pal_x, top, 16.0 * SWATCH, 16.0 * SWATCH);
        let side = x + w - PAD - SIDE_W;
        let preview1 = Rect::new(side, top + LINE + 4.0, 12.0, 8.0);
        let preview2 = Rect::new(side + 24.0, top + LINE + 4.0, 24.0, 16.0);
        let slider = Rect::new(side, top + 5.0 * LINE + 6.0, SLIDER_W, 8.0);
        let slots_y = top + body + 6.0 + LINE + 2.0;
        let slots = Rect::new(
            x + PAD,
            slots_y,
            24.0 + 2.0 * SLOT_PAD,
            16.0 + 2.0 * SLOT_PAD,
        );
        let status_y = slots_y + 20.0 + 6.0;
        let legend_y = status_y + STATUS_LINES as f32 * LINE + 2.0;
        Self {
            panel: Rect::new(x, y, w, h),
            tools_y,
            grid,
            palette,
            preview1,
            preview2,
            slider,
            slots,
            status_y,
            legend_y,
            foot_y: legend_y + LINE + 4.0,
        }
    }

    /// Frame slot `i`'s box.
    pub fn slot(&self, i: usize) -> Rect {
        Rect::new(
            self.slots.x + i as f32 * SLOT_PITCH,
            self.slots.y,
            self.slots.w,
            self.slots.h,
        )
    }

    /// How many characters of text fit on a line across the panel.
    fn line_room(&self) -> usize {
        ((self.panel.w - 2.0 * PAD) / CHAR_W) as usize
    }

    /// The cell of the picked frame at (`x`, `y`), as (column, row).
    fn cell_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        self.grid.holds(x, y).then(|| {
            let col = ((x - self.grid.x) / CELL) as usize;
            let row = ((y - self.grid.y) / CELL) as usize;
            (col.min(BANNER_WIDTH - 1), row.min(BANNER_HEIGHT - 1))
        })
    }

    /// The palette index of the swatch at (`x`, `y`).
    fn swatch_at(&self, x: f32, y: f32) -> Option<u8> {
        self.palette.holds(x, y).then(|| {
            let col = (((x - self.palette.x) / SWATCH) as usize).min(15);
            let row = (((y - self.palette.y) / SWATCH) as usize).min(15);
            (row * 16 + col) as u8
        })
    }

    /// The slider with room above and below to grab it.
    fn slider_grip(&self) -> Rect {
        Rect::new(
            self.slider.x,
            self.slider.y - 4.0,
            self.slider.w,
            self.slider.h + 8.0,
        )
    }

    /// The hold at `x` along the slider.
    fn hold_at(&self, x: f32) -> u8 {
        let (lo, hi) = (*HOLD_RANGE.start() as f32, *HOLD_RANGE.end() as f32);
        let t = ((x - self.slider.x) / self.slider.w).clamp(0.0, 1.0);
        (lo + t * (hi - lo)).round() as u8
    }
}

/// What a drawing click does to the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    /// Paints the picked colour, cell by cell as the pointer drags.
    Pencil,
    /// Makes cells see-through (index 0).
    Eraser,
    /// Paints every touching cell of the clicked cell's colour.
    Fill,
    /// Takes the clicked cell's colour, then goes back to the tool before.
    Pick,
}

/// The buttons: the tools and actions along the top, the file buttons along
/// the foot. Each has a key as well.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Foot {
    Tool(Tool),
    Undo,
    Redo,
    Clear,
    NewFrame,
    Duplicate,
    DeleteFrame,
    Copy,
    Paste,
    Onion,
    Import,
    LoadFile,
    FromPack,
    Save,
    Close,
    /// Enter on the import line.
    Accept,
    /// Esc on the import line.
    Back,
}

impl Foot {
    /// What the button does, and its key, shown while the pointer is over
    /// it.
    fn hint(self, onion: bool) -> String {
        match self {
            Foot::Tool(Tool::Pencil) => "Pencil (P). Right-drag erases".into(),
            Foot::Tool(Tool::Eraser) => "Eraser (E)".into(),
            Foot::Tool(Tool::Fill) => "Fill (F)".into(),
            Foot::Tool(Tool::Pick) => "Pick colour (K)".into(),
            Foot::Undo => "Undo (Ctrl+Z)".into(),
            Foot::Redo => "Redo (Ctrl+Y)".into(),
            Foot::Clear => "Clear frame (C)".into(),
            Foot::NewFrame => "New frame (N)".into(),
            Foot::Duplicate => "Duplicate frame (D)".into(),
            Foot::DeleteFrame => "Delete frame (X)".into(),
            Foot::Copy => "Copy frame (Ctrl+C)".into(),
            Foot::Paste => "Paste frame (Ctrl+V)".into(),
            Foot::Onion => format!("Onion skin: {} (O)", if onion { "on" } else { "off" }),
            Foot::Import => "Import pictures (I)".into(),
            Foot::LoadFile => "Load your banner file (L)".into(),
            Foot::FromPack => "A banner from your own packs (B)".into(),
            Foot::Save => "Save and send (Ctrl+S)".into(),
            Foot::Close => "Close (Esc)".into(),
            Foot::Accept => "Import these files (Enter)".into(),
            Foot::Back => "Back (Esc)".into(),
        }
    }

    /// A text button's label; `None` for an icon button.
    fn label(self) -> Option<&'static str> {
        Some(match self {
            Foot::Import => "Import",
            Foot::LoadFile => "Load file",
            Foot::FromPack => "From pack",
            Foot::Save => "Save",
            Foot::Close => "Close",
            Foot::Accept => "Import",
            Foot::Back => "Back",
            _ => return None,
        })
    }
}

/// The icon buttons along the top, left to right: the drawing tools, then
/// (after a gap) undo, redo and clear; over the palette, the frame tools.
const TOOL_ROW: [Option<Foot>; 8] = [
    Some(Foot::Tool(Tool::Pencil)),
    Some(Foot::Tool(Tool::Eraser)),
    Some(Foot::Tool(Tool::Fill)),
    Some(Foot::Tool(Tool::Pick)),
    None,
    Some(Foot::Undo),
    Some(Foot::Redo),
    Some(Foot::Clear),
];
const FRAME_ROW: [Option<Foot>; 7] = [
    Some(Foot::NewFrame),
    Some(Foot::Duplicate),
    Some(Foot::DeleteFrame),
    None,
    Some(Foot::Copy),
    Some(Foot::Paste),
    Some(Foot::Onion),
];

/// The line of keys under the messages: short, the ones no button shows.
const LEGEND: &str = "Space draw  Right-drag erase  Tab frame  , . colour  [ ] hold";

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    Draw,
    /// Typing file names to import.
    Import(String),
}

/// A button, where it was drawn.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Spot {
    rect: Rect,
    foot: Foot,
}

/// What a held pointer is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Drag {
    /// Painting this index into each cell it crosses.
    Paint(u8),
    /// Moving the hold slider.
    Slider,
}

/// The frames and picked frame before a change, for undo; and the hold
/// before it, for a change that set the hold (From pack). Other changes
/// leave the hold alone, as the slider's are never undone.
type Snapshot = (Vec<Frame>, usize, Option<u8>);

/// The banner editor's state.
pub struct BannerEditor {
    palette: Box<Palette>,
    frames: Vec<Frame>,
    hold: u8,
    /// The most frames this zone takes (16 offline): no frame is added past
    /// it.
    max_frames: usize,
    /// The picked frame.
    current: usize,
    /// The picked palette index; 0 is see-through.
    colour: u8,
    /// The keyboard's cell in the picked frame, (column, row).
    cursor: (usize, usize),
    tool: Tool,
    /// The tool to go back to after [`Tool::Pick`].
    tool_before: Tool,
    onion: bool,
    clipboard: Option<Frame>,
    mode: Mode,
    /// The last message, and its colour.
    status: Option<(String, u32)>,
    /// What was last saved (or opened), to tell an unsaved change.
    saved: Sequence,
    /// Esc (close) or L (load the file) was pressed once with unsaved
    /// changes; the same key again goes ahead.
    warned: Option<Foot>,
    /// The frames (and picked frame) before each change, for undo; and
    /// those undone, for redo.
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The frames before the change under way (a key, a click, a whole
    /// drag), kept for undo once it ends, if it changed them.
    before: Option<Snapshot>,
    /// What From pack last loaded, so B steps on through the banners
    /// without a warning, and warns only over a drawing.
    pack_loaded: Option<Sequence>,
    drag: Option<Drag>,
    /// The banners of the player's personal packs, for From pack, and the
    /// one it loads next.
    pack_banners: Vec<PackBanner>,
    next_pack_banner: usize,
    /// What the last frame drew.
    layout: Layout,
    spots: Vec<Spot>,
}

impl BannerEditor {
    /// An editor on the player's own sequence `own` (or one see-through
    /// frame), in `palette`'s colours, for a zone that takes `max_frames`.
    pub fn new(palette: &Palette, own: Option<&Sequence>, max_frames: usize) -> Self {
        let max_frames = max_frames.clamp(1, MAX_FRAMES);
        let start = own.cloned().unwrap_or_else(|| Sequence {
            hold: banner_seq::DEFAULT_HOLD,
            frames: vec![[0; BANNER_BYTES]],
        });
        let status = (start.frames.len() > max_frames).then(|| {
            (
                format!(
                    "This zone shows the first {max_frames} frames of your {}",
                    start.frames.len()
                ),
                color::YELLOW,
            )
        });
        let mut ed = Self {
            palette: Box::new(*palette),
            frames: start.frames.clone(),
            hold: start.hold,
            max_frames,
            current: 0,
            colour: brightest(palette),
            cursor: (0, 0),
            tool: Tool::Pencil,
            tool_before: Tool::Pencil,
            onion: true,
            clipboard: None,
            mode: Mode::Draw,
            status,
            saved: start,
            warned: None,
            undo: Vec::new(),
            redo: Vec::new(),
            before: None,
            pack_loaded: None,
            drag: None,
            pack_banners: Vec::new(),
            next_pack_banner: 0,
            layout: Layout::new(640.0, 480.0),
            spots: Vec::new(),
        };
        ed.lay_out(640.0, 480.0);
        ed
    }

    /// The sequence as it stands.
    pub fn sequence(&self) -> Sequence {
        Sequence {
            hold: self.hold,
            frames: self.frames.clone(),
        }
    }

    /// The picked frame, counting from 0.
    #[cfg(test)]
    pub fn current(&self) -> usize {
        self.current
    }

    /// The picked palette index.
    #[cfg(test)]
    pub fn colour(&self) -> u8 {
        self.colour
    }

    /// The picked tool.
    #[cfg(test)]
    pub fn tool(&self) -> Tool {
        self.tool
    }

    /// The hold, in 10 ms units.
    #[cfg(test)]
    pub fn hold(&self) -> u8 {
        self.hold
    }

    /// Whether the previous frame shows beneath this one.
    #[cfg(test)]
    pub fn onion(&self) -> bool {
        self.onion
    }

    /// The last message shown, if any.
    #[cfg(test)]
    pub fn status(&self) -> Option<&str> {
        self.status.as_ref().map(|(s, _)| s.as_str())
    }

    /// The most frames this zone takes.
    #[cfg(test)]
    pub fn max_frames(&self) -> usize {
        self.max_frames
    }

    /// Whether there are changes since the last save.
    pub fn changed(&self) -> bool {
        self.sequence() != self.saved
    }

    /// The banner the editor opened on isn't saved (its file couldn't be
    /// written): it counts as changed, so Esc and L warn before it is lost.
    pub fn unsaved(&mut self) {
        self.saved = Sequence {
            hold: 0,
            frames: Vec::new(),
        };
    }

    /// The game saved and sent what [`Action::Save`] carried.
    pub fn saved(&mut self, seq: &Sequence) {
        self.saved = seq.clone();
        self.warned = None;
    }

    /// Shows a message on the editor's status lines (the game's answer to a
    /// save, say).
    pub fn tell(&mut self, text: impl Into<String>, colour: u32) {
        self.status = Some((text.into(), colour));
    }

    /// The last layout drawn (or set by [`BannerEditor::lay_out`]).
    #[cfg(test)]
    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Lays the editor out for a view of `view_w` × `view_h` game pixels:
    /// what [`BannerEditor::draw`] does before drawing, so a click is
    /// checked against what was drawn.
    pub fn lay_out(&mut self, view_w: f32, view_h: f32) {
        let l = Layout::new(view_w, view_h);
        self.layout = l;
        self.spots.clear();
        if self.mode == Mode::Draw {
            for (row, x0) in [(&TOOL_ROW[..], l.grid.x), (&FRAME_ROW[..], l.palette.x)] {
                let mut x = x0;
                for foot in row {
                    match foot {
                        Some(foot) => {
                            self.spots.push(Spot {
                                rect: Rect::new(x, l.tools_y, BUTTON, BUTTON),
                                foot: *foot,
                            });
                            x += BUTTON_PITCH;
                        }
                        None => x += 8.0,
                    }
                }
            }
        }
        // The file buttons: the first ones from the left, Save and Close (or
        // the import line's own) from the right.
        let (left, right): (&[Foot], &[Foot]) = match self.mode {
            Mode::Draw => (LEFT_FEET, &[Foot::Save, Foot::Close]),
            Mode::Import(_) => (&[], &[Foot::Accept, Foot::Back]),
        };
        let width = |f: Foot| f.label().map_or(0, str::len) as f32 * CHAR_W + 12.0;
        let mut x = l.panel.x + PAD;
        for &foot in left {
            self.spots.push(Spot {
                rect: Rect::new(x, l.foot_y, width(foot), TEXT_BUTTON_H),
                foot,
            });
            x += width(foot) + 6.0;
        }
        let mut x = l.panel.x + l.panel.w - PAD;
        for &foot in right.iter().rev() {
            x -= width(foot);
            self.spots.push(Spot {
                rect: Rect::new(x, l.foot_y, width(foot), TEXT_BUTTON_H),
                foot,
            });
            x -= 6.0;
        }
    }

    /// Keys while the editor is up.
    pub fn input(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) -> Action {
        for &stroke in strokes {
            let action = match self.mode {
                Mode::Import(_) => self.import_key(stroke),
                Mode::Draw => self.draw_key(stroke, shift, ctrl),
            };
            self.commit();
            if action != Action::None {
                return action;
            }
        }
        Action::None
    }

    fn import_key(&mut self, stroke: Stroke) -> Action {
        let Mode::Import(text) = &mut self.mode else {
            return Action::None;
        };
        match stroke.key {
            Some(KeyCode::Enter | KeyCode::NumpadEnter) if !stroke.repeat => {
                return self.press(Foot::Accept);
            }
            Some(KeyCode::Escape) if !stroke.repeat => return self.press(Foot::Back),
            Some(KeyCode::Backspace) => {
                text.pop();
                return Action::None;
            }
            _ => {}
        }
        if let Some(c) = stroke.text.filter(|c| !c.is_control())
            && text.chars().count() < 4096
        {
            text.push(c);
        }
        Action::None
    }

    fn draw_key(&mut self, stroke: Stroke, shift: bool, ctrl: bool) -> Action {
        let warn_key = stroke.key == Some(KeyCode::Escape)
            || matches!(stroke.text, Some('l' | 'L' | 'b' | 'B'));
        if !warn_key {
            self.warned = None;
        }
        let (col, row) = self.cursor;
        let once = !stroke.repeat;
        match stroke.key {
            Some(KeyCode::ArrowLeft) => self.cursor.0 = col.saturating_sub(1),
            Some(KeyCode::ArrowRight) => self.cursor.0 = (col + 1).min(BANNER_WIDTH - 1),
            Some(KeyCode::ArrowUp) => self.cursor.1 = row.saturating_sub(1),
            Some(KeyCode::ArrowDown) => self.cursor.1 = (row + 1).min(BANNER_HEIGHT - 1),
            Some(KeyCode::Backspace) => {
                self.remember();
                self.set_pixel(col, row, 0);
            }
            Some(KeyCode::Tab) if once => self.step_frame(if shift { -1 } else { 1 }),
            Some(KeyCode::Escape) if once => return self.press(Foot::Close),
            Some(KeyCode::KeyZ) if ctrl && shift => return self.press(Foot::Redo),
            Some(KeyCode::KeyZ) if ctrl => return self.press(Foot::Undo),
            Some(KeyCode::KeyY) if ctrl => return self.press(Foot::Redo),
            Some(KeyCode::KeyC) if ctrl && once => return self.press(Foot::Copy),
            Some(KeyCode::KeyV) if ctrl && once => return self.press(Foot::Paste),
            Some(KeyCode::KeyS) if ctrl && once => return self.press(Foot::Save),
            _ if ctrl => {}
            _ => {
                if let Some(c) = stroke.text {
                    return self.draw_char(c, stroke.repeat);
                }
            }
        }
        Action::None
    }

    fn draw_char(&mut self, c: char, repeat: bool) -> Action {
        // Keys that step a value repeat while held; one-shot keys don't.
        match c {
            ' ' => {
                let (col, row) = self.cursor;
                self.use_tool(col, row, self.tool);
            }
            ',' => self.step_colour(-1),
            '.' => self.step_colour(1),
            '<' => self.step_colour(-16),
            '>' => self.step_colour(16),
            '-' | '_' => self.step_hold(-1),
            '=' | '+' => self.step_hold(1),
            '[' => self.step_hold(-10),
            ']' => self.step_hold(10),
            _ if repeat => {}
            'p' | 'P' => return self.press(Foot::Tool(Tool::Pencil)),
            'e' | 'E' => return self.press(Foot::Tool(Tool::Eraser)),
            'f' | 'F' => return self.press(Foot::Tool(Tool::Fill)),
            'k' | 'K' => return self.press(Foot::Tool(Tool::Pick)),
            'n' | 'N' => return self.press(Foot::NewFrame),
            'd' | 'D' => return self.press(Foot::Duplicate),
            'x' | 'X' => return self.press(Foot::DeleteFrame),
            'c' | 'C' => return self.press(Foot::Clear),
            'o' | 'O' => return self.press(Foot::Onion),
            'i' | 'I' => return self.press(Foot::Import),
            'l' | 'L' => return self.press(Foot::LoadFile),
            'b' | 'B' => return self.press(Foot::FromPack),
            _ => {}
        }
        Action::None
    }

    /// The pointer pressed at (`x`, `y`), against what the last frame drew:
    /// the left button (`erase` false) uses the picked tool on a cell and
    /// keeps painting as it drags ([`BannerEditor::pointer_move`]), picks a
    /// colour, a frame or the hold, or presses a button; the right button
    /// (`erase`) erases cells as it drags.
    pub fn pointer_down(&mut self, x: f32, y: f32, erase: bool) -> Action {
        let action = self.press_at(x, y, erase);
        self.commit();
        action
    }

    fn press_at(&mut self, x: f32, y: f32, erase: bool) -> Action {
        let l = self.layout;
        if erase {
            if self.mode == Mode::Draw
                && let Some((col, row)) = l.cell_at(x, y)
            {
                self.cursor = (col, row);
                self.use_tool(col, row, Tool::Eraser);
                self.drag = Some(Drag::Paint(0));
            }
            return Action::None;
        }
        if let Some(spot) = self.spots.iter().find(|s| s.rect.holds(x, y)) {
            return self.press(spot.foot);
        }
        self.warned = None;
        if self.mode != Mode::Draw {
            return Action::None;
        }
        if let Some((col, row)) = l.cell_at(x, y) {
            self.cursor = (col, row);
            self.use_tool(col, row, self.tool);
            self.drag = match self.tool {
                Tool::Pencil => Some(Drag::Paint(self.colour)),
                Tool::Eraser => Some(Drag::Paint(0)),
                Tool::Fill | Tool::Pick => None,
            };
        } else if let Some(index) = l.swatch_at(x, y) {
            self.colour = index;
        } else if l.slider_grip().holds(x, y) {
            self.hold = l.hold_at(x);
            self.drag = Some(Drag::Slider);
        } else if let Some(i) = (0..=self.frames.len()).find(|&i| l.slot(i).holds(x, y)) {
            if i < self.frames.len() {
                self.current = i;
            } else {
                return self.press(Foot::NewFrame);
            }
        }
        Action::None
    }

    /// The pointer moved to (`x`, `y`) with a button held: a paint or erase
    /// stroke goes on into each cell it reaches, the slider follows.
    pub fn pointer_move(&mut self, x: f32, y: f32) {
        let l = self.layout;
        match self.drag {
            Some(Drag::Paint(index)) => {
                // A quick pointer skips cells between frames: the line from
                // the last cell is painted, so the stroke has no gaps.
                if let Some(to) = l.cell_at(x, y) {
                    for (col, row) in line(self.cursor, to) {
                        self.set_pixel(col, row, index);
                    }
                    self.cursor = to;
                }
            }
            Some(Drag::Slider) => self.hold = l.hold_at(x),
            None => {}
        }
    }

    /// The pointer's button went up: the stroke ends.
    pub fn pointer_up(&mut self) {
        self.drag = None;
        self.commit();
    }

    /// A click: pressed and let go at (`x`, `y`).
    #[cfg(test)]
    pub fn click(&mut self, x: f32, y: f32) -> Action {
        let action = self.pointer_down(x, y, false);
        self.pointer_up();
        action
    }

    /// Uses `tool` on cell (`col`, `row`) of the picked frame.
    fn use_tool(&mut self, col: usize, row: usize, tool: Tool) {
        match tool {
            Tool::Pencil => {
                self.remember();
                self.set_pixel(col, row, self.colour);
            }
            Tool::Eraser => {
                self.remember();
                self.set_pixel(col, row, 0);
            }
            Tool::Fill => {
                self.remember();
                fill(&mut self.frames[self.current], col, row, self.colour);
            }
            Tool::Pick => {
                self.colour = self.frames[self.current][row * BANNER_WIDTH + col];
                self.tool = self.tool_before;
            }
        }
    }

    fn press(&mut self, foot: Foot) -> Action {
        let warned = self.warned.take();
        match foot {
            Foot::Tool(tool) => {
                if tool == Tool::Pick && self.tool != Tool::Pick {
                    self.tool_before = self.tool;
                }
                self.tool = tool;
            }
            Foot::Undo => self.step_history(true),
            Foot::Redo => self.step_history(false),
            Foot::NewFrame => self.add_frame([0; BANNER_BYTES]),
            Foot::Duplicate => self.add_frame(self.frames[self.current]),
            Foot::DeleteFrame => {
                if self.frames.len() > 1 {
                    self.remember();
                    self.frames.remove(self.current);
                    self.current = self.current.min(self.frames.len() - 1);
                    self.tell("Frame deleted", color::GREEN);
                } else {
                    self.tell("A banner keeps at least one frame", color::YELLOW);
                }
            }
            Foot::Copy => {
                self.clipboard = Some(self.frames[self.current]);
                self.tell(format!("Frame {} copied", self.current + 1), color::GREEN);
            }
            Foot::Paste => match self.clipboard {
                Some(frame) => {
                    self.remember();
                    self.frames[self.current] = frame;
                    self.tell(
                        format!("Pasted over frame {}", self.current + 1),
                        color::GREEN,
                    );
                }
                None => self.tell("Nothing copied yet: Ctrl+C copies a frame", color::YELLOW),
            },
            Foot::Clear => {
                self.remember();
                self.frames[self.current] = [0; BANNER_BYTES];
            }
            Foot::Onion => self.onion = !self.onion,
            Foot::Import => {
                self.mode = Mode::Import(String::new());
                self.status = None;
            }
            Foot::LoadFile => {
                if self.changed() && warned != Some(foot) {
                    self.warned = Some(foot);
                    self.tell(
                        "Not saved: L again loads the file over your drawing, Ctrl+S saves",
                        color::YELLOW,
                    );
                } else {
                    return Action::LoadFile;
                }
            }
            Foot::FromPack => {
                let drawn = self.changed() && self.pack_loaded.as_ref() != Some(&self.sequence());
                if drawn && !self.pack_banners.is_empty() && warned != Some(foot) {
                    self.warned = Some(foot);
                    self.tell(
                        "Not saved: B again loads a pack's banner over your drawing, Ctrl+S saves",
                        color::YELLOW,
                    );
                } else {
                    self.next_from_pack();
                }
            }
            Foot::Save => return self.save(),
            Foot::Close => {
                if self.changed() && warned != Some(foot) {
                    self.warned = Some(foot);
                    self.tell(
                        "Not saved: Esc again closes without saving, Ctrl+S saves",
                        color::YELLOW,
                    );
                } else {
                    return Action::Close;
                }
            }
            Foot::Accept => {
                if let Mode::Import(text) = std::mem::replace(&mut self.mode, Mode::Draw) {
                    self.import(&text);
                }
            }
            Foot::Back => self.mode = Mode::Draw,
        }
        Action::None
    }

    /// Notes the frames as they are, before a change: [`BannerEditor::commit`]
    /// keeps them for undo once the change ends.
    fn remember(&mut self) {
        if self.before.is_none() {
            self.before = Some((self.frames.clone(), self.current, None));
        }
    }

    /// The change under way has ended: if it changed the frames, they go on
    /// the undo list as they were before it, and what was undone is gone. A
    /// change that changed nothing (a pencil on a cell of its colour, a
    /// clear of a blank frame) leaves both lists as they were.
    fn commit(&mut self) {
        if self.drag.is_some() {
            return;
        }
        let Some(before) = self.before.take() else {
            return;
        };
        if before.0 != self.frames || before.2.is_some_and(|hold| hold != self.hold) {
            self.undo.push(before);
            if self.undo.len() > UNDO_DEPTH {
                self.undo.remove(0);
            }
            self.redo.clear();
        }
    }

    /// Takes back the last change (`back`), or puts back the last one taken
    /// back.
    fn step_history(&mut self, back: bool) {
        self.drag = None;
        self.commit();
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some((frames, current, hold)) = from.pop() else {
            let text = if back {
                "Nothing to undo"
            } else {
                "Nothing to redo"
            };
            self.tell(text, color::YELLOW);
            return;
        };
        let now_hold = hold.map(|hold| std::mem::replace(&mut self.hold, hold));
        to.push((
            std::mem::replace(&mut self.frames, frames),
            self.current,
            now_hold,
        ));
        self.current = current.min(self.frames.len() - 1);
    }

    /// Imports the frames of the files named in `list` ([`import_files`]) in
    /// place of all the frames, or says why not.
    pub fn import(&mut self, list: &str) {
        match import_files(list, &self.palette) {
            Ok(frames) if frames.len() > self.max_frames => self.tell(
                format!(
                    "That is {} frames, and this zone takes {}",
                    frames.len(),
                    self.max_frames
                ),
                color::RED,
            ),
            Ok(frames) => {
                let n = frames.len();
                self.remember();
                self.frames = frames;
                self.current = 0;
                self.tell(
                    format!("Imported {n} frame{}", if n == 1 { "" } else { "s" }),
                    color::GREEN,
                );
            }
            Err(e) => self.tell(e, color::RED),
        }
    }

    /// Offers the banners of the player's personal packs to From pack, in
    /// the order it loads them.
    pub fn offer_pack_banners(&mut self, banners: Vec<PackBanner>) {
        self.pack_banners = banners;
        self.next_pack_banner = 0;
    }

    /// The banners offered to From pack, taken for an editor that replaces
    /// this one.
    pub fn take_pack_banners(&mut self) -> Vec<PackBanner> {
        std::mem::take(&mut self.pack_banners)
    }

    /// From pack: loads the next banner of the player's personal packs in
    /// place of all the frames and the hold, or says why not; undo takes both
    /// back. Nothing is saved until the player saves it.
    fn next_from_pack(&mut self) {
        let n = self.pack_banners.len();
        if n == 0 {
            self.tell(NO_PACK_BANNERS, color::YELLOW);
            return;
        }
        let at = self.next_pack_banner % n;
        self.next_pack_banner = at + 1;
        let b = self.pack_banners[at].clone();
        let which = format!("{} from {} ({} of {n})", b.name, b.pack, at + 1);
        if b.frames.len() > self.max_frames {
            self.tell(
                format!(
                    "{which} has {} frames, and this zone takes {}. B shows the next",
                    b.frames.len(),
                    self.max_frames
                ),
                color::RED,
            );
            return;
        }
        self.remember();
        if let Some(before) = self.before.as_mut() {
            before.2 = Some(self.hold);
        }
        self.frames = b.frames;
        self.hold = b.hold;
        self.current = 0;
        self.pack_loaded = Some(self.sequence());
        self.tell(
            format!("{which}. Ctrl+S makes it your own banner, B shows the next"),
            color::GREEN,
        );
    }

    /// Runs the art rules and, when they pass, asks the game to save.
    fn save(&mut self) -> Action {
        let seq = self.sequence();
        match check_for_zone(&seq, &self.palette, self.max_frames) {
            Err(fault) => {
                if let Some(&first) = fault.frames.first() {
                    self.current = first;
                }
                self.tell(fault.text, color::RED);
                Action::None
            }
            Ok(warning) => {
                self.status = None;
                Action::Save(seq, warning.map(|w| w.text))
            }
        }
    }

    fn set_pixel(&mut self, col: usize, row: usize, index: u8) {
        self.frames[self.current][row * BANNER_WIDTH + col] = index;
    }

    fn add_frame(&mut self, frame: Frame) {
        if self.frames.len() >= self.max_frames {
            self.tell(
                format!("This zone takes at most {} frames", self.max_frames),
                color::YELLOW,
            );
            return;
        }
        self.remember();
        self.current += 1;
        self.frames.insert(self.current, frame);
    }

    fn step_frame(&mut self, step: isize) {
        let n = self.frames.len() as isize;
        self.current = (self.current as isize + step).rem_euclid(n) as usize;
    }

    fn step_colour(&mut self, step: i32) {
        self.colour = (i32::from(self.colour) + step).rem_euclid(256) as u8;
    }

    fn step_hold(&mut self, step: i32) {
        let (lo, hi) = (i32::from(*HOLD_RANGE.start()), i32::from(*HOLD_RANGE.end()));
        self.hold = (i32::from(self.hold) + step).clamp(lo, hi) as u8;
    }

    /// The frame the preview shows at `t_ms` on the game's clock: the first,
    /// held still, where banners don't animate (`animate` off, as "Animate
    /// banners" or the system's reduced motion asks) and while the drawing
    /// flashes; otherwise the frame playing then.
    pub fn preview_frame(&self, t_ms: u64, animate: bool) -> usize {
        if !animate || self.flashes() {
            0
        } else {
            banner_seq::frame_at(self.hold, self.frames.len(), t_ms)
        }
    }

    /// Whether the drawing breaks the flashing rule as it stands.
    fn flashes(&self) -> bool {
        swings(&self.frames, self.hold, &self.palette).is_some_and(|(n, _)| n > FLASH_MAX)
    }

    /// The picked colour's label, beside its swatch.
    fn colour_text(&self) -> String {
        if self.colour == 0 {
            "See-through".to_string()
        } else {
            format!("Colour {}", self.colour)
        }
    }

    /// Whether a button shows as on: the picked tool, the onion skin.
    fn lit(&self, foot: Foot) -> bool {
        match foot {
            Foot::Tool(t) => t == self.tool,
            Foot::Onion => self.onion,
            _ => false,
        }
    }

    /// Every line of text the editor draws as it stands, where it starts
    /// and how wide it may be, without the drawing; [`BannerEditor::draw`]
    /// draws these. `hover` is the button under the pointer, whose hint
    /// takes the place of the line of keys.
    fn texts(&self, hover: Option<Foot>) -> Vec<(f32, f32, u32, String)> {
        let l = self.layout;
        let p = l.panel;
        let side = l.preview1.x;
        let top = l.grid.y;
        let side_room = SIDE_W;
        let mut out = Vec::new();
        let mut put = |x: f32, y: f32, colour: u32, text: &str, room: f32| {
            out.push((x, y, colour, fit(text, room)));
        };
        let title = "-= Banner editor =-";
        let title_x = p.x + (p.w - title.len() as f32 * CHAR_W) / 2.0;
        put(title_x, p.y + 3.0, color::GREEN, title, p.w - 2.0 * PAD);
        let preview = if self.flashes() {
            "Preview (still)"
        } else {
            "Preview"
        };
        put(side, top, color::DARK_RED, preview, side_room);
        let frame = format!("Frame {} of {}", self.current + 1, self.frames.len());
        put(side, top + 3.0 * LINE, color::GREEN, &frame, side_room);
        let hold = format!("Hold {}.{:02} s", self.hold / 100, self.hold % 100);
        put(side, top + 4.0 * LINE + 2.0, color::GREEN, &hold, side_room);
        let colour = self.colour_text();
        put(
            side,
            top + 7.0 * LINE,
            color::GREEN,
            &colour,
            side_room - 28.0,
        );
        let frames = format!("Frames (up to {})", self.max_frames);
        let label_y = l.slots.y - LINE - 2.0;
        put(
            l.slots.x,
            label_y,
            color::DARK_RED,
            &frames,
            p.w - 2.0 * PAD,
        );
        let line_w = p.w - 2.0 * PAD;
        match &self.mode {
            Mode::Import(text) => {
                put(p.x + PAD, l.status_y, color::DARK_RED, "Files", line_w);
                let mut line = text.clone();
                line.push('_');
                let room = l.line_room() - 6;
                let skip = line.chars().count().saturating_sub(room);
                let line: String = line.chars().skip(skip).collect();
                put(
                    p.x + PAD + 48.0,
                    l.status_y,
                    color::WHITE,
                    &line,
                    line_w - 48.0,
                );
                let hint = "Picture files, split with ;";
                put(p.x + PAD, l.status_y + LINE, color::GREEN, hint, line_w);
            }
            Mode::Draw => {
                if let Some((text, colour)) = &self.status {
                    for (i, line) in wrap(text, l.line_room(), STATUS_LINES).iter().enumerate() {
                        put(
                            p.x + PAD,
                            l.status_y + i as f32 * LINE,
                            *colour,
                            line,
                            line_w,
                        );
                    }
                }
            }
        }
        let legend = match hover {
            Some(foot) => foot.hint(self.onion),
            None if self.mode == Mode::Draw => LEGEND.to_string(),
            None => String::new(),
        };
        put(p.x + PAD, l.legend_y, color::YELLOW, &legend, line_w);
        for spot in &self.spots {
            if let Some(label) = spot.foot.label() {
                let b = spot.rect;
                put(b.x + 6.0, b.y + 2.0, color::WHITE, label, b.w - 12.0);
            }
        }
        out
    }

    /// Draws the editor in a view the size of `c`, the preview at `t_ms` on
    /// the game's clock ([`BannerEditor::preview_frame`]), the button under
    /// `cursor` lit and its hint shown.
    pub fn draw(
        &mut self,
        c: &Canvas,
        r: &mut Renderer,
        cursor: Option<(f32, f32)>,
        t_ms: u64,
        animate: bool,
    ) {
        self.lay_out(c.view_w, c.view_h);
        let l = self.layout;
        let p = l.panel;
        c.panel(r, p.x, p.y, p.w, p.h);
        c.separator(r, p.x, p.y + 15.0, p.w);

        // --- The buttons ---------------------------------------------------------------
        let hover = cursor.and_then(|(mx, my)| {
            self.spots
                .iter()
                .find(|s| s.rect.holds(mx, my))
                .map(|s| s.foot)
        });
        for spot in &self.spots {
            let b = spot.rect;
            let row = if self.lit(spot.foot) {
                ui_color::HIGHLIGHT
            } else {
                ui_color::BORDER3
            };
            c.color_rect(r, row, b.x, b.y, b.w, b.h);
            let edge = if hover == Some(spot.foot) {
                [1.0; 4]
            } else {
                [0.45, 0.45, 0.45, 1.0]
            };
            outline(c, r, b, edge);
            if let Some((rows, accent)) = icon(spot.foot) {
                draw_icon(c, r, rows, accent, b.x + 4.0, b.y + 4.0);
            }
        }

        // --- The picked frame, with the one before it beneath ---------------------
        let frame = self.frames[self.current];
        let before = (self.onion && self.frames.len() > 1)
            .then(|| self.frames[(self.current + self.frames.len() - 1) % self.frames.len()]);
        for (i, &index) in frame.iter().enumerate() {
            let (col, row) = (i % BANNER_WIDTH, i / BANNER_WIDTH);
            let (x, y) = (l.grid.x + col as f32 * CELL, l.grid.y + row as f32 * CELL);
            if index != 0 {
                c.rect(r, x, y, CELL, CELL, banner::colour(&self.palette, index));
                continue;
            }
            see_through(c, r, x, y, CELL, (col + row) % 2 == 0);
            if let Some(b) = before.map(|b| b[i]).filter(|&b| b != 0) {
                let mut faint = banner::colour(&self.palette, b);
                faint[3] = 0.35;
                c.rect(r, x + 2.0, y + 2.0, CELL - 4.0, CELL - 4.0, faint);
            }
        }
        let (col, row) = self.cursor;
        outline(
            c,
            r,
            Rect::new(
                l.grid.x + col as f32 * CELL,
                l.grid.y + row as f32 * CELL,
                CELL,
                CELL,
            ),
            [1.0; 4],
        );

        // --- The palette ------------------------------------------------------------
        for index in 0..=255u8 {
            let x = l.palette.x + f32::from(index % 16) * SWATCH;
            let y = l.palette.y + f32::from(index / 16) * SWATCH;
            if index == 0 {
                see_through(c, r, x, y, SWATCH, true);
            } else {
                c.rect(
                    r,
                    x,
                    y,
                    SWATCH,
                    SWATCH,
                    banner::colour(&self.palette, index),
                );
            }
        }
        let (px, py) = (
            l.palette.x + f32::from(self.colour % 16) * SWATCH,
            l.palette.y + f32::from(self.colour / 16) * SWATCH,
        );
        outline(
            c,
            r,
            Rect::new(px - 1.0, py - 1.0, SWATCH + 2.0, SWATCH + 2.0),
            [1.0; 4],
        );

        // --- The side column: preview, hold, colour -----------------------------------
        let side = l.preview1.x;
        let top = l.grid.y;
        let shown = &self.frames[self.preview_frame(t_ms, animate)];
        draw_frame(c, r, &self.palette, shown, l.preview1.x, l.preview1.y, 1.0);
        draw_frame(c, r, &self.palette, shown, l.preview2.x, l.preview2.y, 2.0);
        let s = l.slider;
        c.color_rect(r, ui_color::BORDER1, s.x, s.y + 3.0, s.w, 2.0);
        let (lo, hi) = (f32::from(*HOLD_RANGE.start()), f32::from(*HOLD_RANGE.end()));
        let knob = s.x + (f32::from(self.hold) - lo) / (hi - lo) * s.w;
        c.color_rect(r, ui_color::HIGHLIGHT, knob - 2.0, s.y, 4.0, s.h);
        let swatch = Rect::new(
            side + (self.colour_text().len() + 1) as f32 * CHAR_W,
            top + 7.0 * LINE,
            16.0,
            10.0,
        );
        if self.colour == 0 {
            see_through(c, r, swatch.x, swatch.y, 10.0, true);
        } else {
            let colour = banner::colour(&self.palette, self.colour);
            c.rect(r, swatch.x, swatch.y, swatch.w, swatch.h, colour);
        }

        // --- The frame slots ----------------------------------------------------------
        for i in 0..self.frames.len() {
            let b = l.slot(i);
            let row = if i == self.current {
                ui_color::HIGHLIGHT
            } else {
                ui_color::BORDER1
            };
            c.color_rect(r, row, b.x, b.y, b.w, b.h);
            let (x, y) = (b.x + SLOT_PAD, b.y + SLOT_PAD);
            c.rect(r, x, y, 24.0, 16.0, [0.0, 0.0, 0.0, 1.0]);
            draw_frame(c, r, &self.palette, &self.frames[i], x, y, 2.0);
            if i == self.current {
                outline(c, r, b, [1.0; 4]);
            } else {
                c.rect(r, x, y, 24.0, 16.0, [0.0, 0.0, 0.0, 0.3]);
            }
        }
        if self.frames.len() < self.max_frames {
            let b = l.slot(self.frames.len());
            outline(c, r, b, [0.4, 0.4, 0.4, 1.0]);
            c.text_center(r, b.x + b.w / 2.0, b.y + 4.0, color::GREEN, "+");
        }

        // --- Every line of text ---------------------------------------------------------
        for (x, y, colour, text) in self.texts(hover) {
            c.text(r, x, y, colour, &text);
        }
    }
}

/// The brightest colour in `palette` (the first, of equals), to paint with
/// at the start: colour 1 is a dark grey in the game's own palette.
fn brightest(palette: &Palette) -> u8 {
    let light = |[r, g, b]: [u8; 3]| 299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b);
    (1..=255u8)
        .rev()
        .max_by_key(|&i| light(palette[usize::from(i)]))
        .unwrap_or(1)
}

/// `text` cut to what fits in `room` pixels of the game's font, with `..`
/// where it was cut.
fn fit(text: &str, room: f32) -> String {
    let room = (room / CHAR_W).max(0.0) as usize;
    if text.chars().count() <= room {
        return text.to_string();
    }
    let mut cut: String = text.chars().take(room.saturating_sub(2)).collect();
    cut.push_str("..");
    cut.chars().take(room).collect()
}

/// `text` broken at spaces into at most `lines` lines of `room` characters,
/// the last [`fit`] if more remains.
fn wrap(text: &str, room: usize, lines: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ') {
        let n = line.chars().count();
        if n > 0 && n + 1 + word.chars().count() > room {
            out.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    out.push(line);
    if out.len() > lines {
        let rest = out[lines - 1..].join(" ");
        out.truncate(lines - 1);
        out.push(fit(&rest, room as f32 * CHAR_W));
    }
    out
}

/// The cells on a straight line from `from` to `to`, both ends included.
fn line(from: (usize, usize), to: (usize, usize)) -> Vec<(usize, usize)> {
    let (x0, y0) = (from.0 as i32, from.1 as i32);
    let (x1, y1) = (to.0 as i32, to.1 as i32);
    let steps = (x1 - x0).abs().max((y1 - y0).abs());
    (0..=steps)
        .map(|i| {
            let t = if steps == 0 {
                0.0
            } else {
                i as f32 / steps as f32
            };
            let x = x0 as f32 + t * (x1 - x0) as f32;
            let y = y0 as f32 + t * (y1 - y0) as f32;
            (x.round() as usize, y.round() as usize)
        })
        .collect()
}

/// Fills the cell (`col`, `row`) of `frame`, and every cell touching it
/// across or down of its colour, with `index`.
fn fill(frame: &mut Frame, col: usize, row: usize, index: u8) {
    let from = frame[row * BANNER_WIDTH + col];
    if from == index {
        return;
    }
    let mut todo = vec![(col, row)];
    while let Some((c, r)) = todo.pop() {
        let i = r * BANNER_WIDTH + c;
        if frame[i] != from {
            continue;
        }
        frame[i] = index;
        if c > 0 {
            todo.push((c - 1, r));
        }
        if c + 1 < BANNER_WIDTH {
            todo.push((c + 1, r));
        }
        if r > 0 {
            todo.push((c, r - 1));
        }
        if r + 1 < BANNER_HEIGHT {
            todo.push((c, r + 1));
        }
    }
}

/// A button's icon, 12x12: `#` the outline, `o` the accent colour, `+` the
/// accent faint, `*` light grey, `.` nothing; and the accent.
fn icon(foot: Foot) -> Option<(&'static [&'static str; 12], [f32; 4])> {
    const ORANGE: [f32; 4] = [0.95, 0.60, 0.20, 1.0];
    const PINK: [f32; 4] = [0.95, 0.55, 0.65, 1.0];
    const BLUE: [f32; 4] = [0.35, 0.65, 0.95, 1.0];
    const GREEN: [f32; 4] = [0.45, 0.85, 0.45, 1.0];
    const RED: [f32; 4] = [0.95, 0.35, 0.30, 1.0];
    Some(match foot {
        Foot::Tool(Tool::Pencil) => (&ICON_PENCIL, ORANGE),
        Foot::Tool(Tool::Eraser) => (&ICON_ERASER, PINK),
        Foot::Tool(Tool::Fill) => (&ICON_FILL, BLUE),
        Foot::Tool(Tool::Pick) => (&ICON_PICK, BLUE),
        Foot::Undo => (&ICON_UNDO, GREEN),
        Foot::Redo => (&ICON_REDO, GREEN),
        Foot::Clear => (&ICON_CLEAR, RED),
        Foot::NewFrame => (&ICON_NEW, GREEN),
        Foot::Duplicate => (&ICON_DUPLICATE, GREEN),
        Foot::DeleteFrame => (&ICON_DELETE, RED),
        Foot::Copy => (&ICON_COPY, GREEN),
        Foot::Paste => (&ICON_PASTE, ORANGE),
        Foot::Onion => (&ICON_ONION, BLUE),
        _ => return None,
    })
}

const ICON_PENCIL: [&str; 12] = [
    "..........#.",
    ".........###",
    "........#o#.",
    ".......#o#..",
    "......#o#...",
    ".....#o#....",
    "....#o#.....",
    "...#o#......",
    "..#o#.......",
    "..##........",
    ".##.........",
    "#...........",
];
const ICON_ERASER: [&str; 12] = [
    "............",
    ".......####.",
    "......#oooo#",
    ".....#oooo#.",
    "....#oooo#..",
    "...#*#oo#...",
    "..#***#o#...",
    ".#*****#....",
    "#*****#.....",
    ".#***#......",
    "..###.......",
    "............",
];
const ICON_FILL: [&str; 12] = [
    "....##......",
    "...#..#.....",
    "...#..##....",
    "..#######...",
    ".#ooooo#.#..",
    "#ooooo#...#.",
    ".#ooo#...#.o",
    "..#o#...#.oo",
    "...##..#..oo",
    "....###....o",
    "............",
    "............",
];
const ICON_PICK: [&str; 12] = [
    ".........##.",
    "........####",
    ".......#####",
    "......####..",
    ".....#.##...",
    "....#.#.....",
    "...#.#......",
    "..#o#.......",
    ".#o#........",
    ".o#.........",
    "oo..........",
    "o...........",
];
const ICON_UNDO: [&str; 12] = [
    "............",
    "...o........",
    "..oo........",
    ".ooooooooo..",
    "..oo......#.",
    "...o.......#",
    "...........#",
    "...........#",
    "..........#.",
    "......####..",
    "............",
    "............",
];
const ICON_REDO: [&str; 12] = [
    "............",
    "........o...",
    "........oo..",
    "..ooooooooo.",
    ".#......oo..",
    "#.......o...",
    "#...........",
    "#...........",
    ".#..........",
    "..####......",
    "............",
    "............",
];
const ICON_CLEAR: [&str; 12] = [
    "....####....",
    "############",
    ".#........#.",
    ".#.o.oo.o.#.",
    ".#.o.oo.o.#.",
    ".#.o.oo.o.#.",
    ".#.o.oo.o.#.",
    ".#.o.oo.o.#.",
    ".#........#.",
    "..########..",
    "............",
    "............",
];
const ICON_NEW: [&str; 12] = [
    "............",
    "############",
    "#..........#",
    "#....oo....#",
    "#....oo....#",
    "#..oooooo..#",
    "#..oooooo..#",
    "#....oo....#",
    "#....oo....#",
    "#..........#",
    "############",
    "............",
];
const ICON_DUPLICATE: [&str; 12] = [
    "######......",
    "#....#......",
    "#..#########",
    "#..#ooooooo#",
    "#..#ooo#ooo#",
    "####ooo#ooo#",
    "...#o#####o#",
    "...#ooo#ooo#",
    "...#ooo#ooo#",
    "...#ooooooo#",
    "...#########",
    "............",
];
const ICON_DELETE: [&str; 12] = [
    "............",
    "############",
    "#..........#",
    "#..o....o..#",
    "#...o..o...#",
    "#....oo....#",
    "#....oo....#",
    "#...o..o...#",
    "#..o....o..#",
    "#..........#",
    "############",
    "............",
];
const ICON_COPY: [&str; 12] = [
    "######......",
    "#....#......",
    "#.######....",
    "#.#....#....",
    "#.#.**.#....",
    "###....#....",
    "..#.**.#....",
    "..#....#....",
    "..######....",
    "............",
    "............",
    "............",
];
const ICON_PASTE: [&str; 12] = [
    "....####....",
    ".###oooo###.",
    ".#..####..#.",
    ".#........#.",
    ".#.######.#.",
    ".#........#.",
    ".#.######.#.",
    ".#........#.",
    ".#.####...#.",
    ".#........#.",
    ".##########.",
    "............",
];
const ICON_ONION: [&str; 12] = [
    "++++++......",
    "+....+......",
    "+..++++++...",
    "+..+....+...",
    "+++.....+...",
    "...+..######",
    "...+..#oooo#",
    "...++++oooo#",
    "......#oooo#",
    "......#oooo#",
    "......######",
    "............",
];

/// Draws a 12x12 icon with its top left at (`x`, `y`).
fn draw_icon(c: &Canvas, r: &mut Renderer, rows: &[&str; 12], accent: [f32; 4], x: f32, y: f32) {
    const INK: [f32; 4] = [0.92, 0.92, 0.92, 1.0];
    for (dy, line) in rows.iter().enumerate() {
        for (dx, ch) in line.chars().enumerate() {
            let colour = match ch {
                '#' => INK,
                'o' => accent,
                '+' => [accent[0], accent[1], accent[2], 0.4],
                '*' => [0.75, 0.75, 0.75, 1.0],
                _ => continue,
            };
            c.rect(r, x + dx as f32, y + dy as f32, 1.0, 1.0, colour);
        }
    }
}

/// A frame's pixels at `scale`, index 0 left as it is.
fn draw_frame(
    c: &Canvas,
    r: &mut Renderer,
    palette: &Palette,
    frame: &Frame,
    x: f32,
    y: f32,
    scale: f32,
) {
    for (rx, ry, len, index) in banner::runs(frame) {
        if index != 0 {
            c.rect(
                r,
                x + rx as f32 * scale,
                y + ry as f32 * scale,
                len as f32 * scale,
                scale,
                banner::colour(palette, index),
            );
        }
    }
}

/// A see-through square: two dark greys, so it reads as empty.
fn see_through(c: &Canvas, r: &mut Renderer, x: f32, y: f32, size: f32, light: bool) {
    let (a, b) = ([0.16, 0.16, 0.16, 1.0], [0.10, 0.10, 0.10, 1.0]);
    let half = (size / 2.0).floor();
    let (first, second) = if light { (a, b) } else { (b, a) };
    c.rect(r, x, y, size, size, first);
    c.rect(r, x, y, half, half, second);
    c.rect(r, x + half, y + half, size - half, size - half, second);
}

/// A one-pixel frame around `b`.
fn outline(c: &Canvas, r: &mut Renderer, b: Rect, colour: [f32; 4]) {
    c.rect(r, b.x, b.y, b.w, 1.0, colour);
    c.rect(r, b.x, b.y + b.h - 1.0, b.w, 1.0, colour);
    c.rect(r, b.x, b.y, 1.0, b.h, colour);
    c.rect(r, b.x + b.w - 1.0, b.y, 1.0, b.h, colour);
}

#[cfg(test)]
pub(crate) mod tests;
