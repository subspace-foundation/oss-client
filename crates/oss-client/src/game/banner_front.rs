//! The banner editor on the start-up screen: the rail's Banner (or F6)
//! opens the same editor as Esc+B in game, over the lobby. With no zone, a
//! save keeps your banner the way the game does: [`OWN_BANNER_FILE`] beside
//! the settings file, named by `[profile] banner` and `banner_hold`, so the
//! next zone you join gets it. What a zone decides (how many frames it
//! shows, whether it animates) is applied on that join, with the same art
//! checks ([`crate::game::sandbox::Sandbox`]'s `check_banner`).
//!
//! A banner that can't go in a file (no settings folder, or the write
//! failed) is held for this run instead, and each game started from here
//! takes it ([`hand_banner`]), as the game keeps one it couldn't write.

use std::path::Path;

use crate::app::Options;
use crate::game::banner::Palette;
use crate::game::banner_editor::{self, Action, BannerEditor};
use crate::game::banner_profile;
use crate::game::banner_seq::{MAX_FRAMES, Sequence};
use crate::game::input::InputState;
use crate::game::sandbox::{OWN_BANNER_FILE, Sandbox};
use crate::game::view::color;

/// Why the editor can't open: no colours to draw a banner in.
pub const NO_PALETTE: &str = "The game's colours (tiles.bm2) are missing, so no banner can be made";

/// The mouse buttons' edges this frame, for [`FrontBanner::take_input`].
#[derive(Debug, Clone, Copy, Default)]
pub struct Buttons {
    pub left_pressed: bool,
    pub left_released: bool,
    pub right_pressed: bool,
    pub right_released: bool,
}

/// The editor while it is open on the start-up screen.
pub struct FrontBanner {
    pub editor: BannerEditor,
    palette: Box<Palette>,
}

impl FrontBanner {
    /// Opens on your banner: `held` (made this run and not in a file), or
    /// else the file `[profile] banner` names. No zone limits its frames.
    pub fn open(palette: &Palette, options: &Options, held: Option<&Sequence>) -> Self {
        let mut problem = None;
        let own = held.cloned().or_else(|| {
            let path = options.banner.as_deref()?;
            banner_profile::load(path, palette, options.banner_hold)
                .map_err(|e| problem = Some(e))
                .ok()
        });
        let mut editor = BannerEditor::new(palette, own.as_ref(), MAX_FRAMES);
        // From pack offers the personal-packs folder's banners, as in game.
        if let Some(dir) = options
            .settings_path
            .as_deref()
            .and_then(Path::parent)
            .map(|d| d.join(oss_session::personal::FOLDER))
        {
            editor.offer_pack_banners(banner_editor::personal_folder_banners(&dir));
        }
        if let Some(e) = problem {
            editor.tell(e, color::YELLOW);
        }
        // A held banner is newer than the file: L warns before the file
        // replaces it, and so does Esc, as in game.
        if held.is_some() && options.banner.is_some() {
            editor.unsaved();
        }
        Self {
            editor,
            palette: Box::new(*palette),
        }
    }

    /// [`FrontBanner::open`] where the game's colours are loaded; without
    /// them, why the editor can't open.
    pub fn open_on(
        palette: Option<&Palette>,
        options: &Options,
        held: Option<&Sequence>,
    ) -> Result<Self, &'static str> {
        palette
            .map(|p| Self::open(p, options, held))
            .ok_or(NO_PALETTE)
    }

    /// This frame's keys and pointer, all of them: every keystroke is
    /// taken from `input`, so none reaches the start-up screen under the
    /// editor. The left button uses the tool or presses a button and
    /// paints as it drags, the right erases, both at `at` (the pointer, in
    /// the editor's pixels). What the editor asks is carried out
    /// ([`FrontBanner::act`]); `true` once it has closed.
    pub fn take_input(
        &mut self,
        input: &mut InputState,
        at: Option<(f32, f32)>,
        buttons: Buttons,
        options: &mut Options,
        held: &mut Option<Sequence>,
    ) -> bool {
        let strokes = input.take_strokes();
        input.take_edges();
        let ed = &mut self.editor;
        let mut action = ed.input(&strokes, input.shift(), input.ctrl());
        if let Some((x, y)) = at {
            if buttons.left_pressed {
                let pressed = ed.pointer_down(x, y, false);
                if pressed != Action::None {
                    action = pressed;
                }
            }
            if buttons.right_pressed {
                ed.pointer_down(x, y, true);
            }
            ed.pointer_move(x, y);
        }
        if buttons.left_released || buttons.right_released {
            ed.pointer_up();
        }
        self.act(action, options, held)
    }

    /// Carries out what the editor asked; `true` once it has closed.
    pub fn act(
        &mut self,
        action: Action,
        options: &mut Options,
        held: &mut Option<Sequence>,
    ) -> bool {
        match action {
            Action::None => false,
            Action::Close => true,
            Action::Save(seq, warning) => {
                let (text, colour) = self.keep(seq, options, held);
                match warning {
                    Some(w) if colour != color::RED => {
                        self.editor.tell(format!("{text}. {w}"), color::YELLOW)
                    }
                    _ => self.editor.tell(text, colour),
                }
                false
            }
            Action::LoadFile => {
                let (text, colour) = self.load_file(options, held);
                self.editor.tell(text, colour);
                false
            }
        }
    }

    /// Writes `seq` as [`OWN_BANNER_FILE`] in the settings folder and names
    /// it in the settings, as a save in game does. Without a folder, or
    /// when the write fails, `seq` is held for this run and the old file
    /// and its hold stay. The answer is a sentence for the player.
    fn keep(
        &mut self,
        seq: Sequence,
        options: &mut Options,
        held: &mut Option<Sequence>,
    ) -> (String, u32) {
        let dir = options.settings_path.as_deref().and_then(Path::parent);
        let Some(dir) = dir else {
            self.editor.saved(&seq);
            *held = Some(seq);
            return (
                "There's no settings folder, so your banner is kept until you close the game"
                    .into(),
                color::YELLOW,
            );
        };
        let path = dir.join(OWN_BANNER_FILE);
        if let Err(e) = banner_profile::save(&path, &seq, &self.palette) {
            *held = Some(seq);
            return (e, color::RED);
        }
        self.editor.saved(&seq);
        *held = None;
        options.banner = Some(path);
        options.banner_hold = seq.hold;
        options.saved.banner = Some(OWN_BANNER_FILE.into());
        options.saved.banner_hold = seq.hold;
        match crate::app::write_settings(options, "your banner") {
            Ok(()) => (
                format!("Banner saved as {OWN_BANNER_FILE}. It goes to each zone you join"),
                color::GREEN,
            ),
            Err(e) => (
                format!(
                    "Couldn't write the settings file ({e}), so {OWN_BANNER_FILE} isn't your \
                     banner for the next run"
                ),
                color::RED,
            ),
        }
    }

    /// L: the banner file becomes your banner again, if it loads and
    /// passes the art rules; otherwise what you have stays.
    fn load_file(&mut self, options: &Options, held: &mut Option<Sequence>) -> (String, u32) {
        let Some(path) = options.banner.as_deref() else {
            let text = if held.is_some() {
                "There is no banner file to load, so your banner stays as it is"
            } else {
                "No banner is set: put a 12x8 picture's file, or a strip of up to 16 of \
                 them for an animated one, in the settings file, [profile] banner"
            };
            return (text.into(), color::YELLOW);
        };
        let seq = match banner_profile::load(path, &self.palette, options.banner_hold) {
            Ok(seq) => seq,
            Err(e) => return (e, color::YELLOW),
        };
        if let Err(fault) = banner_editor::check(&seq, &self.palette) {
            return (
                format!("Your banner file can't be used. {}", fault.text),
                color::YELLOW,
            );
        }
        *held = None;
        let offers = self.editor.take_pack_banners();
        self.editor = BannerEditor::new(&self.palette, Some(&seq), MAX_FRAMES);
        self.editor.offer_pack_banners(offers);
        (
            "Banner loaded from its file. It goes to each zone you join".into(),
            color::GREEN,
        )
    }
}

/// A new game's banner: the file the settings name, and a banner held from
/// the start-up screen or an earlier game, which goes to each arena ahead
/// of the file.
pub fn hand_banner(options: &Options, held: Option<&Sequence>, game: &mut Sandbox) {
    game.banner_file = options.banner.clone();
    game.banner_hold = options.banner_hold;
    if let Some(seq) = held {
        game.hold_unsaved_banner(seq.clone());
    }
}

#[cfg(test)]
mod tests;
