//! The banner editor: where a player draws their own animated banner (spec
//! page `banners`, "The player's own"), frame by frame, in the game's
//! palette.
//!
//! Drawn in the game's box and font, like the arena settings window:
//! - the picked frame, large, with the previous frame faint beneath it
//!   (onion skin) where this one is see-through;
//! - the game's 256 colours (from `tiles.bm2`), index 0 see-through;
//! - the preview, playing at 1× and 2× as the player list and the player card
//!   show it;
//! - the hold, as a slider;
//! - a slot for every frame, up to what the zone allows (16 offline);
//! - a yellow line of keys that are buttons as well.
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
    /// has passed [`check`].
    Save(Sequence),
    /// Load the banner file named in the settings, as Esc+B did before the
    /// editor.
    LoadFile,
    Close,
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
                "Frames {} and {} flash: the brightness jumps {count} times a second, and \
                 {FLASH_MAX} is the most. Make them closer in brightness, or slow the hold",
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
/// The panel's inside width: the frame, the palette and the side column.
const PANEL_W: f32 = 528.0;
/// The side column's width.
const SIDE_W: f32 = 168.0;
/// The hold slider's width.
const SLIDER_W: f32 = 152.0;
/// A line of text.
const LINE: f32 = 12.0;

/// Where everything is, for a view of a given size: what the last frame drew,
/// so a click lands where the player saw it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layout {
    /// The panel's inside.
    pub panel: Rect,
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
    /// The line for messages, under the slots.
    pub status_y: f32,
    /// The first line of keys.
    pub foot_y: f32,
}

impl Layout {
    /// The layout in a view `view_w` × `view_h` game pixels, the panel
    /// centred, or at the top left when the view is smaller than it.
    pub fn new(view_w: f32, view_h: f32, foot_lines: usize) -> Self {
        let w = PANEL_W;
        let body = BANNER_HEIGHT as f32 * CELL;
        let h = 16.0 + body + 8.0 + LINE + 2.0 + 20.0 + 6.0 + LINE + 4.0 + foot_lines as f32 * LINE;
        let x = ((view_w - w) / 2.0).floor().max(4.0);
        let y = ((view_h - h) / 2.0).floor().max(4.0);
        let top = y + 16.0;
        let grid = Rect::new(x + 6.0, top, BANNER_WIDTH as f32 * CELL, body);
        let pal_x = grid.x + grid.w + 12.0;
        let palette = Rect::new(pal_x, top, 16.0 * SWATCH, 16.0 * SWATCH);
        let side = x + w - SIDE_W;
        let preview1 = Rect::new(side, top + LINE + 4.0, 12.0, 8.0);
        let preview2 = Rect::new(side + 24.0, top + LINE + 4.0, 24.0, 16.0);
        let slider = Rect::new(side, top + 5.0 * LINE + 6.0, SLIDER_W, 8.0);
        let slots_y = top + body + 8.0 + LINE + 2.0;
        let slots = Rect::new(
            x + 6.0,
            slots_y,
            24.0 + 2.0 * SLOT_PAD,
            16.0 + 2.0 * SLOT_PAD,
        );
        let status_y = slots_y + 20.0 + 6.0;
        Self {
            panel: Rect::new(x, y, w, h),
            grid,
            palette,
            preview1,
            preview2,
            slider,
            slots,
            status_y,
            foot_y: status_y + LINE + 4.0,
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

    /// The hold at `x` along the slider.
    fn hold_at(&self, x: f32) -> u8 {
        let (lo, hi) = (*HOLD_RANGE.start() as f32, *HOLD_RANGE.end() as f32);
        let t = ((x - self.slider.x) / self.slider.w).clamp(0.0, 1.0);
        (lo + t * (hi - lo)).round() as u8
    }
}

/// The keys on the foot line, each a button too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Foot {
    Paint,
    Colour,
    Pick,
    NextFrame,
    NewFrame,
    Duplicate,
    DeleteFrame,
    Copy,
    Paste,
    Clear,
    Onion,
    Hold,
    Import,
    LoadFile,
    Save,
    Close,
    /// Enter on the import line.
    Accept,
    /// Esc on the import line.
    Back,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    Draw,
    /// Typing file names to import.
    Import(String),
}

/// Something the pointer can be over, in the foot line.
#[derive(Debug, Clone, Copy, PartialEq)]
struct FootSpot {
    rect: Rect,
    foot: Foot,
}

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
    onion: bool,
    clipboard: Option<Frame>,
    mode: Mode,
    /// The last message, and its colour.
    status: Option<(String, u32)>,
    /// What was last saved (or opened), to tell an unsaved change.
    saved: Sequence,
    /// Esc was pressed once with unsaved changes.
    warned_close: bool,
    /// What the last frame drew.
    layout: Layout,
    foot_spots: Vec<FootSpot>,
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
            colour: 1,
            cursor: (0, 0),
            onion: true,
            clipboard: None,
            mode: Mode::Draw,
            status,
            saved: start,
            warned_close: false,
            layout: Layout::new(640.0, 480.0, 3),
            foot_spots: Vec::new(),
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

    /// The game saved and sent what [`Action::Save`] carried.
    pub fn saved(&mut self, seq: &Sequence) {
        self.saved = seq.clone();
        self.warned_close = false;
    }

    /// Shows a message on the editor's status line (the game's answer to a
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
        let keys = self.foot_keys();
        let lines = foot_lines(&keys, PANEL_W - 8.0);
        self.layout = Layout::new(view_w, view_h, lines.len());
        self.foot_spots.clear();
        for (line, row) in lines.iter().enumerate() {
            let y = self.layout.foot_y + line as f32 * LINE;
            let mut x = self.layout.panel.x + 4.0;
            for &k in row {
                let (text, foot) = &keys[k];
                let w = text.chars().count() as f32 * 8.0;
                self.foot_spots.push(FootSpot {
                    rect: Rect::new(x, y - 1.0, w, LINE),
                    foot: *foot,
                });
                x += w + 16.0;
            }
        }
    }

    /// Keys while the editor is up.
    pub fn input(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) -> Action {
        for &stroke in strokes {
            let action = match self.mode {
                Mode::Import(_) => self.import_key(stroke),
                Mode::Draw => self.draw_key(stroke, shift, ctrl),
            };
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
        if stroke.key != Some(KeyCode::Escape) {
            self.warned_close = false;
        }
        let (col, row) = self.cursor;
        match stroke.key {
            Some(KeyCode::ArrowLeft) => self.cursor.0 = col.saturating_sub(1),
            Some(KeyCode::ArrowRight) => self.cursor.0 = (col + 1).min(BANNER_WIDTH - 1),
            Some(KeyCode::ArrowUp) => self.cursor.1 = row.saturating_sub(1),
            Some(KeyCode::ArrowDown) => self.cursor.1 = (row + 1).min(BANNER_HEIGHT - 1),
            Some(KeyCode::Backspace) => self.set_pixel(col, row, 0),
            Some(KeyCode::Tab) if !stroke.repeat => self.step_frame(if shift { -1 } else { 1 }),
            Some(KeyCode::Escape) if !stroke.repeat => return self.press(Foot::Close),
            Some(KeyCode::KeyC) if ctrl && !stroke.repeat => return self.press(Foot::Copy),
            Some(KeyCode::KeyV) if ctrl && !stroke.repeat => return self.press(Foot::Paste),
            Some(KeyCode::KeyS) if ctrl && !stroke.repeat => return self.press(Foot::Save),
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
            ' ' => return self.press(Foot::Paint),
            ',' => self.step_colour(-1),
            '.' => self.step_colour(1),
            '<' => self.step_colour(-16),
            '>' => self.step_colour(16),
            '-' | '_' => self.step_hold(-1),
            '=' | '+' => self.step_hold(1),
            '[' => self.step_hold(-10),
            ']' => self.step_hold(10),
            _ if repeat => {}
            'e' | 'E' => return self.press(Foot::Pick),
            'n' | 'N' => return self.press(Foot::NewFrame),
            'd' | 'D' => return self.press(Foot::Duplicate),
            'x' | 'X' => return self.press(Foot::DeleteFrame),
            'c' | 'C' => return self.press(Foot::Clear),
            'o' | 'O' => return self.press(Foot::Onion),
            'i' | 'I' => return self.press(Foot::Import),
            'l' | 'L' => return self.press(Foot::LoadFile),
            _ => {}
        }
        Action::None
    }

    /// A click at (`x`, `y`), against what the last frame drew. A click on a
    /// cell paints it in the picked colour, or makes it see-through if it is
    /// that colour already.
    pub fn click(&mut self, x: f32, y: f32) -> Action {
        self.warned_close = false;
        let l = self.layout;
        if let Some(spot) = self.foot_spots.iter().find(|s| s.rect.holds(x, y)) {
            return self.press(spot.foot);
        }
        if self.mode != Mode::Draw {
            return Action::None;
        }
        if let Some((col, row)) = l.cell_at(x, y) {
            self.cursor = (col, row);
            let now = self.frames[self.current][row * BANNER_WIDTH + col];
            let paint = if now == self.colour { 0 } else { self.colour };
            self.set_pixel(col, row, paint);
        } else if let Some(index) = l.swatch_at(x, y) {
            self.colour = index;
        } else if Rect::new(l.slider.x, l.slider.y - 4.0, l.slider.w, l.slider.h + 8.0).holds(x, y)
        {
            self.hold = l.hold_at(x);
        } else if let Some(i) = (0..=self.frames.len()).find(|&i| l.slot(i).holds(x, y)) {
            if i < self.frames.len() {
                self.current = i;
            } else {
                return self.press(Foot::NewFrame);
            }
        }
        Action::None
    }

    fn press(&mut self, foot: Foot) -> Action {
        match foot {
            Foot::Paint => {
                let (col, row) = self.cursor;
                self.set_pixel(col, row, self.colour);
            }
            Foot::Colour => self.step_colour(1),
            Foot::Pick => {
                let (col, row) = self.cursor;
                self.colour = self.frames[self.current][row * BANNER_WIDTH + col];
            }
            Foot::NextFrame => self.step_frame(1),
            Foot::NewFrame => self.add_frame([0; BANNER_BYTES]),
            Foot::Duplicate => self.add_frame(self.frames[self.current]),
            Foot::DeleteFrame => {
                if self.frames.len() > 1 {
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
                    self.frames[self.current] = frame;
                    self.tell(
                        format!("Pasted over frame {}", self.current + 1),
                        color::GREEN,
                    );
                }
                None => self.tell("Nothing copied yet: Ctrl+C copies a frame", color::YELLOW),
            },
            Foot::Clear => self.frames[self.current] = [0; BANNER_BYTES],
            Foot::Onion => self.onion = !self.onion,
            Foot::Hold => self.step_hold(1),
            Foot::Import => {
                self.mode = Mode::Import(String::new());
                self.status = None;
            }
            Foot::LoadFile => return Action::LoadFile,
            Foot::Save => return self.save(),
            Foot::Close => {
                if self.changed() && !self.warned_close {
                    self.warned_close = true;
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

    /// Runs the art rules and, when they pass, asks the game to save.
    fn save(&mut self) -> Action {
        let seq = self.sequence();
        match check(&seq, &self.palette) {
            Err(fault) => {
                if let Some(&first) = fault.frames.first() {
                    self.current = first;
                }
                self.tell(fault.text, color::RED);
                Action::None
            }
            Ok(warning) => {
                match warning {
                    Some(w) => self.tell(w.text, color::YELLOW),
                    None => self.status = None,
                }
                Action::Save(seq)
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

    fn foot_keys(&self) -> Vec<(String, Foot)> {
        match self.mode {
            Mode::Import(_) => vec![
                ("Enter = Import".into(), Foot::Accept),
                ("Esc = Back".into(), Foot::Back),
            ],
            Mode::Draw => vec![
                ("Arrows, Space = Paint".into(), Foot::Paint),
                (", . = Colour".into(), Foot::Colour),
                ("E = Pick colour".into(), Foot::Pick),
                ("Tab = Next frame".into(), Foot::NextFrame),
                ("N = New frame".into(), Foot::NewFrame),
                ("D = Duplicate".into(), Foot::Duplicate),
                ("X = Delete frame".into(), Foot::DeleteFrame),
                ("C = Clear".into(), Foot::Clear),
                ("Ctrl+C = Copy".into(), Foot::Copy),
                ("Ctrl+V = Paste".into(), Foot::Paste),
                (
                    format!("O = Onion skin {}", if self.onion { "on" } else { "off" }),
                    Foot::Onion,
                ),
                ("- + = Hold".into(), Foot::Hold),
                ("I = Import".into(), Foot::Import),
                ("L = Load file".into(), Foot::LoadFile),
                ("Ctrl+S = Save".into(), Foot::Save),
                ("Esc = Close".into(), Foot::Close),
            ],
        }
    }

    /// Draws the editor in a view the size of `c`, the preview playing at
    /// `t_ms` on the game's clock, the key under `cursor` lit.
    pub fn draw(&mut self, c: &Canvas, r: &mut Renderer, cursor: Option<(f32, f32)>, t_ms: u64) {
        self.lay_out(c.view_w, c.view_h);
        let l = self.layout;
        let p = l.panel;
        c.panel(r, p.x, p.y, p.w, p.h);
        c.text_center(
            r,
            p.x + p.w / 2.0,
            p.y + 1.0,
            color::GREEN,
            "-= Banner editor =-",
        );
        c.separator(r, p.x, p.y + 13.0, p.w);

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

        // --- The side column: preview, frame, hold, colour ----------------------------
        let side = l.preview1.x;
        let top = l.grid.y;
        c.text(r, side, top, color::DARK_RED, "Preview");
        let shown = &self.frames[banner_seq::frame_at(self.hold, self.frames.len(), t_ms)];
        draw_frame(c, r, &self.palette, shown, l.preview1.x, l.preview1.y, 1.0);
        draw_frame(c, r, &self.palette, shown, l.preview2.x, l.preview2.y, 2.0);
        c.text(r, side, top + 3.0 * LINE, color::GREEN, &self.frame_text());
        let hold = format!("Hold {}.{:02} s", self.hold / 100, self.hold % 100);
        c.text(r, side, top + 4.0 * LINE + 2.0, color::GREEN, &hold);
        let s = l.slider;
        c.color_rect(r, ui_color::BORDER1, s.x, s.y + 3.0, s.w, 2.0);
        let (lo, hi) = (f32::from(*HOLD_RANGE.start()), f32::from(*HOLD_RANGE.end()));
        let knob = s.x + (f32::from(self.hold) - lo) / (hi - lo) * s.w;
        c.color_rect(r, ui_color::HIGHLIGHT, knob - 2.0, s.y, 4.0, s.h);
        let colour = if self.colour == 0 {
            "Colour: see-through".to_string()
        } else {
            format!("Colour {}", self.colour)
        };
        let cy = top + 7.0 * LINE;
        c.text(r, side, cy, color::GREEN, &colour);
        if self.colour != 0 {
            c.rect(
                r,
                side + SIDE_W - 24.0,
                cy,
                16.0,
                10.0,
                banner::colour(&self.palette, self.colour),
            );
        }

        // --- The frame slots ----------------------------------------------------------
        let label_y = l.slots.y - LINE - 2.0;
        c.text(r, l.slots.x, label_y, color::DARK_RED, "Frames");
        for i in 0..self.frames.len() {
            let b = l.slot(i);
            let row = if i == self.current {
                ui_color::HIGHLIGHT
            } else {
                ui_color::BORDER1
            };
            c.color_rect(r, row, b.x, b.y, b.w, b.h);
            let (x, y) = (b.x + SLOT_PAD, b.y + SLOT_PAD);
            see_through(c, r, x, y, 24.0, true);
            c.rect(r, x, y, 24.0, 16.0, [0.0, 0.0, 0.0, 1.0]);
            draw_frame(c, r, &self.palette, &self.frames[i], x, y, 2.0);
        }
        if self.frames.len() < self.max_frames {
            let b = l.slot(self.frames.len());
            outline(c, r, b, [0.4, 0.4, 0.4, 1.0]);
            c.text_center(r, b.x + b.w / 2.0, b.y + 4.0, color::GREEN, "+");
        }

        // --- Messages, the import line, and the keys ----------------------------------
        match &self.mode {
            Mode::Import(text) => {
                c.text(r, p.x + 4.0, l.status_y, color::DARK_RED, "Files");
                let mut line = text.clone();
                line.push('_');
                let room = ((p.w - 56.0) / 8.0) as usize;
                let skip = line.chars().count().saturating_sub(room);
                let line: String = line.chars().skip(skip).collect();
                c.text(r, p.x + 52.0, l.status_y, color::WHITE, &line);
            }
            Mode::Draw => {
                if let Some((text, colour)) = &self.status {
                    let room = ((p.w - 8.0) / 8.0) as usize;
                    let text: String = text.chars().take(room).collect();
                    c.text(r, p.x + 4.0, l.status_y, *colour, &text);
                }
            }
        }
        let keys = self.foot_keys();
        for spot in &self.foot_spots {
            let lit = cursor.is_some_and(|(mx, my)| spot.rect.holds(mx, my));
            if lit {
                let b = spot.rect;
                c.color_rect(r, ui_color::HIGHLIGHT, b.x - 2.0, b.y, b.w + 4.0, b.h);
            }
            if let Some((text, _)) = keys.iter().find(|(_, f)| *f == spot.foot) {
                c.text(r, spot.rect.x, spot.rect.y + 1.0, color::YELLOW, text);
            }
        }
    }

    fn frame_text(&self) -> String {
        format!(
            "Frame {} of {} (up to {})",
            self.current + 1,
            self.frames.len(),
            self.max_frames
        )
    }
}

/// The foot keys broken into lines no wider than `width`, as indices into
/// `keys`.
fn foot_lines(keys: &[(String, Foot)], width: f32) -> Vec<Vec<usize>> {
    let mut lines: Vec<Vec<usize>> = vec![Vec::new()];
    let mut used = 0.0;
    for (i, (text, _)) in keys.iter().enumerate() {
        let w = text.chars().count() as f32 * 8.0;
        let gap = if used > 0.0 { 16.0 } else { 0.0 };
        if used > 0.0 && used + gap + w > width {
            lines.push(Vec::new());
            used = 0.0;
        } else {
            used += gap;
        }
        used += w;
        if let Some(line) = lines.last_mut() {
            line.push(i);
        }
    }
    lines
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
mod tests;
