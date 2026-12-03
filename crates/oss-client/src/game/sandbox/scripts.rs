//! What the game gives pack scripts: what they may see, their keys and
//! clicks, their drawing, and carrying out what they ask for.

use std::collections::BTreeSet;

use oss_sandbox::Layer;
use oss_sandbox::client::{Player, Screen};
use oss_sim::toggle;

use super::{HEARING_RANGE, Sandbox};
use crate::game::input::{Action, InputState, Stroke, key_name};
use crate::game::packs::{self, Request};
use crate::game::view::Canvas;
use crate::gfx::Renderer;

/// The `pack_idx` a pack loaded with `--pack` sends on. The zone never lists
/// a pack on it, so its sends go nowhere; it is for trying a pack out.
pub(super) const LOCAL_PACK_IDX: u16 = 0xFFFE;

impl Sandbox {
    /// The arena name packs see: the one the client asked for, `""` for a
    /// public arena (the classic protocol never names it), and `None` offline.
    pub(super) fn pack_arena_name(&self) -> Option<String> {
        let net = self.net.as_ref()?;
        Some(net.session.config().arena.clone().unwrap_or_default())
    }

    /// Carries out what packs asked for.
    pub(super) fn pack_requests(&mut self, requests: Vec<Request>) {
        for r in requests {
            match r {
                Request::Send { pack_idx, payload } => match self.net.as_mut() {
                    Some(n) => {
                        if n.session.send_ext_data(pack_idx, &payload) {
                            n.flush();
                        } else {
                            log::debug!(
                                "pack DATA on {pack_idx}: the zone did not grant that pack"
                            );
                        }
                    }
                    None => log::debug!("pack DATA on {pack_idx}: offline, not sent"),
                },
                Request::Sound {
                    key,
                    data,
                    volume,
                    at,
                } => {
                    let (mut gain, mut pan) = (volume, 0.0);
                    if let Some((x, y)) = at {
                        let (mx, my) = self.camera(0.0);
                        let (dx, dy) = (x - mx, y - my);
                        gain *= (1.0 - (dx * dx + dy * dy).sqrt() / HEARING_RANGE).max(0.0);
                        pan = (dx / 600.0).clamp(-0.8, 0.8);
                    }
                    if let Some(a) = self.audio.as_mut() {
                        a.play_data(&key, &data, gain, pan);
                    }
                }
                Request::Message { text, color } => self.message(text, color),
            }
        }
    }

    /// Keys packs may not bind: every key the player has bound to something
    /// (flying, weapons, chat, menus), macro keys, and every key that types.
    pub(super) fn update_pack_reserved(&mut self, input: &InputState) {
        let mut keys: BTreeSet<String> = packs::always_reserved();
        for action in Action::ALL {
            for b in input.bindings.get(action) {
                keys.insert(key_name(b.key));
            }
        }
        for (b, _) in &self.macros {
            keys.insert(key_name(b.key));
        }
        self.pack_reserved = keys;
    }

    /// Gives packs the keys that are theirs and returns the rest. A key a pack
    /// bound goes to it; with a pack panel on screen, the menu closed and the
    /// chat line empty, a digit goes to that pack instead of starting a line.
    pub(super) fn route_pack_keys(&mut self, strokes: Vec<Stroke>) -> Vec<Stroke> {
        if !self.pack_host.any() {
            return strokes;
        }
        let mut kept = Vec::with_capacity(strokes.len());
        for stroke in strokes {
            let Some(key) = stroke.first_press() else {
                kept.push(stroke);
                continue;
            };
            let name = key_name(key);
            if !self.pack_reserved.contains(&name) {
                let (taken, out) = self.pack_host.key(&name, true);
                self.pack_requests(out);
                if taken {
                    continue;
                }
            }
            let digit = name.len() == 1 && name.as_bytes()[0].is_ascii_digit();
            if digit && !self.menu && self.chat.input.is_empty() {
                let (taken, out) = self.pack_host.digit(name.as_bytes()[0] as char);
                self.pack_requests(out);
                if taken {
                    continue;
                }
            }
            kept.push(stroke);
        }
        kept
    }

    /// What packs may see of a ship: what the game draws of it anyway.
    fn pack_player(&self, i: usize) -> Player {
        let ship = &self.world.ships[i];
        let (x, y) = ship.pos.to_f32();
        let name = self
            .net
            .as_ref()
            .and_then(|n| n.session.player(ship.id as i16))
            .map(|p| p.name.clone());
        Player {
            pid: Some(ship.id as i64),
            name,
            ship: Some(ship.kind as i64),
            freq: Some(ship.freq as i64),
            x: Some(x as f64),
            y: Some(y as f64),
        }
    }

    /// Feeds the packs this frame's state, then runs their ticks and timers.
    pub(super) fn tick_packs(&mut self, dt: f32) {
        if !self.pack_host.any() {
            return;
        }
        let me_index = self.world.ship_index(self.me_id);
        let me = me_index.map(|i| {
            let mut p = self.pack_player(i);
            if self.spectating {
                p.ship = Some(oss_session::SPECTATOR as i64);
            }
            p
        });
        let xradar = self.xradar();
        // The ships the game would draw: alive, and not cloaked unless it is
        // you or X-radar shows it.
        let visible: Vec<Player> = (0..self.world.ships.len())
            .filter(|&i| {
                let s = &self.world.ships[i];
                s.is_alive() && (Some(i) == me_index || xradar || !s.is_on(toggle::CLOAK))
            })
            .map(|i| self.pack_player(i))
            .collect();
        let arena = self.pack_arena_name();
        let out = self.pack_host.tick(
            dt as f64,
            me,
            &visible,
            arena.as_deref(),
            &self.pack_reserved,
        );
        self.pack_requests(out);
    }

    /// Runs the packs' draw hooks for `layer` and draws what they drew.
    pub(super) fn draw_packs(&mut self, layer: Layer, ui: &Canvas, r: &mut Renderer) {
        if !self.pack_host.any() {
            return;
        }
        let screen = Screen {
            width: ui.view_w as f64,
            height: ui.view_h as f64,
            scale: ui.scale as f64,
        };
        let out = self.pack_host.draw_hooks(layer, screen);
        self.pack_requests(out);
        self.pack_host.render(layer, ui, r);
    }

    /// A click on a pack's button. Returns whether one took it.
    pub(super) fn click_pack(&mut self, x: f32, y: f32) -> bool {
        let (taken, out) = self.pack_host.click(x, y);
        self.pack_requests(out);
        taken
    }
}
