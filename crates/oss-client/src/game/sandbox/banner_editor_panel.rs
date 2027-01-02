//! The banner editor in the game: Esc+B opens it, it takes the keys and the
//! pointer while it is up, and a save sends your banner to the zone and
//! leaves it for the app to keep. The editor itself is
//! [`crate::game::banner_editor`]; keeping the saved file in the settings
//! folder is the app's ([`Sandbox::banner_to_save`],
//! [`Sandbox::write_own_banner`]).

use std::path::{Path, PathBuf};

use super::Sandbox;
use crate::game::banner_editor::{Action, BannerEditor, personal_pack_banners};
use crate::game::banner_profile;
use crate::game::banner_seq::{self, MAX_FRAMES, Sequence};
use crate::game::input::Stroke;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// The file the editor saves your banner to, beside the settings file. It is
/// what `[profile] banner` names after a save. A picture there that the
/// editor didn't make is never replaced ([`banner_profile::save`]).
pub const OWN_BANNER_FILE: &str = "oss-banner.png";

/// Why no banner can be made without the game's colours.
const NO_PALETTE: &str = "The game's colours (tiles.bm2) are missing, so no banner can be made";

impl Sandbox {
    /// Esc then B: opens the editor on your banner (the one sent, or else
    /// the one in `[profile] banner`), taking at most the frames this zone
    /// shows.
    pub(super) fn open_banner_editor(&mut self) {
        let Some(palette) = self.art.banner_palette.as_deref() else {
            self.message(NO_PALETTE, color::YELLOW);
            return;
        };
        let mut problem = None;
        let own = self.own_banner.clone().or_else(|| {
            let path = self.banner_file.as_deref()?;
            banner_profile::load(path, palette, self.banner_hold)
                .map_err(|e| problem = Some(e))
                .ok()
        });
        let max_frames = self
            .net
            .as_ref()
            .and_then(|n| n.session.banner_options())
            .map_or(MAX_FRAMES, |o| usize::from(o.max_frames));
        let mut editor = BannerEditor::new(palette, own.as_ref(), max_frames);
        // every pack read from the folder, running here or not
        editor.offer_pack_banners(personal_pack_banners(
            self.personal_packs
                .iter()
                .map(|(name, pack)| (name.as_str(), pack)),
        ));
        if let Some(e) = problem {
            editor.tell(e, color::YELLOW);
        }
        // A banner whose file couldn't be written stays unsaved when the
        // editor is closed and opened again, so L still warns before the
        // old file replaces it.
        if self.own_banner_unsaved && self.banner_file.is_some() {
            editor.unsaved();
        }
        self.banner_editor = Some(editor);
    }

    /// Keys while the editor is up. Every key it gets is taken from the
    /// game until let go, so the arrows that move its cell don't fly the
    /// ship as well.
    pub(super) fn banner_editor_input(&mut self, strokes: &[Stroke], shift: bool, ctrl: bool) {
        let Some(editor) = self.banner_editor.as_mut() else {
            return;
        };
        self.keys_taken.extend(strokes.iter().filter_map(|s| s.key));
        let action = editor.input(strokes, shift, ctrl);
        self.banner_editor_act(action);
    }

    /// A left press while the editor is up: it has the pointer. A stroke
    /// it starts goes on as the pointer drags ([`Sandbox::pointer`]) until
    /// the button is let go.
    pub(super) fn banner_editor_click(&mut self, x: f32, y: f32) {
        let Some(editor) = self.banner_editor.as_mut() else {
            return;
        };
        let action = editor.pointer_down(x, y, false);
        self.banner_editor_act(action);
    }

    /// The right button, pressed (`pressed`) at `at` or let go
    /// (`released`): in the editor it erases, as a stroke while held. The
    /// rest of the game has no use for it.
    pub fn right_button(&mut self, at: Option<(f32, f32)>, pressed: bool, released: bool) {
        let Some(editor) = self.banner_editor.as_mut() else {
            return;
        };
        if pressed && let Some((x, y)) = at {
            editor.pointer_down(x, y, true);
        }
        if released {
            editor.pointer_up();
        }
    }

    /// Says `text` in chat and on the editor's status line.
    fn tell_banner(&mut self, text: String, colour: u32) {
        self.message(text.clone(), colour);
        if let Some(editor) = self.banner_editor.as_mut() {
            editor.tell(text, colour);
        }
    }

    /// Carries out what the editor asked.
    fn banner_editor_act(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Close => self.banner_editor = None,
            Action::Save(seq, warning) => {
                self.banner_warning = warning;
                let (text, colour) = self.keep_own_banner(seq);
                self.tell_save(text, colour);
            }
            Action::LoadFile => {
                let (text, colour) = self.load_file_as_banner();
                self.tell_banner(text, colour);
            }
        }
    }

    /// L: your banner's file becomes your banner again and goes to this
    /// zone, even if one went before. Only a file that loads and passes the
    /// art rules replaces your banner: otherwise the banner you have (one
    /// the editor saved, say, and not yet in a file) stays, and still goes
    /// to each arena. The answer is a sentence for the player.
    fn load_file_as_banner(&mut self) -> (String, u32) {
        if self.banner_file.is_none() && self.own_banner_unsaved {
            return (
                "There is no banner file to load, so your banner stays as it is".into(),
                color::YELLOW,
            );
        }
        let own = match self
            .load_banner_file()
            .and_then(|own| self.check_banner(&own).map(|()| own))
        {
            Ok(own) => own,
            Err(e) => return (e, color::YELLOW),
        };
        self.own_banner_unsaved = false;
        self.own_seq_sent = false;
        self.banner_warning = None;
        self.own_banner = Some(own.clone());
        let sent = self.offer_banner(own);
        // The editor shows the file's banner.
        self.open_banner_editor();
        let text = match sent {
            Ok(true) => {
                "Banner sent from its file. A zone shows it once you are in a ship, if it \
                 allows banners"
            }
            Ok(false) => {
                "Banner loaded from its file. It goes to this zone once you are a spectator"
            }
            Err(_) => "Banner loaded from its file. It goes to each zone you join",
        };
        (text.into(), color::GREEN)
    }

    /// Says the answer to a save in chat and on the editor's status line,
    /// with the save's warning (team colours) after it on the status line,
    /// so a later answer doesn't hide it. The warning goes to chat once, as
    /// the save is made.
    fn tell_save(&mut self, text: String, colour: u32) {
        self.message(text.clone(), colour);
        let fresh = self.banner_to_save.is_some();
        let warning = self.banner_warning.clone();
        if let Some(w) = &warning
            && fresh
        {
            self.message(w.clone(), color::YELLOW);
        }
        if let Some(editor) = self.banner_editor.as_mut() {
            match warning {
                Some(w) if colour != color::RED => {
                    editor.tell(format!("{text}. {w}"), color::YELLOW)
                }
                _ => editor.tell(text, colour),
            }
        }
    }

    /// The banner file was written but the settings file wasn't (`e` says
    /// why): told to the player, as the next run won't send the new file.
    pub fn settings_not_written(&mut self, e: &str) {
        self.tell_banner(
            format!(
                "Couldn't write the settings file ({e}), so {OWN_BANNER_FILE} isn't your \
                 banner for the next run"
            ),
            color::RED,
        );
    }

    /// The editor saved `seq`: it becomes your banner, goes to the zone now
    /// (or, for a zone that takes only still banners, once you are a
    /// spectator), and is left for the app to keep
    /// ([`Sandbox::banner_to_save`]). It counts as saved in the editor once
    /// the app has written it ([`Sandbox::write_own_banner`]). The answer is
    /// a sentence for the player. A zone that refuses the change (one sooner
    /// than its limit allows) says so in chat itself.
    fn keep_own_banner(&mut self, seq: Sequence) -> (String, u32) {
        self.banner_hold = seq.hold;
        self.banner_to_save = Some(seq.clone());
        self.own_banner_unsaved = true;
        self.banner_cut_noted = false;
        self.own_seq_sent = false;
        let first = seq.frames[0];
        let (hold, frames) = (seq.hold, seq.frames.clone());
        self.own_banner = Some(seq);
        let spectating = self.spectating;
        let Some(net) = self.net.as_mut().filter(|n| !n.is_replay()) else {
            return ("It goes to each zone you join".into(), color::GREEN);
        };
        let still = !net.session.animated_banners()
            || net.session.banner_options().is_some_and(|o| !o.animated);
        if still && !spectating {
            self.banner_due = true;
            return (
                "This zone shows banners still: your first frame goes to it once you are a \
                 spectator"
                    .into(),
                color::GREEN,
            );
        }
        if still {
            // Frame 0 is the classic banner, which every zone takes.
            net.session.set_banner(&first);
            let text = if frames.len() > 1 {
                "Sent to the zone. It shows banners still, so it shows your first frame"
            } else {
                "Sent to the zone"
            };
            return (text.into(), color::GREEN);
        }
        if net.session.set_banner_seq(hold, &frames) {
            self.own_seq_sent = true;
            (
                "Sent to the zone. If it refuses a change this soon, it says so here".into(),
                color::GREEN,
            )
        } else {
            (
                "Your banner couldn't be sent to this zone".into(),
                color::YELLOW,
            )
        }
    }

    /// Keeps `seq` as [`OWN_BANNER_FILE`] in `dir`, the settings folder, and
    /// makes it the banner file the game sends; the editor then counts it
    /// as saved. Returns the file. With no folder (`None`) the banner lasts
    /// until the game is closed, and each arena gets it from memory. A
    /// failed write is told to the player and leaves the editor unsaved, the
    /// old file as it was, and arenas getting the new banner from memory.
    pub fn write_own_banner(&mut self, seq: &Sequence, dir: Option<&Path>) -> Option<PathBuf> {
        let Some(dir) = dir else {
            if let Some(editor) = self.banner_editor.as_mut() {
                editor.saved(seq);
            }
            self.tell_save(
                "There's no settings folder, so your banner is kept until you close the game"
                    .into(),
                color::YELLOW,
            );
            return None;
        };
        let Some(palette) = self.art.banner_palette.as_deref() else {
            self.tell_banner(NO_PALETTE.into(), color::YELLOW);
            return None;
        };
        let path = dir.join(OWN_BANNER_FILE);
        match banner_profile::save(&path, seq, palette) {
            Ok(()) => {
                self.banner_file = Some(path.clone());
                self.own_banner_unsaved = false;
                if let Some(editor) = self.banner_editor.as_mut() {
                    editor.saved(seq);
                }
                self.tell_save(format!("Banner saved as {OWN_BANNER_FILE}"), color::GREEN);
                Some(path)
            }
            Err(e) => {
                self.tell_save(e, color::RED);
                None
            }
        }
    }

    /// `seq` is your banner, newer than the file and not in one (made on
    /// the start-up screen, say, with no settings folder): each arena gets
    /// it, as one the editor saved here that couldn't be written.
    /// `banner_hold` stays the file's, for L to load it with.
    pub fn hold_unsaved_banner(&mut self, seq: Sequence) {
        self.own_banner = Some(seq);
        self.own_banner_unsaved = true;
    }

    /// Your banner, while it is newer than the file: for the start-up
    /// screen and the next game to keep.
    pub fn unsaved_banner(&self) -> Option<Sequence> {
        self.own_banner.clone().filter(|_| self.own_banner_unsaved)
    }

    /// Draws the editor over everything else, while it is up. Its preview
    /// holds still where banners don't animate.
    pub(super) fn draw_banner_editor(&mut self, c: &Canvas, r: &mut Renderer) {
        let cursor = self.pointer_at;
        let t_ms = (f64::from(self.clock) * 1000.0) as u64;
        let animate = banner_seq::PlayerOptions::from_display(&self.display).animate;
        if let Some(editor) = self.banner_editor.as_mut() {
            editor.draw(c, r, cursor, t_ms, animate);
        }
    }
}

#[cfg(test)]
mod tests {
    use oss_proto::Packet;
    use oss_proto::ext::banners::{BannerSeqSet, Part};
    use oss_proto::ext::{self, Capabilities, CapsAck, Frame, Message, Via};
    use winit::keyboard::KeyCode;

    use super::OWN_BANNER_FILE;
    use crate::game::banner_profile;
    use crate::game::banner_seq::{DEFAULT_HOLD, Frame as Pixels, Sequence};
    use crate::game::input::{InputState, Stroke};
    use crate::game::sandbox::Sandbox;

    /// A zone on the other end of the session: it logs the player in,
    /// grants `animated_banners` if asked to, and keeps what the player
    /// sends as their banner. Each `BANNER_SEQ_SET` after the first is
    /// refused, in chat, as a zone does a change sooner than its limit.
    struct Zone {
        server: oss_net::Server<u8>,
        animated: bool,
        parts: Vec<Part>,
        classic: Vec<Pixels>,
        refusal: Option<&'static str>,
    }

    impl Zone {
        fn new(animated: bool) -> Self {
            let mut server = oss_net::Server::new(oss_net::Config::server());
            server.add_acceptor(Box::new(oss_net::VieAcceptor::default()));
            Zone {
                server,
                animated,
                parts: Vec::new(),
                classic: Vec::new(),
                refusal: None,
            }
        }

        fn send(&mut self, packet: &impl Packet) {
            let mut out = Vec::new();
            packet.encode(&mut out);
            self.server.send(&0, &out, true);
        }

        fn handle(&mut self, pkt: &[u8]) {
            if pkt.first() == Some(&ext::TYPE) {
                match Frame::decode(pkt, Via::DATAGRAM)
                    .expect("a valid frame")
                    .message
                {
                    Message::Caps(_) if self.animated => {
                        let ack = Frame::control(Message::CapsAck(CapsAck {
                            ext_protocol: ext::PROTO,
                            caps: Capabilities {
                                animated_banners: true,
                                ..Capabilities::default()
                            },
                            packs: Vec::new(),
                        }))
                        .encode(Via::DATAGRAM)
                        .unwrap();
                        self.server.send(&0, &ack, true);
                    }
                    Message::BannerSeqSet(body) => match BannerSeqSet::decode(&body) {
                        Ok(BannerSeqSet::Part(p)) => {
                            let version = self.parts.first().map(|f| f.version);
                            if version.is_some_and(|v| v != p.version) {
                                let text = "You may change your banner again in 25 seconds";
                                self.refusal = Some(text);
                                self.send(&oss_proto::s2c::S2CChat(oss_proto::s2c::ChatBody {
                                    kind: oss_proto::common::chat_type::ARENA,
                                    sound: 0,
                                    pid: -1,
                                    text: text.as_bytes().to_vec(),
                                }));
                            } else {
                                self.parts.push(p);
                            }
                        }
                        other => panic!("{other:?}"),
                    },
                    _ => {}
                }
                return;
            }
            match oss_proto::C2SPacket::decode(pkt) {
                Ok(oss_proto::C2SPacket::Login(_) | oss_proto::C2SPacket::ContLogin(_)) => {
                    self.send(&oss_proto::s2c::LoginResponse {
                        code: 0,
                        server_version: 134,
                        ..Default::default()
                    });
                }
                Ok(oss_proto::C2SPacket::SetBanner(b)) => self.classic.push(b.banner.0),
                _ => {}
            }
        }

        /// The sequence the parts received make up: its hold and frames.
        fn sequence(&self) -> (u8, Vec<Pixels>) {
            let mut parts = self.parts.clone();
            parts.sort_by_key(|p| p.first);
            let hold = parts.first().map_or(0, |p| p.hold);
            let count = parts.first().map_or(0, |p| p.count);
            let frames: Vec<Pixels> = parts.into_iter().flat_map(|p| p.frames).collect();
            assert_eq!(frames.len(), usize::from(count), "every part came");
            (hold, frames)
        }
    }

    /// Runs the session against `zone` for `ms` simulated milliseconds.
    fn pump(s: &mut Sandbox, zone: &mut Zone, now: &mut u64, ms: u64) {
        let session = &mut s.net.as_mut().unwrap().session;
        let end = *now + ms;
        while *now < end {
            *now += 10;
            session.tick(*now);
            session.flush(*now);
            zone.server.tick(*now);
            while let Some(d) = session.poll_transmit() {
                zone.server.handle_datagram(*now, 0, &d);
            }
            while let Some((_, e)) = zone.server.poll_event() {
                if let oss_net::Event::Packet(p) = e {
                    zone.handle(&p);
                }
            }
            while let Some((_, d)) = zone.server.poll_transmit() {
                session.handle_datagram(*now, &d);
            }
        }
    }

    /// A sandbox logged in to `zone`, with a palette whose colours 5 and 6
    /// are two close reds, and a settings file in its own folder.
    fn logged_in(zone: &mut Zone, now: &mut u64, tag: &str) -> (Sandbox, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "oss-banner-editor-{tag}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.ini"), "[video]\nscale = 2\n").unwrap();
        let mut palette = [[0u8; 3]; 256];
        palette[5] = [200, 10, 10];
        palette[6] = [190, 20, 20];
        let mut s = Sandbox::for_test();
        s.art.banner_palette = Some(Box::new(palette));
        let cfg = oss_session::SessionConfig {
            name: "tester".into(),
            ..Default::default()
        };
        let session = oss_session::Session::new(cfg, 0, 1);
        s.net = Some(crate::game::online::Online::detached(session));
        pump(&mut s, zone, now, 2_000);
        (s, dir)
    }

    fn press(s: &mut Sandbox, input: &mut InputState, key: KeyCode, c: Option<char>) {
        let stroke = Stroke::press(key);
        input.press(match c {
            Some(c) => stroke.typing(c),
            None => stroke,
        });
        s.update(input);
        input.release(key);
    }

    /// Esc, then B, then paints two frames and saves with Ctrl+S, as a
    /// player would.
    fn make_two_frames(s: &mut Sandbox, input: &mut InputState) {
        press(s, input, KeyCode::Escape, None);
        assert!(s.menu, "Esc opens the menu");
        press(s, input, KeyCode::KeyB, Some('b'));
        assert!(!s.menu);
        assert!(s.banner_editor.is_some(), "B opens the editor");
        colour_to(s, input, 5);
        press(s, input, KeyCode::Space, Some(' '));
        press(s, input, KeyCode::KeyN, Some('n'));
        press(s, input, KeyCode::Period, Some('.'));
        press(s, input, KeyCode::Space, Some(' '));
        input.press(Stroke::press(KeyCode::ControlLeft));
        press(s, input, KeyCode::KeyS, None);
        input.release(KeyCode::ControlLeft);
    }

    /// Steps the editor's colour on with `.` to `index`.
    fn colour_to(s: &mut Sandbox, input: &mut InputState, index: u8) {
        for _ in 0..256 {
            if s.banner_editor.as_ref().unwrap().colour() == index {
                return;
            }
            press(s, input, KeyCode::Period, Some('.'));
        }
        panic!("no colour {index}");
    }

    fn shown(s: &Sandbox) -> Vec<String> {
        s.chat
            .lines(400, 100)
            .iter()
            .map(|l| l.text.clone())
            .collect()
    }

    /// `index` at pixel 0 of an otherwise see-through frame.
    fn dot(index: u8) -> Pixels {
        let mut f = [0u8; 96];
        f[0] = index;
        f
    }

    /// Ctrl+S in the editor.
    fn save(s: &mut Sandbox, input: &mut InputState) {
        input.press(Stroke::press(KeyCode::ControlLeft));
        press(s, input, KeyCode::KeyS, None);
        input.release(KeyCode::ControlLeft);
    }

    /// The whole path: Esc+B opens the editor, two frames are painted and
    /// saved, the zone receives them as `BANNER_SEQ_SET` parts, the app
    /// keeps them as [`OWN_BANNER_FILE`] beside the settings file with
    /// `[profile] banner` naming it, the editor then counts them saved, and
    /// the next save, refused by the zone as too soon, shows the zone's
    /// answer in chat.
    #[test]
    fn esc_b_paint_save_reaches_the_zone_and_the_settings() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "e2e");
        assert!(
            s.net.as_ref().unwrap().session.animated_banners(),
            "the zone granted animated banners"
        );
        let settings = dir.join("settings.ini");
        let args = ["--config", settings.to_str().unwrap()];
        let mut o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .unwrap()
            .unwrap();

        let mut input = InputState::default();
        make_two_frames(&mut s, &mut input);
        assert!(
            shown(&s).iter().any(|l| l.contains("Sent to the zone")),
            "{:?}",
            shown(&s)
        );
        assert!(
            s.banner_editor.as_ref().unwrap().changed(),
            "not saved until the file is written"
        );
        pump(&mut s, &mut zone, &mut now, 1_000);
        let (first, second) = (dot(5), dot(6));
        assert_eq!(zone.sequence(), (DEFAULT_HOLD, vec![first, second]));
        assert!(zone.classic.is_empty(), "no classic banner as well");

        assert!(!crate::app::settle_display(&mut o, &mut s), "not leaving");
        let file = dir.join(OWN_BANNER_FILE);
        let palette = *s.art.banner_palette.clone().unwrap();
        let kept = banner_profile::decode_own(&std::fs::read(&file).unwrap(), &palette);
        assert_eq!(kept, Some(vec![first, second]));
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(
            text.contains(&format!("banner = {OWN_BANNER_FILE}")),
            "{text}"
        );
        assert!(
            text.contains(&format!("banner_hold = {DEFAULT_HOLD}")),
            "{text}"
        );
        assert!(text.contains("scale = 2"), "the rest kept: {text}");
        assert_eq!(s.banner_file.as_deref(), Some(file.as_path()));
        assert!(!s.banner_editor.as_ref().unwrap().changed(), "saved now");
        assert!(
            shown(&s).iter().any(|l| l.contains("Banner saved as")),
            "{:?}",
            shown(&s)
        );

        // A second change at once: the zone refuses it, and says so.
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        save(&mut s, &mut input);
        pump(&mut s, &mut zone, &mut now, 1_000);
        let refusal = zone.refusal.expect("the zone refused the second change");
        s.update(&mut input);
        assert!(
            shown(&s).iter().any(|l| l.contains(refusal)),
            "{:?}",
            shown(&s)
        );
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A save whose file can't be written says why, leaves the editor
    /// unsaved (so Esc warns), keeps the old file as the setting, and the
    /// next arena gets the new banner, not the old file's.
    #[test]
    fn a_failed_write_keeps_the_new_banner() {
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "fail");
        s.spectating = true;
        let old = dir.join("old.png");
        let palette = *s.art.banner_palette.clone().unwrap();
        banner_profile::save(&old, &Sequence::new(30, vec![dot(6)]).unwrap(), &palette).unwrap();
        s.banner_file = Some(old.clone());
        // A picture the editor didn't make where it saves: never replaced.
        let theirs = image_png(&dir.join(OWN_BANNER_FILE));
        let mut input = InputState::default();
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        colour_to(&mut s, &mut input, 5);
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        save(&mut s, &mut input);
        let seq = s.banner_to_save.take().expect("left to keep");
        assert_eq!(s.write_own_banner(&seq, Some(&dir)), None);
        assert_eq!(std::fs::read(dir.join(OWN_BANNER_FILE)).unwrap(), theirs);
        assert_eq!(s.banner_file.as_deref(), Some(old.as_path()));
        let editor = s.banner_editor.as_ref().unwrap();
        assert!(editor.changed(), "still unsaved");
        assert!(editor.status().is_some_and(|t| t.contains("didn't make")));
        press(&mut s, &mut input, KeyCode::Escape, None);
        assert!(s.banner_editor.is_some(), "Esc warns first");

        pump(&mut s, &mut zone, &mut now, 500);
        zone.classic.clear();
        s.banner_for_new_arena();
        pump(&mut s, &mut zone, &mut now, 500);
        assert_eq!(
            zone.classic,
            vec![dot(5)],
            "the new banner, not the old file"
        );

        // Closed and opened again, the banner still counts as unsaved: one
        // L warns, rather than loading the old file over it.
        press(&mut s, &mut input, KeyCode::Escape, None);
        assert!(s.banner_editor.is_none(), "the second Esc closes");
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        let editor = s.banner_editor.as_ref().expect("open again");
        assert!(editor.changed(), "still unsaved");
        press(&mut s, &mut input, KeyCode::KeyL, Some('l'));
        let editor = s.banner_editor.as_ref().unwrap();
        assert!(
            editor.status().is_some_and(|t| t.contains("L again")),
            "{:?}",
            editor.status()
        );
        assert_eq!(editor.sequence().frames, vec![dot(5)], "not the old file");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// An indexed PNG the editor didn't make, written at `path`.
    fn image_png(path: &std::path::Path) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 12, 8);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(vec![0u8; 768]);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[1u8; 96]).unwrap();
        w.finish().unwrap();
        std::fs::write(path, &out).unwrap();
        out
    }

    /// With no settings folder the banner is kept in memory, counts as
    /// saved, and each new arena still gets it.
    #[test]
    fn without_a_settings_folder_arenas_still_get_it() {
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "nofolder");
        s.spectating = true;
        let mut input = InputState::default();
        make_two_frames(&mut s, &mut input);
        let seq = s.banner_to_save.take().expect("left to keep");
        assert_eq!(s.write_own_banner(&seq, None), None);
        assert!(!s.banner_editor.as_ref().unwrap().changed());
        assert!(s.banner_file.is_none());
        pump(&mut s, &mut zone, &mut now, 500);
        assert_eq!(zone.classic, vec![dot(5)], "sent on saving");
        zone.classic.clear();
        s.banner_for_new_arena();
        pump(&mut s, &mut zone, &mut now, 500);
        assert_eq!(zone.classic, vec![dot(5)], "and to the next arena");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// The start-up screen's editor, then a game handed the banner as the
    /// app hands it ([`crate::game::banner_front::hand_banner`]), entering
    /// an arena: what reaches the zone.
    fn saved_on_the_start_screen(no_folder: bool, tag: &str) -> (u8, Vec<Pixels>) {
        use crate::game::banner_front::{FrontBanner, hand_banner};
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, tag);
        let settings = dir.join("settings.ini");
        let args = ["--config", settings.to_str().unwrap()];
        let mut o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .unwrap()
            .unwrap();
        if no_folder {
            o.settings_path = None;
        }
        let palette = *s.art.banner_palette.clone().unwrap();
        let mut held = None;
        let mut front = FrontBanner::open(&palette, &o, None);
        let ed = &mut front.editor;
        while ed.colour() != 5 {
            ed.input(&[Stroke::press(KeyCode::Period).typing('.')], false, false);
        }
        ed.input(&[Stroke::press(KeyCode::Space).typing(' ')], false, false);
        let action = ed.input(&[Stroke::press(KeyCode::KeyS)], false, true);
        front.act(action, &mut o, &mut held);
        assert_eq!(held.is_some(), no_folder, "held only without a folder");
        assert_eq!(o.banner.is_some(), !no_folder, "in the settings with one");

        // The next game: nothing went before, and the arena gets it.
        pump(&mut s, &mut zone, &mut now, 500);
        assert!(zone.parts.is_empty() && zone.classic.is_empty());
        hand_banner(&o, held.as_ref(), &mut s);
        s.spectating = true;
        s.banner_for_new_arena();
        // Offered once the zone's own copy has had time to arrive.
        assert!(s.own_seq_wait, "offered after the wait");
        s.own_seq_wait = false;
        s.offer_own_banner();
        pump(&mut s, &mut zone, &mut now, 1_000);
        std::fs::remove_dir_all(&dir).ok();
        zone.sequence()
    }

    /// Saved on the start-up screen with no zone, the banner goes to the
    /// next zone joined, from its file.
    #[test]
    fn a_start_screen_banner_goes_on_the_next_join() {
        let sent = saved_on_the_start_screen(false, "front");
        assert_eq!(sent, (DEFAULT_HOLD, vec![dot(5)]));
    }

    /// With no settings folder it is held for the run, and still goes.
    #[test]
    fn a_held_start_screen_banner_goes_on_the_next_join() {
        let sent = saved_on_the_start_screen(true, "front-held");
        assert_eq!(sent, (DEFAULT_HOLD, vec![dot(5)]));
    }

    /// A game hands back a banner it couldn't write, for the start-up
    /// screen and the next game; one it wrote, it doesn't.
    #[test]
    fn a_game_hands_back_an_unsaved_banner() {
        let mut s = Sandbox::for_test();
        assert_eq!(s.unsaved_banner(), None);
        let seq = Sequence {
            hold: DEFAULT_HOLD,
            frames: vec![dot(5)],
        };
        s.hold_unsaved_banner(seq.clone());
        assert_eq!(s.unsaved_banner(), Some(seq));
        s.own_banner_unsaved = false;
        assert_eq!(s.unsaved_banner(), None);
    }

    /// A zone that shows banners still gets the first frame as the classic
    /// banner (C2S `0x19`) and the player is told so; saved while in a ship,
    /// it goes once they are a spectator, as a zone takes it only then.
    #[test]
    fn a_still_zone_gets_the_first_frame() {
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "still");
        assert!(!s.net.as_ref().unwrap().session.animated_banners());
        s.spectating = true;
        let mut input = InputState::default();
        make_two_frames(&mut s, &mut input);
        pump(&mut s, &mut zone, &mut now, 1_000);
        assert_eq!(zone.classic, vec![dot(5)]);
        assert!(zone.parts.is_empty());
        assert!(
            shown(&s)
                .iter()
                .any(|l| l.contains("shows your first frame")),
            "{:?}",
            shown(&s)
        );

        zone.classic.clear();
        s.spectating = false;
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        save(&mut s, &mut input);
        pump(&mut s, &mut zone, &mut now, 500);
        assert!(zone.classic.is_empty(), "not from a ship");
        assert!(
            shown(&s)
                .iter()
                .any(|l| l.contains("once you are a spectator")),
            "{:?}",
            shown(&s)
        );
        s.spectating = true;
        s.send_banner_if_due();
        pump(&mut s, &mut zone, &mut now, 500);
        assert_eq!(zone.classic.len(), 1, "sent on going to spectator");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// oss-client#638, banners "A player's own sequence from a personal
    /// pack": Esc+B, then B in the editor, loads a banner from a personal
    /// pack read from the folder, running or not and with no zone grant;
    /// Ctrl+S sends it as the player's own sequence, its frames and hold,
    /// as a drawing goes. Nothing about the pack goes.
    #[test]
    fn a_personal_pack_banner_goes_as_the_own_sequence() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "from-pack");
        let pack = crate::game::banner_editor::tests::pack_with_banner("Mine", "star", true);
        s.personal_packs.push(("mine.zip".into(), pack));
        let mut input = InputState::default();
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        let editor = s.banner_editor.as_ref().expect("B opens the editor");
        assert_eq!(editor.status(), None, "the B that opens it loads nothing");
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        let editor = s.banner_editor.as_ref().expect("up");
        assert!(
            editor
                .status()
                .is_some_and(|t| t.starts_with("star from Mine"))
        );
        save(&mut s, &mut input);
        pump(&mut s, &mut zone, &mut now, 1_000);
        let frames: Vec<Pixels> = (1..=3).map(|i| [i; 96]).collect();
        assert_eq!(zone.sequence(), (30, frames));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A flashing banner is not saved or sent, and the editor stays up.
    #[test]
    fn a_flashing_banner_goes_nowhere() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "flash");
        let mut palette = [[0u8; 3]; 256];
        palette[5] = [255, 255, 255];
        s.art.banner_palette = Some(Box::new(palette));
        let mut input = InputState::default();
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        // Frame 1 white, frame 2 dark, at the shortest hold: 50 swings a second.
        colour_to(&mut s, &mut input, 5);
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        press(&mut s, &mut input, KeyCode::KeyN, Some('n'));
        press(&mut s, &mut input, KeyCode::Comma, Some(','));
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        for _ in 0..3 {
            press(&mut s, &mut input, KeyCode::BracketLeft, Some('['));
        }
        save(&mut s, &mut input);
        pump(&mut s, &mut zone, &mut now, 1_000);
        assert!(zone.parts.is_empty(), "nothing sent");
        assert!(s.banner_to_save.is_none(), "nothing to keep");
        let editor = s.banner_editor.as_ref().expect("still up");
        assert!(editor.status().is_some_and(|t| t.contains("flash")));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A flashing strip in the banner file is refused when L sends it, and
    /// on entering an arena: it never reaches the zone.
    #[test]
    fn a_flashing_file_is_not_sent() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "flashfile");
        s.spectating = true;
        let mut palette = [[0u8; 3]; 256];
        palette[5] = [255, 255, 255];
        palette[4] = [1, 1, 1];
        s.art.banner_palette = Some(Box::new(palette));
        let file = dir.join("strobe.png");
        let strobe = Sequence::new(10, vec![dot(5), dot(4)]).unwrap();
        banner_profile::save(&file, &strobe, &palette).unwrap();
        s.banner_file = Some(file);
        s.banner_hold = 10;
        let mut input = InputState::default();
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        press(&mut s, &mut input, KeyCode::KeyL, Some('l'));
        assert!(
            shown(&s).iter().any(|l| l.contains("wasn't sent")),
            "{:?}",
            shown(&s)
        );
        s.banner_for_new_arena();
        pump(&mut s, &mut zone, &mut now, 4_000);
        assert!(zone.parts.is_empty(), "nothing sent");
        assert!(zone.classic.is_empty());
        std::fs::remove_dir_all(&dir).ok();
    }

    /// In a browser (no settings folder) a saved banner stays your banner
    /// after L, which has no file to load; and after a failed write, an L
    /// on a file that is refused (flashing) leaves the new banner too. Each
    /// new arena still gets it.
    #[test]
    fn l_keeps_a_banner_not_in_a_file() {
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "lkeep");
        s.spectating = true;
        let mut input = InputState::default();
        make_two_frames(&mut s, &mut input);
        let seq = s.banner_to_save.take().expect("left to keep");
        assert_eq!(s.write_own_banner(&seq, None), None);
        press(&mut s, &mut input, KeyCode::KeyL, Some('l'));
        assert!(
            shown(&s).iter().any(|l| l.contains("stays as it is")),
            "{:?}",
            shown(&s)
        );
        pump(&mut s, &mut zone, &mut now, 500);
        zone.classic.clear();
        s.banner_for_new_arena();
        pump(&mut s, &mut zone, &mut now, 500);
        assert_eq!(zone.classic, vec![dot(5)], "the next arena still gets it");

        // A file that flashes, after a write that failed: L refuses it and
        // the new banner stays.
        let mut palette = *s.art.banner_palette.clone().unwrap();
        palette[4] = [255, 255, 255];
        palette[3] = [1, 1, 1];
        s.art.banner_palette = Some(Box::new(palette));
        let file = dir.join("strobe.png");
        let strobe = Sequence::new(10, vec![dot(4), dot(3)]).unwrap();
        banner_profile::save(&file, &strobe, &palette).unwrap();
        s.banner_file = Some(file);
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        save(&mut s, &mut input);
        s.banner_to_save.take().expect("left to keep");
        // Unsaved: the first L warns, the second loads.
        press(&mut s, &mut input, KeyCode::KeyL, Some('l'));
        press(&mut s, &mut input, KeyCode::KeyL, Some('l'));
        assert!(
            shown(&s).iter().any(|l| l.contains("wasn't sent")),
            "{:?}",
            shown(&s)
        );
        pump(&mut s, &mut zone, &mut now, 500);
        zone.classic.clear();
        s.banner_for_new_arena();
        pump(&mut s, &mut zone, &mut now, 500);
        assert_eq!(zone.classic, vec![dot(5)], "still the new banner");
        std::fs::remove_dir_all(&dir).ok();
    }

    /// A banner much of whose colour is team yellow saves with a warning:
    /// it goes to chat once, and stays on the editor's status line with each
    /// answer to the save, the app's "saved" too.
    #[test]
    fn the_team_colour_warning_shows() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "team");
        let mut palette = *s.art.banner_palette.clone().unwrap();
        palette[7] = [255, 240, 0];
        s.art.banner_palette = Some(Box::new(palette));
        let settings = dir.join("settings.ini");
        let args = ["--config", settings.to_str().unwrap()];
        let mut o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .unwrap()
            .unwrap();
        let mut input = InputState::default();
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        colour_to(&mut s, &mut input, 7);
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        save(&mut s, &mut input);
        let status = |s: &Sandbox| {
            s.banner_editor
                .as_ref()
                .unwrap()
                .status()
                .unwrap_or_default()
                .to_string()
        };
        assert!(status(&s).contains("Sent to the zone"), "{}", status(&s));
        assert!(status(&s).contains("team names"), "{}", status(&s));
        crate::app::settle_display(&mut o, &mut s);
        assert!(status(&s).contains("Banner saved as"), "{}", status(&s));
        assert!(status(&s).contains("team names"), "{}", status(&s));
        let warned = shown(&s)
            .iter()
            .filter(|l| l.contains("team names"))
            .count();
        assert_eq!(warned, 1, "{:?}", shown(&s));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// When the banner file can't be written, the settings keep the old
    /// file and its hold; when the banner is written but the settings file
    /// can't be, the player is told, not "saved".
    #[test]
    fn the_settings_follow_the_file() {
        let mut zone = Zone::new(true);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "follow");
        let settings = dir.join("settings.ini");
        let args = ["--config", settings.to_str().unwrap()];
        let mut o = crate::cli::options(args.iter().map(|s| s.to_string()))
            .unwrap()
            .unwrap();
        let hold = o.saved.banner_hold;
        let run_hold = o.banner_hold;
        let theirs = image_png(&dir.join(OWN_BANNER_FILE));
        let mut input = InputState::default();
        press(&mut s, &mut input, KeyCode::Escape, None);
        press(&mut s, &mut input, KeyCode::KeyB, Some('b'));
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        press(&mut s, &mut input, KeyCode::BracketRight, Some(']'));
        save(&mut s, &mut input);
        crate::app::settle_display(&mut o, &mut s);
        assert_eq!(std::fs::read(dir.join(OWN_BANNER_FILE)).unwrap(), theirs);
        assert_eq!(o.saved.banner_hold, hold, "the old file's hold");
        assert_eq!(o.banner_hold, run_hold, "this run's too");
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(
            !text.contains(&format!("banner_hold = {}", hold + 10)),
            "{text}"
        );

        // Now the banner can be written, but the settings file can't.
        std::fs::remove_file(dir.join(OWN_BANNER_FILE)).unwrap();
        let mut perms = std::fs::metadata(&settings).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&settings, perms.clone()).unwrap();
        save(&mut s, &mut input);
        crate::app::settle_display(&mut o, &mut s);
        assert!(dir.join(OWN_BANNER_FILE).exists());
        assert!(
            shown(&s)
                .iter()
                .any(|l| l.contains("Couldn't write the settings file")),
            "{:?}",
            shown(&s)
        );
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(&settings, perms).ok();
        std::fs::remove_dir_all(&dir).ok();
    }
}
