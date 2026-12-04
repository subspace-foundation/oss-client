//! Ship visuals (spec page `ship-visual` 0.1.0, client rules): the last
//! `SHIP_VISUAL` for each player in the arena, kept only while that player
//! flies the ship it names.
//!
//! The [`Session`](crate::Session) keeps one of these beside its player
//! table: a player entering, changing ship or leaving updates it the same way
//! as the table, and [`Session::ship_visual`](crate::Session::ship_visual)
//! answers from it.

use std::collections::HashMap;

use oss_proto::ext::{ShipSprite, ShipVisual};

/// The ship number of spectators.
const SPECTATOR: u8 = 8;

/// The radius a ship has when the arena's `Ship:Radius` is 0.
pub const DEFAULT_RADIUS: u16 = 14;

#[derive(Debug, Clone, Copy)]
struct Entry {
    ship: u8,
    visual: Option<ShipVisual>,
}

/// What a client draws and collides with for one player (the page's
/// `resolve`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Resolved {
    /// The player's ship, 0–7 or 8 for spectator.
    pub ship: u8,
    /// Its radius in pixels; `None` for a spectator.
    pub radius: Option<u16>,
    /// The ship sheet to draw it with, if any.
    pub sprite: Option<ShipSprite>,
}

/// Every player's stored `SHIP_VISUAL` in the current arena.
#[derive(Debug, Default, Clone)]
pub struct ShipVisuals {
    players: HashMap<u16, Entry>,
}

impl ShipVisuals {
    /// A player entered the arena in `ship`.
    pub fn enter(&mut self, pid: u16, ship: u8) {
        self.players.insert(
            pid,
            Entry {
                ship: ship.min(SPECTATOR),
                visual: None,
            },
        );
    }

    /// A player changed ship (any change, to the same ship too): its visual
    /// is cleared.
    pub fn ship_change(&mut self, pid: u16, ship: u8) {
        if let Some(e) = self.players.get_mut(&pid) {
            e.ship = ship.min(SPECTATOR);
            e.visual = None;
        }
    }

    /// A player left the arena.
    pub fn leave(&mut self, pid: u16) {
        self.players.remove(&pid);
    }

    /// Everyone left (the client left the arena).
    pub fn clear(&mut self) {
        self.players.clear();
    }

    /// Stores a decoded `SHIP_VISUAL`. One for a player not in the arena is
    /// ignored; returns whether it was stored.
    pub fn apply(&mut self, v: ShipVisual) -> bool {
        match self.players.get_mut(&v.pid) {
            Some(e) => {
                e.visual = Some(v);
                true
            }
            None => false,
        }
    }

    /// The `SHIP_VISUAL` that applies to `pid` now: stored, for the ship it
    /// flies, and not a return to stock.
    pub fn visual(&self, pid: u16) -> Option<ShipVisual> {
        let e = self.players.get(&pid)?;
        e.visual
            .filter(|v| v.ship_kind == e.ship && (v.radius_px != 0 || v.sprite.is_some()))
    }

    /// What `pid` is drawn and collides with, given the arena's
    /// `Ship:Radius` for ships 0–7 (0 meaning [`DEFAULT_RADIUS`]); `None` if
    /// the player is not in the arena.
    pub fn resolve(&self, pid: u16, stock_radius: &[u16; 8]) -> Option<Resolved> {
        let e = self.players.get(&pid)?;
        if e.ship >= SPECTATOR {
            return Some(Resolved {
                ship: e.ship,
                radius: None,
                sprite: None,
            });
        }
        let stock = match stock_radius[usize::from(e.ship)] {
            0 => DEFAULT_RADIUS,
            r => r,
        };
        let v = self.visual(pid);
        Some(Resolved {
            ship: e.ship,
            radius: Some(v.map_or(
                stock,
                |v| if v.radius_px == 0 { stock } else { v.radius_px },
            )),
            sprite: v.and_then(|v| v.sprite),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(pid: u16, radius_px: u16, ship_kind: u8) -> ShipVisual {
        ShipVisual {
            pid,
            radius_px,
            ship_kind,
            sprite: None,
        }
    }

    #[test]
    fn a_visual_applies_only_to_its_ship_until_a_change() {
        let mut s = ShipVisuals::default();
        let stock = [0; 8];
        assert!(!s.apply(v(1, 40, 2)), "unknown player");
        s.enter(1, 2);
        assert!(s.apply(v(1, 40, 3)));
        assert_eq!(s.resolve(1, &stock).and_then(|r| r.radius), Some(14));
        assert!(s.apply(v(1, 40, 2)));
        assert_eq!(s.resolve(1, &stock).and_then(|r| r.radius), Some(40));
        s.ship_change(1, 2);
        assert_eq!(s.visual(1), None);
        s.leave(1);
        assert_eq!(s.resolve(1, &stock), None);
    }
}
