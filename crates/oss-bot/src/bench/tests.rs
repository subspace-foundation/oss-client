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
        let (a, b) = if first {
            ("brain", "brain,goals=off")
        } else {
            ("brain,goals=off", "brain")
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
