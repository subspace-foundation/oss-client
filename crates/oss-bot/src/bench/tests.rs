use super::*;
use crate::perception::Senses;

fn pilots(specs: &[&str]) -> Vec<PilotSpec> {
    specs
        .iter()
        .enumerate()
        .map(|(i, s)| PilotSpec::parse(s, i).expect(s))
        .collect()
}

fn arena(name: &str) -> Arena {
    Arena::built(name, ArenaSettings::sandbox()).expect(name)
}

#[test]
fn the_same_seed_gives_the_same_fight() {
    let p = pilots(&["brain", "jink", "circle", "brain,senses=machine"]);
    let a = run(&arena("pillars"), &p, Net::default(), 20, 7, 2);
    let b = run(&arena("pillars"), &p, Net::default(), 20, 7, 2);
    assert_eq!(a, b);
    let c = run(&arena("pillars"), &p, Net::default(), 20, 8, 2);
    assert_ne!(a, c, "another seed, another fight");
}

#[test]
fn a_brain_hunts_down_a_target_that_cannot_fight_back() {
    let p = pilots(&["brain", "probe:stationary"]);
    let r = run(&arena("open"), &p, Net::default(), 60, 1, 1);
    let (brain, target) = (&r.pilots[0].1, &r.pilots[1].1);
    assert!(
        brain.kills > 0 && target.deaths == brain.kills,
        "{}",
        r.table()
    );
    assert!(brain.hits > 0 && brain.damage_dealt > 0 && brain.energy_spent > 0);
    assert_eq!(target.damage_taken, brain.damage_dealt);
    // It came back after each death, but one in the fight's last seconds.
    assert!(
        (target.deaths..=target.deaths + 1).contains(&target.lives),
        "{}",
        r.table()
    );
    assert!(brain.first_hit_lives > 0);
    // The probe fires straight ahead every half second: a brain closing in
    // to aim is hit now and then, but wins by far.
    assert!(brain.kills >= 3 * brain.deaths.max(1), "{}", r.table());
}

#[test]
fn the_report_counts_add_up() {
    let p = pilots(&["brain", "circle", "jink", "stand"]);
    let r = run(&arena("bounce"), &p, Net::default(), 30, 3, 1);
    let m: Vec<&Metrics> = r.pilots.iter().map(|(_, m)| m).collect();
    let kills: u32 = m.iter().map(|m| m.kills).sum();
    let deaths: u32 = m.iter().map(|m| m.deaths).sum();
    assert!(kills <= deaths, "no kill without a death: {}", r.table());
    let dealt: u64 = m.iter().map(|m| m.damage_dealt).sum();
    let taken: u64 = m.iter().map(|m| m.damage_taken).sum();
    assert!(dealt <= taken, "self damage is taken, not dealt");
    for x in &m {
        assert!(
            x.hits <= x.shots * 20,
            "a shot's shrapnel may hit more than once"
        );
        assert!(x.alive_ticks <= 3000);
    }
    assert!(
        m.iter().any(|x| x.wall_hits > 0),
        "a small room has walls to hit"
    );
    assert!(
        m.iter().any(|x| x.dodged + x.near_hits > 0),
        "shots came near"
    );
}

#[test]
fn perception_delays_the_brains_reaction() {
    // Measured reaction: human senses wait for the delay and the reaction
    // time, machine senses do not.
    let reaction = |senses: &str| {
        let p = pilots(&[&format!("brain,senses={senses}"), "straight"]);
        let r = run(&arena("open"), &p, Net::default(), 60, 11, 4);
        r.pilots[0].1.reaction_ms().expect("it reacted")
    };
    let (human, machine) = (reaction("human"), reaction("machine"));
    assert!(
        human > machine + 100.0,
        "human {human:.0} ms, machine {machine:.0} ms"
    );
    assert_eq!(Senses::Human.knobs().react_ms, 300);
}

#[test]
fn a_lossy_network_starves_a_brain() {
    let fight = |loss: f64| {
        let p = pilots(&["brain", "probe:stationary"]);
        let net = Net {
            loss,
            ..Net::default()
        };
        run(&arena("open"), &p, net, 40, 5, 1).pilots[0].1.kills
    };
    assert_eq!(fight(1.0), 0, "it never sees its target");
    assert!(fight(0.0) > 0);
}

#[test]
fn a_replay_flies_its_recording_and_can_be_shot() {
    use oss_formats::replay::{RecordKind, header, write_record};
    use oss_proto::{Packet, position::C2SPosition};
    // A player who sits still near the centre for ten seconds.
    let mut file = header(0).to_vec();
    for k in 0..100 {
        let mut pos = Vec::new();
        C2SPosition {
            x: 8192 + 200,
            y: 8192,
            ..Default::default()
        }
        .encode(&mut pos);
        write_record(&mut file, RecordKind::ClientPacket, k * 100, &pos);
    }
    let track = pilot::Track::from_replay(&file).unwrap();
    let mut p = pilots(&["brain"]);
    p.push(PilotSpec {
        kind: PilotKind::Replay(track),
        ship: 0,
        freq: 1,
        label: "2:replay".into(),
        at: None,
    });
    let r = run(&arena("open"), &p, Net::default(), 60, 2, 1);
    let replay = &r.pilots[1].1;
    assert!(
        replay.damage_taken > 0 && replay.deaths > 0,
        "{}",
        r.table()
    );
    assert!(replay.lives > 1, "it comes back and plays on");
}

#[test]
fn the_command_line_runs_a_bench() {
    let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
    let out = cli(args(
        "--pilot brain --pilot probe:stationary,ship=2 --map bounce --seconds 5 --fights 2 --seed 4 --delay-ms 20 --jitter-ms 0 --loss 0.1",
    ))
    .unwrap();
    let Some(ladder::Outcome::Report(out)) = out else {
        panic!("not a report: {out:?}");
    };
    assert!(
        out.starts_with("map bounce, seed 4, network 20 ms ± 0 ms, 10% lost\n2 fight(s) of 5 s"),
        "{out}"
    );
    assert!(
        out.contains("1:brain") && out.contains("2:probe:stationary"),
        "{out}"
    );
    assert_eq!(cli(args("--help")).unwrap(), None);
    for bad in [
        "--pilot brain",
        "--pilot brain --pilot jink --map nowhere-at-all",
        "--pilot brain --pilot jink --loss 2",
        "--pilot brain --pilot jink --fights",
        "--pilot brain --pilot jink --colour red",
    ] {
        assert!(cli(args(bad)).is_err(), "{bad}");
    }
}

#[test]
fn lead_aim_hits_a_weaving_target_more_often_than_plain_aim() {
    let accuracy = |aim: &str| {
        let pilots = [
            PilotSpec::parse(&format!("brain,{aim}"), 0).unwrap(),
            PilotSpec::parse("probe:weave", 1).unwrap(),
        ];
        let r = run(
            &Arena::built("open", ArenaSettings::sandbox()).unwrap(),
            &pilots,
            Net::default(),
            30,
            1,
            6,
        );
        r.pilots[0].1.accuracy().expect("it fired")
    };
    let (lead, plain) = (accuracy("aim=lead"), accuracy("aim=plain"));
    assert!(lead > plain * 2.0, "lead {lead}, plain {plain}");
}

#[test]
fn dodging_takes_less_damage_and_hits_fewer_walls() {
    let run_with = |dodge: &str| {
        let p = pilots(&[&format!("brain,{dodge}"), "stand"]);
        let r = run(&arena("pillars"), &p, Net::default(), 30, 1, 4);
        r.pilots[0].1.clone()
    };
    let (on, off) = (run_with("dodge_ms=600"), run_with("dodge_ms=0"));
    assert!(on.dodges > 0 && off.dodges == 0);
    assert!(
        on.damage_taken * 2 < off.damage_taken,
        "{} vs {}",
        on.damage_taken,
        off.damage_taken
    );
    assert!(
        on.wall_hits < off.wall_hits,
        "{} vs {}",
        on.wall_hits,
        off.wall_hits
    );
    assert!(on.cpu_share().is_some());
}

#[test]
fn goals_give_a_better_kill_ratio_and_fewer_deaths_in_a_melee() {
    // Two brains, with goals and without, in a free-for-all with three
    // scripted pilots, each brain in each place in turn.
    let mut on = Metrics::default();
    let mut off = Metrics::default();
    for first in [true, false] {
        // Both fly straight, so as to measure the goals alone.
        let (a, b) = if first {
            ("brain,pathing=off", "brain,goals=off,pathing=off")
        } else {
            ("brain,goals=off,pathing=off", "brain,pathing=off")
        };
        let p = pilots(&[a, b, "jink", "circle", "stand"]);
        let r = run(&arena("pillars"), &p, Net::default(), 60, 1, 10);
        let (with, without) = if first { (0, 1) } else { (1, 0) };
        on.add(&r.pilots[with].1);
        off.add(&r.pilots[without].1);
    }
    let kd = |m: &Metrics| f64::from(m.kills) / f64::from(m.deaths.max(1));
    assert!(kd(&on) > kd(&off), "K/D {} vs {}", kd(&on), kd(&off));
    assert!(
        on.deaths * 5 < off.deaths * 4,
        "deaths {} vs {}",
        on.deaths,
        off.deaths
    );
}

/// A patrol between two points with a wall across the way between them, as
/// on the corridors map: with pathing it goes round by the gap and gets
/// there; flying straight, it does not.
#[test]
fn a_patrol_routes_round_a_corridor_wall_and_flying_straight_does_not() {
    use crate::behave::Behaviour;
    use std::sync::Arc;
    let a = arena("corridors");
    // Tile 512 (the centre) and 536, with the wall at tile row 528 between,
    // its gap at the far left.
    let (from, to) = ((8192, 8192), (8192, 8576));
    let there = |pathing: bool| {
        let mut world = World::new(a.map.clone(), a.settings.clone(), 1);
        world.add_ship(0, 0, 0);
        world.step(&[ShipInput::default()]);
        world.ships[0].pos = oss_sim::Pos::from_pixels(from.0, from.1);
        world.ships[0].vel = oss_sim::Vel::default();
        let map = Arc::new(world.map.clone());
        let mut brain = Brain::new(Behaviour::Patrol(vec![from, to]), None).unwrap();
        if pathing {
            let grid = Arc::new(PathGrid::new(&map, a.settings.ships[0].radius_pixels()));
            brain = brain.with_map(map, Some(grid));
        }
        let mut reached = false;
        for _ in 0..6000 {
            let me = Me::in_world(&world, 0, 0);
            let input = brain.input(&me, &[]).unwrap_or_default();
            world.step(&[input]);
            let p = world.ships[0].pos.pixels();
            reached |= (f64::from(p.x - to.0)).hypot(f64::from(p.y - to.1)) < 64.0;
        }
        reached
    };
    assert!(there(true), "with pathing it gets there");
    assert!(!there(false), "straight, the wall stops it");
}

/// The bounce shot the brain picks, fired in the simulation, hits a target
/// behind cover.
#[test]
fn a_bounce_shot_flown_in_the_simulation_hits_behind_cover() {
    use crate::aim::{AimKnobs, Arms, bounce_shot};
    // Cover across the way at y 7904 px, and a side wall at x 8080 px; the
    // sandbox's bullets fly at 200 px/s.
    let mut map = TileMap::empty();
    for x in 498..=502 {
        map.set(x, 494, 1);
    }
    for y in 480..=505 {
        map.set(505, y, 1);
    }
    let settings = ArenaSettings::sandbox();
    let mut world = World::new(map.clone(), settings.clone(), 1);
    world.add_ship(0, 0, 0);
    world.add_ship(1, 0, 1);
    let none = [ShipInput::default(); 2];
    world.step(&none);
    let place = |w: &mut World, i: usize, x: i32, y: i32| {
        w.ships[i].pos = oss_sim::Pos::from_pixels(x, y);
        w.ships[i].vel = oss_sim::Vel::default();
    };
    place(&mut world, 0, 8000, 8000);
    place(&mut world, 1, 8000, 7800);
    world.ships[0].caps |= oss_sim::cap::BOUNCING_BULLETS;
    let me = Me::in_world(&world, 0, 0);
    let e = crate::behave::Other {
        pid: 1,
        freq: 1,
        x: 8000.0,
        y: 7800.0,
        ..Default::default()
    };
    let s = &world.ships[0];
    let arms = Arms::new(&settings, s.kind, s.guns.max(1), s.bombs).bouncing(true);
    let gun = arms.gun.expect("a gun");
    let (dir, _) =
        bounce_shot(&map, &me, &e, &gun, &AimKnobs::default(), 2).expect("a bounce shot");
    world.ships[0].rotation = u32::from(dir) * 1000;
    let mut hit = false;
    for t in 0..300 {
        let fire = ShipInput {
            gun: t == 0,
            ..ShipInput::default()
        };
        place(&mut world, 1, 8000, 7800);
        let events = world.step(&[fire, ShipInput::default()]);
        hit |= events.iter().any(|e| {
            matches!(
                e,
                Event::ShipHit {
                    ship: 1,
                    shooter: 0,
                    ..
                }
            )
        });
    }
    assert!(hit, "heading {dir}");
}

/// The safe-zone regression scenario: at every skill level a brain set on a
/// target resting in a safe zone, which it can't hurt, never presses a
/// weapon there (that would stop it dead) and doesn't sit still in it.
#[test]
fn a_brain_never_fires_in_a_safe_zone_nor_sits_in_one() {
    for skill in ["easy", "normal", "hard", "expert"] {
        let p = pilots(&[&format!("brain,skill={skill}"), "stand,at=512:512"]);
        let r = run(&arena("safe"), &p, Net::default(), 60, 1, 2);
        let brain = &r.pilots[0].1;
        assert_eq!(brain.safe_fire_ticks, 0, "{skill}: {}", r.table());
        // under 2 s still in safety a minute
        assert!(brain.safe_still_ticks < 2 * 200, "{skill}: {}", r.table());
        // the target rests where it was put
        assert!(r.pilots[1].1.safe_ticks > 0, "{skill}: {}", r.table());
    }
}

/// The `find` scenario: a brain at `normal` and a target weaving in place
/// 3600 px away across a wall, far beyond its awareness. Hunting by radar,
/// it comes within its awareness of the target within 30 s in nine fights
/// out of ten (a random walk, before, seldom did).
#[test]
fn a_brain_finds_a_far_enemy_across_a_wall_within_30_s() {
    let p = pilots(&["brain,skill=normal,at=416:600", "probe:weave,at=624:600"]);
    let mut found = 0;
    let mut table = String::new();
    for seed in 1..=10 {
        let r = run(&arena("find"), &p, Net::default(), 30, seed, 1);
        let brain = &r.pilots[0].1;
        if brain.contacts > 0 {
            found += 1;
        }
        table += &r.table();
    }
    assert!(found >= 9, "found in {found} of 10\n{table}");
}

/// The `find` scenario for a minute: once it has found the weaver, a brain
/// flying at where it will be (not where it is) gets into range and kills it.
/// Flying at where it was, it killed it in none of these ten fights.
#[test]
fn a_brain_catches_a_far_weaving_enemy_it_found() {
    let p = pilots(&["brain,skill=normal,at=416:600", "probe:weave,at=624:600"]);
    let r = run(&arena("find"), &p, Net::default(), 60, 1, 10);
    let brain = &r.pilots[0].1;
    assert!(brain.kills >= 2, "{} kills\n{}", brain.kills, r.table());
}

/// A patrol pressed on a wall backs off and re-routes ([`Brain`]'s
/// unsticking) instead of grinding on it: a minute of patrolling on
/// `pillars` (with routes and without) and `corridors` (without, so it meets
/// a corridor wall head on). Without unsticking these hit the walls
/// thousands of times a minute; with it, a few dozen.
#[test]
fn a_patrol_does_not_grind_on_walls() {
    use crate::behave::Behaviour;
    use oss_sim::Event;
    use std::sync::Arc;
    // With seed 1, pillars reaches 12 waypoints with routes and 6 without.
    // Corridors reaches 12 without routes, including the starting point.
    for (map, pathing, minimum) in [
        ("pillars", true, 8),
        ("pillars", false, 5),
        ("corridors", false, 10),
    ] {
        let a = arena(map);
        let mut world = World::new(a.map.clone(), a.settings.clone(), 1);
        world.add_ship(0, 0, 0);
        world.step(&[ShipInput::default()]);
        let points = if map == "corridors" {
            // Back off the wall to clear its left end on the way to the second point.
            vec![
                (7340, 8192),
                (7276, 8576),
                (8192, 8576),
                (7264, 8576),
                (7264, 8192),
            ]
        } else {
            vec![(8192, 8192), (8192, 8576), (7700, 8576), (8700, 7800)]
        };
        world.ships[0].pos = oss_sim::Pos::from_pixels(points[0].0, points[0].1);
        world.ships[0].vel = oss_sim::Vel::default();
        let m = Arc::new(world.map.clone());
        let grid = Arc::new(PathGrid::new(&m, a.settings.ships[0].radius_pixels()));
        let mut brain = Brain::new(Behaviour::Patrol(points), None)
            .unwrap()
            .with_map(m, pathing.then_some(grid));
        let (mut walls, mut reached, mut last) = (0, 0, 0);
        for _ in 0..6000 {
            let me = Me::in_world(&world, 0, 0);
            let input = brain.input(&me, &[]).unwrap_or_default();
            walls += world
                .step(&[input])
                .iter()
                .filter(|e| matches!(e, Event::WallBounce { .. }))
                .count();
            if brain.waypoint() != last {
                reached += 1;
                last = brain.waypoint();
            }
        }
        assert!(
            walls < 200,
            "{map}, pathing {pathing}: {walls} wall hits in a minute"
        );
        assert!(
            reached >= minimum,
            "{map}, pathing {pathing}: {reached} waypoints in a minute, expected at least {minimum}"
        );
    }
}

#[test]
fn svs_damage_is_in_energy_points_after_decoding() {
    let settings = conf::load(include_str!("svs.conf")).unwrap().settings;
    assert_eq!(settings.bullet_damage_level, 200);
    assert_eq!(settings.bullet_damage_upgrade, 100);
    assert_eq!(settings.bomb_damage_level, 750);
}

#[test]
#[ignore = "runs 180 one-minute fights"]
fn svs_ship_comparison() {
    let settings = conf::load(include_str!("svs.conf")).unwrap().settings;
    for ship in [1, 2, 5] {
        for map in ["open", "pillars", "corridors"] {
            let a = Arena::built(map, settings.clone()).unwrap();
            for target in ["jink", "probe:stationary"] {
                let p = pilots(&[&format!("brain,skill=normal,ship={ship}"), target]);
                let r = run(&a, &p, Net::default(), 60, 1, 10);
                let m = &r.pilots[0].1;
                println!(
                    "ship {ship} {map} {target}: {} kills, {} walls",
                    m.kills, m.wall_hits
                );
            }
        }
    }
}

#[test]
fn wall_hits_by_mode_add_up_across_fights() {
    let p = pilots(&["brain", "jink"]);
    let r = run(&arena("bounce"), &p, Net::default(), 30, 3, 2);
    assert!(
        r.pilots.iter().any(|(_, m)| m.wall_hits > 0),
        "someone hits a wall"
    );
    for (_, m) in r.pilots {
        assert_eq!(m.wall_hits, m.walls_by_mode.iter().sum::<u32>());
    }
}

#[test]
fn a_wall_hit_counts_by_what_the_ship_was_doing() {
    let keys = |forward, backward| ShipInput {
        forward,
        backward,
        ..Default::default()
    };
    // Dodging comes first, then reverse (braking counts), forward, drift.
    assert_eq!(super::wall_mode(true, &keys(true, false)), 0);
    assert_eq!(super::wall_mode(false, &keys(false, true)), 1);
    assert_eq!(super::wall_mode(false, &keys(true, true)), 1);
    assert_eq!(super::wall_mode(false, &keys(true, false)), 2);
    assert_eq!(super::wall_mode(false, &keys(false, false)), 3);
}
