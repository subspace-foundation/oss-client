//! The ladder: every entrant fights every other, one on one, many times, and
//! gets a rating from the results, with a win-rate table. A short fixed-seed
//! [suite](Plan::suite) runs as a test, against ratings kept in [`BASELINE`], so a change
//! that makes a bot fight worse fails CI.
//!
//! A fight is won by more kills, then by more damage dealt; otherwise it is a
//! draw, which counts half to each. Ratings are on the Elo scale (400 points
//! is 10:1 odds), fitted to all the results at once (Bradley–Terry), so they
//! do not depend on the order fights were played in, and centred on 1000.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{Arena, Net, PilotSpec, fight, maps};
use oss_sim::ArenaSettings;

/// The ratings the CI suite must hold: one `name rating` a line.
pub const BASELINE: &str = include_str!("baseline.txt");
/// How far below its baseline an entrant may fall before the suite fails.
/// Between seeds the suite's ratings vary by about 20 (one standard
/// deviation), so a change that only reshuffles the fights passes.
pub const MARGIN: f64 = 75.0;

/// One contender: a name and the pilot it fields (its `--pilot` text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entrant {
    pub name: String,
    pub pilot: String,
}

impl Entrant {
    pub fn new(name: &str, pilot: &str) -> Self {
        Self {
            name: name.into(),
            pilot: pilot.into(),
        }
    }

    /// Reads `name=pilot`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (name, pilot) = text
            .split_once('=')
            .ok_or_else(|| format!("--entrant {text}: must be name=pilot"))?;
        PilotSpec::parse(pilot, 0)?;
        Ok(Self::new(name.trim(), pilot.trim()))
    }
}

/// The brain at each skill level (human senses), and the scripted pilots as
/// fixed marks to rate it against.
pub fn default_entrants() -> Vec<Entrant> {
    vec![
        Entrant::new("easy", "brain,skill=easy"),
        Entrant::new("normal", "brain,skill=normal"),
        Entrant::new("hard", "brain,skill=hard"),
        Entrant::new("expert", "brain,skill=expert"),
        Entrant::new("stand", "stand"),
        Entrant::new("jink", "jink"),
        Entrant::new("circle", "circle"),
    ]
}

/// How a ladder is run.
#[derive(Debug, Clone)]
pub struct Plan {
    pub entrants: Vec<Entrant>,
    /// Fights for each pair, spread over the maps in turn.
    pub games: u32,
    pub seconds: u32,
    pub seed: u32,
    pub maps: Vec<String>,
    pub settings: ArenaSettings,
    pub net: Net,
}

impl Plan {
    /// The CI suite: 10 pairs x 48 fights of 30 s, on every built-in map.
    pub fn suite() -> Self {
        Self {
            entrants: default_entrants(),
            games: 48,
            seconds: 30,
            seed: 1,
            maps: maps::NAMES.iter().map(|m| m.to_string()).collect(),
            settings: ArenaSettings::sandbox(),
            net: Net::default(),
        }
    }
}

/// A ladder's results.
#[derive(Debug, Clone, PartialEq)]
pub struct Ladder {
    pub names: Vec<String>,
    /// `score[a][b]`: a's points against b (a win 1, a draw 1/2).
    pub score: Vec<Vec<f64>>,
    /// `games[a][b]`: fights between them.
    pub games: Vec<Vec<u32>>,
    pub ratings: Vec<f64>,
}

/// Plays every pair `plan.games` times. The two swap sides (pilot order and
/// team) every other fight, and the maps take turns.
pub fn run(plan: &Plan) -> Result<Ladder, String> {
    let n = plan.entrants.len();
    if n < 2 {
        return Err("a ladder needs two entrants or more".into());
    }
    let arenas: Vec<Arena> = plan
        .maps
        .iter()
        .map(|m| {
            Arena::built(m, plan.settings.clone()).ok_or_else(|| format!("no built-in map {m}"))
        })
        .collect::<Result<_, _>>()?;
    let mut score = vec![vec![0.0; n]; n];
    let mut games = vec![vec![0u32; n]; n];
    let mut seed = plan.seed;
    for a in 0..n {
        for b in a + 1..n {
            for g in 0..plan.games {
                let (first, second) = if g % 2 == 0 { (a, b) } else { (b, a) };
                let pilots = [
                    PilotSpec::parse(&plan.entrants[first].pilot, 0)?,
                    PilotSpec::parse(&plan.entrants[second].pilot, 1)?,
                ];
                let arena = &arenas[g as usize % arenas.len()];
                let m = fight(arena, &pilots, plan.net, plan.seconds, seed);
                seed = seed.wrapping_add(1);
                let (x, y) = (&m[0], &m[1]);
                let first_points =
                    match (x.kills.cmp(&y.kills), x.damage_dealt.cmp(&y.damage_dealt)) {
                        (std::cmp::Ordering::Greater, _) => 1.0,
                        (std::cmp::Ordering::Less, _) => 0.0,
                        (_, std::cmp::Ordering::Greater) => 1.0,
                        (_, std::cmp::Ordering::Less) => 0.0,
                        _ => 0.5,
                    };
                score[first][second] += first_points;
                score[second][first] += 1.0 - first_points;
                games[a][b] += 1;
                games[b][a] += 1;
            }
        }
    }
    let ratings = rate(&score, &games);
    Ok(Ladder {
        names: plan.entrants.iter().map(|e| e.name.clone()).collect(),
        score,
        games,
        ratings,
    })
}

/// Bradley–Terry strengths fitted by the MM iteration, on the Elo scale and
/// centred on 1000. Each entrant gets half a point against a phantom equal,
/// so one that wins or loses everything still has a finite rating.
pub fn rate(score: &[Vec<f64>], games: &[Vec<u32>]) -> Vec<f64> {
    let n = score.len();
    let mut s = vec![1.0f64; n];
    for _ in 0..2000 {
        let mut next = vec![0.0; n];
        for i in 0..n {
            let wins: f64 = score[i].iter().sum::<f64>() + 0.5;
            let mut denom = 1.0 / (s[i] + 1.0);
            for j in 0..n {
                if i != j && games[i][j] > 0 {
                    denom += f64::from(games[i][j]) / (s[i] + s[j]);
                }
            }
            next[i] = wins / denom;
        }
        // Keep the phantom at strength 1 as the scale's fixed point.
        let done = next
            .iter()
            .zip(&s)
            .all(|(a, b)| (a - b).abs() < 1e-12 * b.max(1.0));
        s = next;
        if done {
            break;
        }
    }
    let elo: Vec<f64> = s.iter().map(|v| 400.0 * v.log10()).collect();
    let mean = elo.iter().sum::<f64>() / n as f64;
    elo.iter().map(|e| e - mean + 1000.0).collect()
}

impl Ladder {
    /// a's share of the points against b.
    pub fn win_rate(&self, a: usize, b: usize) -> Option<f64> {
        (self.games[a][b] > 0).then(|| self.score[a][b] / f64::from(self.games[a][b]))
    }

    /// Entrants from the highest rating down.
    pub fn order(&self) -> Vec<usize> {
        let mut o: Vec<usize> = (0..self.names.len()).collect();
        o.sort_by(|&a, &b| self.ratings[b].total_cmp(&self.ratings[a]).then(a.cmp(&b)));
        o
    }

    /// The ratings, the win-rate table (row against column), and how each
    /// entrant does against the one rated just below it (the target between
    /// skill levels is 70–80%).
    pub fn report(&self) -> String {
        let mut out = String::new();
        let order = self.order();
        let _ = writeln!(out, "{:<16} {:>7}", "entrant", "rating");
        for &i in &order {
            let _ = writeln!(out, "{:<16} {:>7.0}", self.names[i], self.ratings[i]);
        }
        let _ = write!(out, "\nwin rate %       ");
        for &j in &order {
            let _ = write!(out, " {:>8.8}", self.names[j]);
        }
        let _ = writeln!(out);
        for &i in &order {
            let _ = write!(out, "{:<16} ", self.names[i]);
            for &j in &order {
                let cell = self
                    .win_rate(i, j)
                    .map_or("-".to_string(), |r| format!("{:.0}", r * 100.0));
                let _ = write!(out, " {cell:>8}");
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(out, "\nagainst the next one down (target 70-80%):");
        for w in order.windows(2) {
            let r = self.win_rate(w[0], w[1]).unwrap_or(0.0) * 100.0;
            let _ = writeln!(
                out,
                "  {} beats {} {:.0}%{}",
                self.names[w[0]],
                self.names[w[1]],
                r,
                if (70.0..=80.0).contains(&r) {
                    ""
                } else {
                    "  (off target)"
                }
            );
        }
        out
    }

    /// The ratings as a baseline file.
    pub fn baseline(&self) -> String {
        let mut out = String::from(
            "# The bench ladder's ratings, from oss-bot bench ladder --games 400 --baseline-out <file>.\n",
        );
        for (name, r) in self.names.iter().zip(&self.ratings) {
            let _ = writeln!(out, "{name} {r:.0}");
        }
        out
    }

    /// Entrants rated more than `margin` below `baseline`: name, baseline
    /// and rating now. An entrant missing from the baseline is not checked.
    pub fn below(&self, baseline: &str, margin: f64) -> Vec<(String, f64, f64)> {
        let base = parse_baseline(baseline);
        self.names
            .iter()
            .zip(&self.ratings)
            .filter_map(|(n, &r)| {
                let b = *base.get(n)?;
                (r < b - margin).then(|| (n.clone(), b, r))
            })
            .collect()
    }
}

/// `name rating` lines; `#` starts a comment.
pub fn parse_baseline(text: &str) -> BTreeMap<String, f64> {
    text.lines()
        .filter_map(|l| {
            let l = l.split('#').next()?.trim();
            let (name, r) = l.rsplit_once(char::is_whitespace)?;
            Some((name.trim().to_string(), r.parse().ok()?))
        })
        .collect()
}

/// `oss-bot bench ladder --help`.
pub const USAGE: &str = "\
Usage: oss-bot bench ladder [options]

Every entrant fights every other one on one, many times, and gets a rating
(Elo scale, centred on 1000) and a win-rate table. With no options it runs
the CI suite.

  --entrant <name=pilot>  An entrant and its --pilot (see oss-bot bench
                          --help); two or more. Default: easy, normal,
                          hard, expert (the brain's skill levels), stand,
                          jink and circle.
  --games <n>             Fights per pair (default 48; the baseline is taken
                          from 400)
  --seconds <s>           Each fight's length (default 30)
  --seed <n>              The first fight's seed (default 1)
  --map <name>            A built-in map; repeat to take turns (default: all)
  --check                 Fail if an entrant is rated more than 75 below the
                          stored baseline
  --baseline-out <file>   Write the ratings as a new baseline file
  -h, --help              Show this help";

/// What a bench command printed: a report, or a report of a failed check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Report(String),
    Failed(String),
}

/// Runs `oss-bot bench ladder` with its arguments (after `ladder`): what it
/// printed (its help, for `--help`), or what was wrong with them.
pub fn cli(args: impl IntoIterator<Item = String>) -> Result<Option<Outcome>, String> {
    let mut plan = Plan::suite();
    let (mut entrants, mut map_list) = (Vec::new(), Vec::new());
    let (mut check, mut out_file) = (false, None::<String>);
    let mut args = args.into_iter();
    while let Some(a) = args.next() {
        let mut value = |n: &str| args.next().ok_or_else(|| format!("{n} needs a value"));
        let num = |v: String, n: &str, max: u32| {
            v.parse::<u32>()
                .ok()
                .filter(|&x| x <= max)
                .ok_or_else(|| format!("{n} must be a whole number up to {max}"))
        };
        match a.as_str() {
            "-h" | "--help" => return Ok(Some(Outcome::Report(format!("{USAGE}\n")))),
            "--entrant" => entrants.push(Entrant::parse(&value("--entrant")?)?),
            "--games" => plan.games = num(value("--games")?, "--games", 100_000)?.max(1),
            "--seconds" => plan.seconds = num(value("--seconds")?, "--seconds", 3600)?.max(1),
            "--seed" => plan.seed = num(value("--seed")?, "--seed", u32::MAX)?,
            "--map" => map_list.push(value("--map")?),
            "--check" => check = true,
            "--baseline-out" => out_file = Some(value("--baseline-out")?),
            other => return Err(format!("bench ladder: unknown argument {other}")),
        }
    }
    if !entrants.is_empty() {
        plan.entrants = entrants;
    }
    if !map_list.is_empty() {
        plan.maps = map_list;
    }
    let names: std::collections::BTreeSet<_> = plan.entrants.iter().map(|e| &e.name).collect();
    if names.len() != plan.entrants.len() {
        return Err("bench ladder: two entrants have the same name".into());
    }
    let ladder = run(&plan)?;
    let mut out = format!(
        "{} entrants, {} fights a pair of {} s, seed {}, maps {}\n\n{}",
        plan.entrants.len(),
        plan.games,
        plan.seconds,
        plan.seed,
        plan.maps.join(" "),
        ladder.report()
    );
    if let Some(path) = out_file {
        std::fs::write(&path, ladder.baseline()).map_err(|e| format!("{path}: {e}"))?;
        let _ = writeln!(out, "\nbaseline written to {path}");
    }
    if check {
        let below = ladder.below(BASELINE, MARGIN);
        if !below.is_empty() {
            let list: Vec<String> = below
                .iter()
                .map(|(n, b, r)| format!("{n} {r:.0} (baseline {b:.0})"))
                .collect();
            return Ok(Some(Outcome::Failed(format!(
                "{out}\nrated more than {MARGIN} below the baseline: {}\n",
                list.join(", ")
            ))));
        }
        let _ = writeln!(out, "\nevery entrant holds its baseline");
    }
    Ok(Some(Outcome::Report(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ratings_follow_the_results() {
        // a beats b 3 of 4, b beats c 3 of 4, a beats c 4 of 4.
        let score = vec![
            vec![0.0, 3.0, 4.0],
            vec![1.0, 0.0, 3.0],
            vec![0.0, 1.0, 0.0],
        ];
        let games = vec![vec![0, 4, 4], vec![4, 0, 4], vec![4, 4, 0]];
        let r = rate(&score, &games);
        assert!(r[0] > r[1] && r[1] > r[2], "{r:?}");
        assert!((r.iter().sum::<f64>() / 3.0 - 1000.0).abs() < 1e-6);
        // Equal results, equal ratings.
        let even = rate(&[vec![0.0, 2.0], vec![2.0, 0.0]], &[vec![0, 4], vec![4, 0]]);
        assert!((even[0] - even[1]).abs() < 1e-6);
        // 3:1 is about 190 Elo points (log10(3) x 400), less the phantom's pull.
        let two = rate(
            &[vec![0.0, 30.0], vec![10.0, 0.0]],
            &[vec![0, 40], vec![40, 0]],
        );
        let gap = two[0] - two[1];
        assert!((150.0..200.0).contains(&gap), "{gap}");
    }

    #[test]
    fn the_baseline_reads_back_and_flags_a_drop() {
        let l = Ladder {
            names: vec!["a".into(), "b".into()],
            score: vec![vec![0.0, 3.0], vec![1.0, 0.0]],
            games: vec![vec![0, 4], vec![4, 0]],
            ratings: vec![1080.0, 920.0],
        };
        let base = parse_baseline(&l.baseline());
        assert_eq!(base.get("a"), Some(&1080.0));
        assert!(l.below(&l.baseline(), 10.0).is_empty());
        let below = l.below("a 1200\nb 900\nzed 2000 # not entered\n", 60.0);
        assert_eq!(below, vec![("a".to_string(), 1200.0, 1080.0)]);
        assert_eq!(l.win_rate(0, 1), Some(0.75));
        let rep = l.report();
        assert!(
            rep.contains("a beats b 75%") && !rep.contains("off target"),
            "{rep}"
        );
    }

    #[test]
    fn a_small_ladder_is_the_same_every_time() {
        let plan = Plan {
            games: 4,
            seconds: 10,
            entrants: vec![
                Entrant::new("brain", "brain"),
                Entrant::new("stand", "stand"),
                Entrant::new("circle", "circle"),
            ],
            ..Plan::suite()
        };
        let a = run(&plan).unwrap();
        assert_eq!(a, run(&plan).unwrap());
        assert_eq!(a.games[0][1], 4);
        assert!(
            run(&Plan {
                entrants: vec![],
                ..plan
            })
            .is_err()
        );
    }

    #[test]
    fn the_command_line_runs_a_ladder_and_checks_it() {
        let args = |s: &str| s.split_whitespace().map(String::from).collect::<Vec<_>>();
        let Some(Outcome::Report(out)) = cli(args(
            "--entrant a=brain --entrant b=stand --games 2 --seconds 5 --map open",
        ))
        .unwrap() else {
            panic!("not a report");
        };
        assert!(
            out.starts_with("2 entrants, 2 fights a pair of 5 s, seed 1, maps open"),
            "{out}"
        );
        // Entrants not in the baseline are not checked, so this passes.
        let checked = cli(args(
            "--entrant x=brain --entrant y=stand --games 2 --seconds 5 --check",
        ));
        assert!(
            matches!(checked, Ok(Some(Outcome::Report(o))) if o.contains("holds its baseline"))
        );
        // The circling script under the expert brain's name falls far below it.
        let failed = cli(args(
            "--entrant expert=circle --entrant stand=stand --games 8 --seconds 10 --check",
        ));
        assert!(
            matches!(&failed, Ok(Some(Outcome::Failed(o))) if o.contains("below the baseline: ")),
            "{failed:?}"
        );
        for bad in [
            "--entrant a=brain --entrant a=stand",
            "--entrant a",
            "--entrant a=nonsense",
            "--map nowhere",
            "--games x",
            "--colour red",
        ] {
            assert!(cli(args(bad)).is_err(), "{bad}");
        }
    }

    /// The CI suite: the entrants must hold their baseline ratings. To move
    /// the baseline after a change that is meant to move it, see the README
    /// ("Bench ladder").
    #[test]
    fn the_suite_holds_the_baseline() {
        let ladder = run(&Plan::suite()).expect("the suite runs");
        let below = ladder.below(BASELINE, MARGIN);
        assert!(
            below.is_empty(),
            "rated more than {MARGIN} below the baseline: {below:?}\n\n{}\nIf this change is meant to move the ratings, write a new baseline (README, \"Bench ladder\"):\n{}",
            ladder.report(),
            ladder.baseline()
        );
        // Every entrant in the suite has a baseline.
        let base = parse_baseline(BASELINE);
        for n in &ladder.names {
            assert!(base.contains_key(n), "{n} has no baseline");
        }
    }
}
