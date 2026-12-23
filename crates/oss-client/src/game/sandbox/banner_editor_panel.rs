//! The banner editor in the game: Esc+B opens it, it takes the keys and the
//! pointer while it is up, and a save keeps your banner and sends it to the
//! zone. The editor itself is [`crate::game::banner_editor`]; keeping the
//! saved file in the settings folder is the app's
//! ([`Sandbox::banner_to_save`], [`Sandbox::write_own_banner`]).

use std::path::{Path, PathBuf};

use super::Sandbox;
use crate::game::banner_editor::{Action, BannerEditor};
use crate::game::banner_profile;
use crate::game::banner_seq::{MAX_FRAMES, Sequence};
use crate::game::input::Stroke;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// The file the editor saves your banner to, beside the settings file. It is
/// what `[profile] banner` names after a save.
pub const OWN_BANNER_FILE: &str = "banner.png";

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
        if let Some(e) = problem {
            editor.tell(e, color::YELLOW);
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

    /// A click while the editor is up: it has the pointer.
    pub(super) fn banner_editor_click(&mut self, x: f32, y: f32) {
        let Some(editor) = self.banner_editor.as_mut() else {
            return;
        };
        let action = editor.click(x, y);
        self.banner_editor_act(action);
    }

    /// Carries out what the editor asked.
    fn banner_editor_act(&mut self, action: Action) {
        match action {
            Action::None => {}
            Action::Close => self.banner_editor = None,
            Action::Save(seq) => {
                let (text, colour) = self.keep_own_banner(seq.clone());
                self.message(text.clone(), colour);
                if let Some(editor) = self.banner_editor.as_mut() {
                    editor.saved(&seq);
                    editor.tell(text, colour);
                }
            }
            Action::LoadFile => {
                // Chosen now, so offered to this zone even if one went before.
                self.own_seq_sent = false;
                let (text, colour) = match self.send_banner() {
                    Ok(()) => {
                        // The editor shows what was sent.
                        self.open_banner_editor();
                        (
                            "Banner sent from its file. A zone shows it once you are in a ship, \
                             if it allows banners"
                                .to_string(),
                            color::GREEN,
                        )
                    }
                    Err(e) => (e, color::YELLOW),
                };
                self.message(text.clone(), colour);
                if let Some(editor) = self.banner_editor.as_mut() {
                    editor.tell(text, colour);
                }
            }
        }
    }

    /// The editor saved `seq`: it becomes your banner, goes to the zone now,
    /// and is left for the app to keep ([`Sandbox::banner_to_save`]). The
    /// answer is a sentence for the player. A zone that refuses the change
    /// (one sooner than its limit allows) says so in chat itself.
    fn keep_own_banner(&mut self, seq: Sequence) -> (String, u32) {
        self.banner_hold = seq.hold;
        self.banner_to_save = Some(seq.clone());
        self.banner_cut_noted = false;
        self.own_seq_sent = false;
        let first = seq.frames[0];
        let (hold, frames) = (seq.hold, seq.frames.clone());
        self.own_banner = Some(seq);
        let Some(net) = self.net.as_mut().filter(|n| !n.is_replay()) else {
            return (
                "Banner saved. It goes to each zone you join".into(),
                color::GREEN,
            );
        };
        let still = !net.session.animated_banners()
            || net.session.banner_options().is_some_and(|o| !o.animated);
        if still {
            // Frame 0 is the classic banner, which every zone takes.
            net.session.set_banner(&first);
            let text = if frames.len() > 1 {
                "Banner saved and sent. This zone shows banners still, so it shows your first frame"
            } else {
                "Banner saved and sent"
            };
            return (text.into(), color::GREEN);
        }
        if net.session.set_banner_seq(hold, &frames) {
            self.own_seq_sent = true;
            (
                "Banner saved and sent. If the zone refuses a change this soon, it says so here"
                    .into(),
                color::GREEN,
            )
        } else {
            (
                "Banner saved, but it couldn't be sent to this zone".into(),
                color::YELLOW,
            )
        }
    }

    /// Keeps `seq` as [`OWN_BANNER_FILE`] in `dir`, the settings folder, and
    /// makes it the banner file the game sends. Returns the file, or `None`
    /// with no folder (the banner then lasts until the game is closed); a
    /// failure is told to the player and leaves the old file as it was.
    pub fn write_own_banner(&mut self, seq: &Sequence, dir: Option<&Path>) -> Option<PathBuf> {
        let Some(dir) = dir else {
            self.message(
                "There's no settings folder, so your banner is kept until you close the game",
                color::YELLOW,
            );
            return None;
        };
        let Some(palette) = self.art.banner_palette.as_deref() else {
            self.message(NO_PALETTE, color::YELLOW);
            return None;
        };
        let path = dir.join(OWN_BANNER_FILE);
        match banner_profile::save(&path, seq, palette) {
            Ok(()) => {
                self.banner_file = Some(path.clone());
                Some(path)
            }
            Err(e) => {
                self.message(e, color::YELLOW);
                None
            }
        }
    }

    /// Draws the editor over everything else, while it is up.
    pub(super) fn draw_banner_editor(&mut self, c: &Canvas, r: &mut Renderer) {
        let cursor = self.pointer_at;
        let t_ms = (f64::from(self.clock) * 1000.0) as u64;
        if let Some(editor) = self.banner_editor.as_mut() {
            editor.draw(c, r, cursor, t_ms);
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
    use crate::game::banner_seq::{DEFAULT_HOLD, Frame as Pixels};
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
        for _ in 0..4 {
            press(s, input, KeyCode::Period, Some('.'));
        }
        press(s, input, KeyCode::Space, Some(' '));
        press(s, input, KeyCode::KeyN, Some('n'));
        press(s, input, KeyCode::Period, Some('.'));
        press(s, input, KeyCode::Space, Some(' '));
        input.press(Stroke::press(KeyCode::ControlLeft));
        press(s, input, KeyCode::KeyS, None);
        input.release(KeyCode::ControlLeft);
    }

    fn shown(s: &Sandbox) -> Vec<String> {
        s.chat
            .lines(400, 100)
            .iter()
            .map(|l| l.text.clone())
            .collect()
    }

    /// The whole path: Esc+B opens the editor, two frames are painted and
    /// saved, the zone receives them as `BANNER_SEQ_SET` parts, the app
    /// keeps them as `banner.png` beside the settings file with
    /// `[profile] banner` naming it, and the next save, refused by the zone
    /// as too soon, shows the zone's answer in chat.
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
            shown(&s)
                .iter()
                .any(|l| l.contains("Banner saved and sent")),
            "{:?}",
            shown(&s)
        );
        pump(&mut s, &mut zone, &mut now, 1_000);
        let mut first = [0u8; 96];
        first[0] = 5;
        let mut second = [0u8; 96];
        second[0] = 6;
        assert_eq!(zone.sequence(), (DEFAULT_HOLD, vec![first, second]));
        assert!(zone.classic.is_empty(), "no classic banner as well");

        assert!(!crate::app::settle_display(&mut o, &mut s), "not leaving");
        let file = dir.join(OWN_BANNER_FILE);
        let kept = crate::game::banner_profile::decode_indexed(&std::fs::read(&file).unwrap());
        assert_eq!(kept, Some((vec![first, second], Some(DEFAULT_HOLD))));
        let text = std::fs::read_to_string(&settings).unwrap();
        assert!(text.contains("banner = banner.png"), "{text}");
        assert!(
            text.contains(&format!("banner_hold = {DEFAULT_HOLD}")),
            "{text}"
        );
        assert!(text.contains("scale = 2"), "the rest kept: {text}");
        assert_eq!(s.banner_file.as_deref(), Some(file.as_path()));

        // A second change at once: the zone refuses it, and says so.
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        input.press(Stroke::press(KeyCode::ControlLeft));
        press(&mut s, &mut input, KeyCode::KeyS, None);
        input.release(KeyCode::ControlLeft);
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

    /// A zone that shows banners still gets the first frame as the classic
    /// banner (C2S `0x19`), and the player is told so.
    #[test]
    fn a_still_zone_gets_the_first_frame() {
        let mut zone = Zone::new(false);
        let mut now = 0;
        let (mut s, dir) = logged_in(&mut zone, &mut now, "still");
        assert!(!s.net.as_ref().unwrap().session.animated_banners());
        let mut input = InputState::default();
        make_two_frames(&mut s, &mut input);
        pump(&mut s, &mut zone, &mut now, 1_000);
        let mut first = [0u8; 96];
        first[0] = 5;
        assert_eq!(zone.classic, vec![first]);
        assert!(zone.parts.is_empty());
        assert!(
            shown(&s)
                .iter()
                .any(|l| l.contains("shows your first frame")),
            "{:?}",
            shown(&s)
        );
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
        for _ in 0..4 {
            press(&mut s, &mut input, KeyCode::Period, Some('.'));
        }
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        press(&mut s, &mut input, KeyCode::KeyN, Some('n'));
        press(&mut s, &mut input, KeyCode::Comma, Some(','));
        press(&mut s, &mut input, KeyCode::Space, Some(' '));
        for _ in 0..3 {
            press(&mut s, &mut input, KeyCode::BracketLeft, Some('['));
        }
        input.press(Stroke::press(KeyCode::ControlLeft));
        press(&mut s, &mut input, KeyCode::KeyS, None);
        input.release(KeyCode::ControlLeft);
        pump(&mut s, &mut zone, &mut now, 1_000);
        assert!(zone.parts.is_empty(), "nothing sent");
        assert!(s.banner_to_save.is_none(), "nothing to keep");
        let editor = s.banner_editor.as_ref().expect("still up");
        assert!(editor.status().is_some_and(|t| t.contains("flash")));
        std::fs::remove_dir_all(&dir).ok();
    }
}
