//! The other players in a bot's world, as a client sees them.
//!
//! A bot steps its own ship in an `oss-sim` [`World`], always at index 0.
//! Every other player in a ship is in the same world as a remote ship, placed
//! from each position report carried forward by the report's age
//! ([`World::set_remote_state`]), and every weapon they fire is recreated
//! there ([`World::fire_remote`]). So the bot's ship is hit by the shots a
//! client in its seat would see, loses energy, and dies; the bot then reports
//! the death to the zone as a client does ([`own_death`]), and the world
//! brings the ship back after the arena's `EnterDelay`.
//!
//! Reports are applied as they arrive, with no jitter buffer: a bot the zone
//! launches is on its own host, so its reports come at an even pace.

use oss_session::RemotePosition;
use oss_session::sim::{remote_state, remote_weapon};
use oss_sim::{Event, ShipState, World};

/// The spectator "ship".
const SPECTATOR: u8 = 8;

/// Puts another player's ship in the world, or takes it out when they are a
/// spectator. A ship they had is replaced. The bot's own ship is never touched.
pub fn set_player_ship(world: &mut World, me: u16, pid: i16, ship: u8, freq: i16) {
    let id = pid as u16;
    if id == me {
        return;
    }
    world.remove_ship(id);
    if ship != SPECTATOR {
        world.add_remote_ship(id, ship, freq as u16);
    }
}

/// Takes another player's ship out of the world.
pub fn remove_player(world: &mut World, me: u16, pid: i16) {
    if pid as u16 != me {
        world.remove_ship(pid as u16);
    }
}

/// Changes another player's team.
pub fn set_player_freq(world: &mut World, pid: i16, freq: i16) {
    if let Some(i) = world.ship_index(pid as u16) {
        world.ships[i].freq = freq as u16;
    }
}

/// How many ticks old a report is when the world is at the server's tick
/// `now_ticks`: the ticks since the zone stamped it, plus the time it took
/// from its sender to the zone, which the zone relays.
pub fn report_age(now_ticks: u32, pos: &RemotePosition) -> u32 {
    let since = (now_ticks.wrapping_sub(pos.server_ticks) as i32).max(0) as u32;
    since + u32::from(pos.uplink)
}

/// Applies another player's position report, `age` ticks old: the ship is
/// placed where the report puts it now, and a weapon fired with it is
/// recreated, flown on by the same age. A report of (-1, -1) means the ship
/// is dead or not yet spawned.
pub fn apply_report(
    world: &mut World,
    me: u16,
    pid: i16,
    pos: &RemotePosition,
    age: u32,
    events: &mut Vec<Event>,
) {
    let Some(i) = world.ship_index(pid as u16).filter(|_| pid as u16 != me) else {
        return;
    };
    if pos.x < 0 || pos.y < 0 {
        if world.ships[i].is_alive() {
            world.ships[i].state = ShipState::Dead {
                respawn_tick: world.tick,
            };
        }
        return;
    }
    let st = remote_state(pos);
    world.set_remote_state(i, &st, age);
    if let Some(w) = pos.weapon.and_then(remote_weapon) {
        world.fire_remote(i, &st, w, age, events);
    }
}

/// Fires the weapon of a report that arrived after a newer one from the same
/// player, without moving the ship back. Only a living ship fires it.
pub fn fire_late(
    world: &mut World,
    me: u16,
    pid: i16,
    pos: &RemotePosition,
    age: u32,
    events: &mut Vec<Event>,
) {
    let Some(i) = world
        .ship_index(pid as u16)
        .filter(|&i| pid as u16 != me && world.ships[i].is_alive())
    else {
        return;
    };
    if let Some(w) = pos.weapon.and_then(remote_weapon) {
        world.fire_remote(i, &remote_state(pos), w, age, events);
    }
}

/// Marks another player's ship dead after the zone reports their death. The
/// bot's own deaths come from its world, not from the zone.
pub fn player_killed(world: &mut World, me: u16, killed: i16, killer: i16) {
    if killed as u16 != me {
        world.kill_ship(killed as u16, killer as u16, &mut Vec::new());
    }
}

/// The bot's own death among a tick's events: who killed it, for the death
/// report, and its bounty.
pub fn own_death(world: &World, me: u16, events: &[Event]) -> Option<(i16, u16)> {
    events.iter().find_map(|e| match *e {
        Event::ShipKilled { ship, killer, .. } if ship == me => {
            let bounty = world.ship_index(me).map_or(0, |i| world.ships[i].bounty);
            Some((killer as i16, bounty.min(u32::from(u16::MAX)) as u16))
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oss_proto::WeaponInfo;
    use oss_proto::position::weapon_type;
    use oss_sim::{ArenaSettings, Pos, ShipInput, TileMap, Vel};

    const ME: u16 = 1;
    const ENEMY: i16 = 7;

    /// The bot's ship at (8000, 8000), at rest, with an enemy ship in the world.
    fn world() -> World {
        let mut w = World::new(TileMap::empty(), ArenaSettings::sandbox(), 1);
        w.add_ship(ME, 0, 0);
        w.ships[0].pos = Pos::from_pixels(8000, 8000);
        w.ships[0].vel = Vel::default();
        set_player_ship(&mut w, ME, ENEMY, 0, 1);
        w
    }

    /// A report from the enemy at `x`, 8000 facing right (direction 10).
    fn report(x: i16, weapon: Option<WeaponInfo>) -> RemotePosition {
        RemotePosition {
            x,
            y: 8000,
            rotation: 10,
            weapon,
            ..Default::default()
        }
    }

    fn bullet() -> WeaponInfo {
        let mut w = WeaponInfo::default();
        w.set_kind(weapon_type::BULLET);
        w
    }

    /// Steps the world with the bot holding still, for at most `ticks`.
    fn hold(w: &mut World, ticks: u32) -> Vec<Event> {
        let mut all = Vec::new();
        for _ in 0..ticks {
            w.ships[0].vel = Vel::default();
            all.extend(w.step(&[ShipInput::default()]));
        }
        all
    }

    #[test]
    fn other_players_come_and_go_and_the_bot_stays_first() {
        let mut w = world();
        set_player_ship(&mut w, ME, 9, 3, 2);
        assert_eq!(w.ships.len(), 3);
        set_player_freq(&mut w, 9, 4);
        assert_eq!(w.ships[w.ship_index(9).unwrap()].freq, 4);
        remove_player(&mut w, ME, ENEMY);
        assert_eq!(w.ships[0].id, ME, "the bot's ship stays at index 0");
        set_player_ship(&mut w, ME, 9, SPECTATOR, 2);
        assert_eq!(w.ships.len(), 1, "a spectator has no ship");
        set_player_ship(&mut w, ME, ME as i16, SPECTATOR, 0);
        remove_player(&mut w, ME, ME as i16);
        assert_eq!(w.ships.len(), 1, "the bot's own ship is never touched");
    }

    #[test]
    fn a_report_is_carried_forward_by_its_age() {
        let mut w = world();
        let mut pos = report(7000, None);
        pos.x_speed = 1000; // 100 px/s
        apply_report(&mut w, ME, ENEMY, &pos, 50, &mut Vec::new());
        let s = &w.ships[w.ship_index(ENEMY as u16).unwrap()];
        assert!(s.is_alive());
        assert_eq!(s.pos.pixels().x, 7050, "half a second at 100 px/s");
        apply_report(&mut w, ME, ENEMY, &report(-1, None), 0, &mut Vec::new());
        assert!(!w.ships[w.ship_index(ENEMY as u16).unwrap()].is_alive());
    }

    #[test]
    fn the_age_counts_the_zone_ticks_and_the_uplink() {
        let pos = RemotePosition {
            server_ticks: 1000,
            uplink: 4,
            ..Default::default()
        };
        assert_eq!(report_age(1010, &pos), 14);
        assert_eq!(
            report_age(990, &pos),
            4,
            "a stamp from the future is 0 ticks old"
        );
    }

    #[test]
    fn an_enemy_shot_hurts_the_bot() {
        let mut w = world();
        let full = w.ships[0].energy;
        apply_report(
            &mut w,
            ME,
            ENEMY,
            &report(7900, Some(bullet())),
            0,
            &mut Vec::new(),
        );
        let ev = hold(&mut w, 100);
        assert!(
            ev.iter().any(|e| matches!(*e, Event::ShipHit { ship: ME, shooter, .. } if shooter == ENEMY as u16)),
            "hit by the enemy: {ev:?}"
        );
        assert!(w.ships[0].energy < full);
    }

    #[test]
    fn the_bot_dies_reports_its_killer_and_comes_back() {
        let mut w = world();
        let mut death = None;
        let mut events = Vec::new();
        for _ in 0..200 {
            if !w.ships[0].is_alive() {
                break;
            }
            apply_report(
                &mut w,
                ME,
                ENEMY,
                &report(7900, Some(bullet())),
                0,
                &mut Vec::new(),
            );
            for _ in 0..10 {
                w.ships[0].vel = Vel::default();
                let ev = w.step(&[ShipInput::default()]);
                death = death.or(own_death(&w, ME, &ev));
                events.extend(ev);
            }
        }
        let (killer, _) = death.expect("the bot died");
        assert_eq!(killer, ENEMY);
        let enter = w.settings.enter_delay;
        let back = hold(&mut w, enter + 2);
        assert!(
            back.iter()
                .any(|e| matches!(*e, Event::Respawned { ship: ME }))
        );
        assert!(w.ships[0].is_alive());
        assert!(own_death(&w, ME, &back).is_none());
    }

    #[test]
    fn a_late_weapon_is_fired_without_moving_the_ship() {
        let mut w = world();
        apply_report(&mut w, ME, ENEMY, &report(7900, None), 0, &mut Vec::new());
        let before = w.projectiles.len();
        fire_late(
            &mut w,
            ME,
            ENEMY,
            &report(7500, Some(bullet())),
            0,
            &mut Vec::new(),
        );
        assert!(w.projectiles.len() > before);
        assert_eq!(
            w.ships[w.ship_index(ENEMY as u16).unwrap()].pos.pixels().x,
            7900
        );
    }

    #[test]
    fn a_kill_from_the_zone_marks_others_dead_but_never_the_bot() {
        let mut w = world();
        apply_report(&mut w, ME, ENEMY, &report(7900, None), 0, &mut Vec::new());
        player_killed(&mut w, ME, ENEMY, ME as i16);
        assert!(!w.ships[w.ship_index(ENEMY as u16).unwrap()].is_alive());
        player_killed(&mut w, ME, ME as i16, ENEMY);
        assert!(w.ships[0].is_alive());
    }
}
