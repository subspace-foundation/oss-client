//! What the bench measures, and its report.

use std::fmt::Write as _;

/// One pilot's counts over one or more fights. Times are in ticks (10 ms).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metrics {
    pub kills: u32,
    pub deaths: u32,
    pub repels: u32,
    /// Damage to enemies, and taken from anyone (its own bombs included), in
    /// energy points.
    pub damage_dealt: u64,
    pub damage_taken: u64,
    /// The part of `damage_taken` from its own weapons.
    pub self_damage: u64,
    /// Guns, bombs and mines fired (a multifire volley is one shot).
    pub shots: u32,
    /// Hits on another ship.
    pub hits: u32,
    /// Energy those shots cost, in points.
    pub energy_spent: u64,
    /// Ticks alive, and lives begun (the first spawn and each respawn).
    pub alive_ticks: u64,
    pub lives: u32,
    /// For each life with a hit: ticks from its start to its first hit.
    pub first_hit_ticks: u64,
    pub first_hit_lives: u32,
    /// Enemy shots that passed within [`super::NEAR_PX`] and missed, and those
    /// that came that near and hit.
    pub dodged: u32,
    pub near_hits: u32,
    /// Reaction samples, for brains: ticks from an enemy coming into view
    /// (within its awareness) to its first controls that differ from what it
    /// would do seeing no one.
    pub reaction_ticks: u64,
    pub reactions: u32,
    /// Times it bounced off a wall.
    pub wall_hits: u32,
    /// Wall hits by what it was doing ([`super::wall_mode`]): 0 dodging, 1 thrusting
    /// backwards (braking, with both keys, counts here), 2 thrusting forwards, 3 neither.
    pub walls_by_mode: [u32; 4],
    /// Hits by its shots after they bounced off a wall.
    pub bounce_hits: u32,
    /// Look-ahead plans that changed its course, for brains that dodge.
    pub dodges: u32,
    /// Time its pilot took to choose its controls (perception, brain and
    /// look-ahead), for brains.
    pub think: Cpu,
    /// Ticks alive in a safe tile, those nearly still there, and those it
    /// pressed a weapon there.
    pub safe_ticks: u64,
    pub safe_still_ticks: u64,
    pub safe_fire_ticks: u64,
    /// Fights in which an enemy came within its awareness, and for those,
    /// ticks from the fight's start until one first did.
    pub contacts: u32,
    pub contact_ticks: u64,
}

/// Time spent thinking. It differs from run to run, so it does not count
/// when reports are compared: two runs of the same fights are equal.
#[derive(Debug, Clone, Copy, Default)]
pub struct Cpu(pub std::time::Duration);

impl PartialEq for Cpu {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Cpu {}

impl Metrics {
    pub fn add(&mut self, o: &Metrics) {
        self.kills += o.kills;
        self.deaths += o.deaths;
        self.repels += o.repels;
        self.damage_dealt += o.damage_dealt;
        self.damage_taken += o.damage_taken;
        self.self_damage += o.self_damage;
        self.shots += o.shots;
        self.hits += o.hits;
        self.energy_spent += o.energy_spent;
        self.alive_ticks += o.alive_ticks;
        self.lives += o.lives;
        self.first_hit_ticks += o.first_hit_ticks;
        self.first_hit_lives += o.first_hit_lives;
        self.dodged += o.dodged;
        self.near_hits += o.near_hits;
        self.reaction_ticks += o.reaction_ticks;
        self.reactions += o.reactions;
        self.wall_hits += o.wall_hits;
        for (total, hits) in self.walls_by_mode.iter_mut().zip(o.walls_by_mode) {
            *total += hits;
        }
        self.bounce_hits += o.bounce_hits;
        self.dodges += o.dodges;
        self.think.0 += o.think.0;
        self.safe_ticks += o.safe_ticks;
        self.safe_still_ticks += o.safe_still_ticks;
        self.safe_fire_ticks += o.safe_fire_ticks;
        self.contacts += o.contacts;
        self.contact_ticks += o.contact_ticks;
    }

    /// Thinking time as a share of one core, per second of its ship's life:
    /// what one bot like it costs to run.
    pub fn cpu_share(&self) -> Option<f64> {
        (self.think.0 > std::time::Duration::ZERO && self.alive_ticks > 0)
            .then(|| self.think.0.as_secs_f64() / (self.alive_ticks as f64 / 100.0))
    }

    /// Kills per death (kills when it never died).
    pub fn kd(&self) -> f64 {
        f64::from(self.kills) / f64::from(self.deaths.max(1))
    }
    /// Hits per shot.
    pub fn accuracy(&self) -> Option<f64> {
        (self.shots > 0).then(|| f64::from(self.hits) / f64::from(self.shots))
    }
    /// Damage dealt per energy point spent firing.
    pub fn damage_per_energy(&self) -> Option<f64> {
        (self.energy_spent > 0).then(|| self.damage_dealt as f64 / self.energy_spent as f64)
    }
    /// Mean life, in seconds.
    pub fn survival_s(&self) -> f64 {
        self.alive_ticks as f64 / 100.0 / f64::from(self.lives.max(1))
    }
    /// Mean time from a life's start to its first hit, in seconds.
    pub fn first_hit_s(&self) -> Option<f64> {
        (self.first_hit_lives > 0)
            .then(|| self.first_hit_ticks as f64 / 100.0 / f64::from(self.first_hit_lives))
    }
    /// Near shots that missed.
    pub fn dodge_rate(&self) -> Option<f64> {
        let n = self.dodged + self.near_hits;
        (n > 0).then(|| f64::from(self.dodged) / f64::from(n))
    }
    /// Mean time from a fight's start to the first enemy within its
    /// awareness, in seconds, over the fights it found one in.
    pub fn find_s(&self) -> Option<f64> {
        (self.contacts > 0).then(|| self.contact_ticks as f64 / 100.0 / f64::from(self.contacts))
    }
    /// Mean measured reaction, in milliseconds.
    pub fn reaction_ms(&self) -> Option<f64> {
        (self.reactions > 0).then(|| self.reaction_ticks as f64 * 10.0 / f64::from(self.reactions))
    }
}

/// A bench run: each pilot's label and its counts over every fight.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub fights: u32,
    pub seconds: u32,
    pub pilots: Vec<(String, Metrics)>,
}

impl Report {
    /// The report as a table, one pilot a row.
    pub fn table(&self) -> String {
        let mut out = String::new();
        let _ = writeln!(
            out,
            "{} fight(s) of {} s\n{:<16} {:>5} {:>5} {:>5} {:>6} {:>6} {:>8} {:>8} {:>8} {:>6} {:>5} {:>6} {:>8} {:>6} {:>7} {:>6} {:>6} {:>5} {:>6} {:>6} {:>6} {:>6} {:>7} {:>5} {:>6} {:>5} {:>6} {:>6} {:>6} {:>6}",
            self.fights,
            self.seconds,
            "pilot",
            "kills",
            "death",
            "K/D",
            "repels",
            "rep/D",
            "rep/life",
            "dmg out",
            "dmg in",
            "shots",
            "acc%",
            "dmg/e",
            "life s",
            "hit1 s",
            "dodge%",
            "react",
            "walls",
            "lives",
            "dodges",
            "cpu%",
            "bounce",
            "safe s",
            "still s",
            "sfire",
            "find s",
            "found",
            "wDodge",
            "wBack",
            "wFwd",
            "wDrift"
        );
        let opt = |v: Option<f64>, scale: f64, prec: usize| {
            v.map_or("-".to_string(), |v| format!("{:.prec$}", v * scale))
        };
        for (label, m) in &self.pilots {
            let _ = writeln!(
                out,
                "{:<16} {:>5} {:>5} {:>5.2} {:>6} {:>6} {:>8} {:>8} {:>8} {:>6} {:>5} {:>6} {:>8.1} {:>6} {:>7} {:>6} {:>6} {:>5} {:>6} {:>6} {:>6} {:>6.1} {:>7.1} {:>5} {:>6} {:>5} {:>6} {:>6} {:>6} {:>6}",
                label,
                m.kills,
                m.deaths,
                m.kd(),
                m.repels,
                opt(
                    (m.deaths > 0).then(|| f64::from(m.repels) / f64::from(m.deaths)),
                    1.0,
                    2
                ),
                opt(
                    (m.lives > 0).then(|| f64::from(m.repels) / f64::from(m.lives)),
                    1.0,
                    2
                ),
                m.damage_dealt,
                m.damage_taken,
                m.shots,
                opt(m.accuracy(), 100.0, 1),
                opt(m.damage_per_energy(), 1.0, 2),
                m.survival_s(),
                opt(m.first_hit_s(), 1.0, 1),
                opt(m.dodge_rate(), 100.0, 1),
                opt(m.reaction_ms(), 1.0, 0),
                m.wall_hits,
                m.lives,
                m.dodges,
                opt(m.cpu_share(), 100.0, 2),
                m.bounce_hits,
                m.safe_ticks as f64 / 100.0,
                m.safe_still_ticks as f64 / 100.0,
                m.safe_fire_ticks,
                opt(m.find_s(), 1.0, 1),
                m.contacts,
                m.walls_by_mode[0],
                m.walls_by_mode[1],
                m.walls_by_mode[2],
                m.walls_by_mode[3],
            );
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_come_from_the_counts() {
        let m = Metrics {
            kills: 3,
            deaths: 2,
            shots: 10,
            hits: 4,
            damage_dealt: 800,
            energy_spent: 400,
            alive_ticks: 6000,
            lives: 3,
            first_hit_ticks: 300,
            first_hit_lives: 2,
            dodged: 3,
            near_hits: 1,
            reaction_ticks: 90,
            reactions: 3,
            contacts: 2,
            contact_ticks: 1000,
            ..Default::default()
        };
        assert_eq!(m.kd(), 1.5);
        assert_eq!(m.accuracy(), Some(0.4));
        assert_eq!(m.damage_per_energy(), Some(2.0));
        assert_eq!(m.survival_s(), 20.0);
        assert_eq!(m.first_hit_s(), Some(1.5));
        assert_eq!(m.dodge_rate(), Some(0.75));
        assert_eq!(m.reaction_ms(), Some(300.0));
        assert_eq!(m.find_s(), Some(5.0));
        let none = Metrics::default();
        assert_eq!(
            (
                none.accuracy(),
                none.dodge_rate(),
                none.reaction_ms(),
                none.find_s()
            ),
            (None, None, None, None)
        );
        let mut sum = m.clone();
        sum.add(&m);
        assert_eq!((sum.kills, sum.kd()), (6, 1.5));
        let r = Report {
            fights: 1,
            seconds: 60,
            pilots: vec![("1:brain".into(), m)],
        };
        let t = r.table();
        assert!(
            t.contains("1:brain") && t.contains("40.0") && t.contains("75.0"),
            "{t}"
        );
    }
}
