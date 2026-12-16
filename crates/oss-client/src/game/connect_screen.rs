//! The screen between choosing a zone and flying in it: a warp through the
//! stars, faster as the way in gets on, under the arena's name, a word for what
//! is happening and a progress line that only moves forward.
//!
//! The browser page draws the same warp while the game downloads and keeps it
//! over the canvas until the arena is on screen (the game tells it where it has
//! got to, see [`crate::web::loading_stage`]); the numbers here and in the
//! page's `loading.js` are the same, so the two read as one scene.
//!
//! The words are set in the lobby's typeface ([`crate::game::lobby::text`]),
//! in spaced capitals like the page's, and in the lobby's colours.

use crate::game::lobby::Frame;
use crate::game::lobby::text::{Style, Text};
use crate::game::online::{Online, Stage};
use crate::game::view::Canvas;
use crate::gfx::Renderer;

/// How many stars the tunnel holds.
const STARS: usize = 320;
/// The most dots one streak is drawn with.
const DOTS: usize = 64;

const BACKGROUND: [f32; 4] = [0.008, 0.016, 0.04, 1.0];
// The lobby's ink, muted ink, dim ink and accent.
const INK: [f32; 4] = hex(0xEEF1F6);
const MUTED: [f32; 4] = hex(0xA8B1C2);
const DIM: [f32; 4] = hex(0x5D6678);
const ACCENT: [f32; 4] = hex(0xB5B5FF);

const fn hex(rgb: u32) -> [f32; 4] {
    [
        ((rgb >> 16) & 255) as f32 / 255.0,
        ((rgb >> 8) & 255) as f32 / 255.0,
        (rgb & 255) as f32 / 255.0,
        1.0,
    ]
}

/// How fast the tunnel runs with motion reduced: slow, and the same all the
/// way in.
const STEADY: f32 = 0.05;

/// How fast the tunnel runs when the line shows `shown` of the way in:
/// cruising at first, faster as the way in gets on. With motion `reduced`
/// it runs slow and steady instead: it does not speed up, and only the
/// words and the line say how far the way in has got.
fn tunnel_speed(shown: f32, reduced: bool) -> f32 {
    if reduced {
        STEADY
    } else {
        0.12 + 0.9 * shown * shown
    }
}

/// How long one of the ship's preparations stays up while its step lasts,
/// and at least, when the step moves on sooner, in seconds.
const PHRASE_EVERY: f32 = 2.6;
const PHRASE_MIN: f32 = 1.2;

/// The ship's preparations, in the order they make sense in, for each step
/// (the browser page has the same, in its `loading.js`; its first list goes
/// with its own step, downloading the game, which the desktop game shows
/// while it connects).
const SYSTEMS: &[&str] = &[
    "Running pre-flight diagnostics",
    "Powering up the main bus",
    "Running reactor self-test",
    "Venting the cryo lines",
    "Bleeding the coolant loop",
    "Refuelling",
    "Priming the fuel injectors",
    "Pressurising the cockpit",
    "Booting the flight computer",
    "Checking oxygen reserves",
    "Loading weapons firmware",
    "Calibrating inertial dampers",
    "Spinning up the gyros",
    "Warming up the thrusters",
    "Checking your engines",
    "Clearing debris from the intakes",
    "Charging the capacitor banks",
    "Topping off the afterburner",
    "Checking hull integrity",
    "Checking the thermal shielding",
    "Bringing shields online",
];
const CONNECT: &[&str] = &[
    "Tuning the radar",
    "Aligning the comms array",
    "Hailing the zone",
    "Locking onto the nav beacon",
    "Syncing the ship's clock",
];
const SIGN_IN: &[&str] = &[
    "Transmitting pilot credentials",
    "Verifying flight clearance",
    "Requesting a launch window",
    "Docking control: cleared",
];
const ENTER: &[&str] = &[
    "Releasing the docking clamps",
    "Testing the hyperdrive",
    "Arming the hyperdrive",
    "Spooling up the warp core",
    "Engaging hyperdrive",
];
const DOWNLOAD: &[&str] = &[
    "Downloading star charts",
    "Mapping the sector",
    "Plotting the jump exit",
    "Scanning for hostiles",
    "Marking the safe zones",
    "Testing the repel generator",
    "Loading the bursts",
    "Stocking decoys and portals",
    "Arming weapons",
];
const REPLAY: &[&str] = &["Rewinding the flight recorder", "Loading the tapes"];

/// The preparations shown while `stage` lasts, in order.
fn phrases(stage: Stage) -> Vec<&'static str> {
    match stage {
        // In the browser the page showed the systems checks while the game
        // downloaded; on the desktop they open the connecting step.
        Stage::Connect if cfg!(target_arch = "wasm32") => CONNECT.to_vec(),
        Stage::Connect => SYSTEMS.iter().chain(CONNECT).copied().collect(),
        Stage::SignIn => SIGN_IN.to_vec(),
        Stage::Enter => ENTER.to_vec(),
        Stage::Download => DOWNLOAD.to_vec(),
        Stage::Replay => REPLAY.to_vec(),
    }
}

/// Each step's share of the progress line.
fn share(stage: Stage) -> (f32, f32) {
    // In the browser the page's own step, downloading the game, has the
    // first 45% of the line.
    let page = if cfg!(target_arch = "wasm32") {
        0.45
    } else {
        0.0
    };
    let at = |f: f32| page + (1.0 - page) * f;
    match stage {
        Stage::Connect => (at(0.0), at(0.27)),
        Stage::SignIn => (at(0.27), at(0.45)),
        Stage::Enter => (at(0.45), at(0.6)),
        Stage::Download => (at(0.6), 1.0),
        Stage::Replay => (0.0, 1.0),
    }
}

/// The progress line `dt` seconds on from `shown`: eased toward `target`, and
/// creeping by itself (faster the further it is from `cap`) where that is
/// further, but never past `cap` and never back.
fn move_line(shown: f32, target: f32, cap: f32, dt: f32) -> f32 {
    let eased = shown + (target - shown) * (dt * 4.0).min(1.0);
    let crept = shown + (0.0015 + 0.06 * (cap - shown).max(0.0)) * dt;
    eased.max(crept).min(cap).max(shown)
}

/// Where the line may creep to while `stage` lasts: halfway into the next
/// step's share, or nearly the end.
fn creep_cap(stage: Stage) -> f32 {
    let next = match stage {
        Stage::Connect => Some(Stage::SignIn),
        Stage::SignIn => Some(Stage::Enter),
        Stage::Enter => Some(Stage::Download),
        Stage::Download | Stage::Replay => None,
    };
    let (_, hi) = share(stage);
    next.map_or(0.985, |n| hi + (share(n).1 - hi) * 0.5)
}

#[derive(Debug, Clone, Copy)]
struct Star {
    /// Across the tunnel, -1 to 1.
    x: f32,
    y: f32,
    /// How far ahead, 1 the farthest.
    z: f32,
    color: [f32; 3],
}

/// The warp's state from frame to frame.
#[derive(Debug)]
pub struct Warp {
    stars: Vec<Star>,
    seed: u32,
    /// The progress line as shown, 0 to 1; it never goes back.
    shown: f32,
    stage: Option<Stage>,
    stage_at: f32,
    last: Option<f32>,
    /// The preparation on show, when it came up, and which step's list and
    /// where in it.
    phrase: &'static str,
    phrase_at: f32,
    phrase_stage: Option<Stage>,
    phrase_index: usize,
    /// Every preparation shown this visit, so none comes round again until
    /// its step's list is used up.
    said: Vec<&'static str>,
}

impl Default for Warp {
    fn default() -> Self {
        let seed = web_time::SystemTime::now()
            .duration_since(web_time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos() | 1);
        let mut warp = Self {
            stars: Vec::with_capacity(STARS),
            seed,
            shown: 0.0,
            stage: None,
            stage_at: 0.0,
            last: None,
            phrase: "",
            phrase_at: f32::NEG_INFINITY,
            phrase_stage: None,
            phrase_index: 0,
            said: Vec::new(),
        };
        for _ in 0..STARS {
            let s = warp.star(false);
            warp.stars.push(s);
        }
        warp
    }
}

impl Warp {
    fn random(&mut self) -> f32 {
        // xorshift: the stars only need to look scattered
        let mut x = self.seed;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.seed = x;
        (x >> 8) as f32 / (1u32 << 24) as f32
    }

    fn star(&mut self, fresh: bool) -> Star {
        let (mut x, mut y);
        loop {
            x = self.random() * 2.0 - 1.0;
            y = self.random() * 2.0 - 1.0;
            if x * x + y * y >= 0.004 {
                break;
            }
        }
        let z = if fresh {
            1.0
        } else {
            0.05 + self.random() * 0.95
        };
        // pale blue to violet-blue, like the page's hsl(195..235, 90%, 80%)
        let hue = self.random();
        let color = [0.62 + 0.18 * hue, 0.82 - 0.12 * hue, 1.0];
        Star { x, y, z, color }
    }

    /// Moves the progress line on. It only moves forward and never stands
    /// still: a step's downloads move it by their bytes, other steps ease it
    /// on toward the end of their share, and underneath both it creeps on by
    /// itself, slower the closer it gets to a little way into the next step.
    fn advance(&mut self, net: &Online, t: f32, dt: f32) {
        if self.stage != Some(net.stage) {
            self.stage = Some(net.stage);
            self.stage_at = t;
        }
        let wait = if self.phrase_stage == Some(net.stage) {
            PHRASE_EVERY
        } else {
            PHRASE_MIN
        };
        if t - self.phrase_at >= wait {
            self.say(net.stage, t);
        }
        let (lo, hi) = share(net.stage);
        let cap = creep_cap(net.stage);
        let target = match net.progress.filter(|_| net.stage == Stage::Download) {
            Some(p) => lo + (hi - lo) * p.clamp(0.0, 1.0),
            None => lo + (hi - lo) * 0.9 * (1.0 - (-(t - self.stage_at) / 2.0).exp()),
        };
        self.shown = move_line(self.shown, target, cap, dt);
    }

    /// The next of the ship's preparations: further on in `stage`'s list
    /// (from its start when the step is new), one of the next few not shown
    /// this visit, so a load shows as many as its time allows and the next one
    /// may show others. Nothing comes round again until the step's list is
    /// used up, which only a long wait does.
    fn say(&mut self, stage: Stage, t: f32) {
        let list = phrases(stage);
        let mut from = if self.phrase_stage == Some(stage) {
            self.phrase_index + 1
        } else {
            0
        };
        if list.iter().skip(from).all(|p| self.said.contains(p)) {
            from = 0;
            self.said.retain(|p| !list.contains(p));
        }
        // the next few not shown yet (skipping those that were: a step that
        // comes round again, after a zone sends the player on, goes on from
        // where it was)
        let ahead: Vec<usize> = (from..list.len())
            .filter(|&i| !self.said.contains(&list[i]))
            .take(3)
            .collect();
        // mostly the next one, sometimes one a little further on
        let pick = match ahead.as_slice() {
            [] => from.min(list.len().saturating_sub(1)),
            [only] => *only,
            [next, later @ ..] => {
                let roll = self.random();
                if roll < 0.6 {
                    *next
                } else {
                    later[((roll - 0.6) / 0.4 * later.len() as f32) as usize % later.len()]
                }
            }
        };
        let Some(&text) = list.get(pick) else {
            return;
        };
        self.phrase = text;
        self.phrase_index = pick;
        self.phrase_stage = Some(stage);
        self.phrase_at = t;
        self.said.push(text);
    }

    /// Draws the screen at `t` seconds since it opened.
    pub fn draw(
        &mut self,
        c: &Canvas,
        r: &mut Renderer,
        lettering: &mut Lettering,
        net: &Online,
        t: f32,
    ) {
        let dt = self.last.map_or(0.0, |l| (t - l).clamp(0.0, 0.05));
        self.last = Some(t);
        self.advance(net, t, dt);
        let v = tunnel_speed(self.shown, crate::game::banner_seq::reduced_motion());
        let (vw, vh) = (c.view_w, c.view_h);
        c.rect(r, 0.0, 0.0, vw, vh, BACKGROUND);
        let (cx, cy) = (vw / 2.0, vh / 2.0);
        let reach = (vw * vw + vh * vh).sqrt() * 0.32;
        glow(c, r, cx, cy, reach * (0.5 + v * 0.4), v.min(1.0));
        self.streaks(c, r, (cx, cy), reach, v, dt);
        self.words(c, r, lettering, net, t);
    }

    fn streaks(
        &mut self,
        c: &Canvas,
        r: &mut Renderer,
        (cx, cy): (f32, f32),
        reach: f32,
        v: f32,
        dt: f32,
    ) {
        let trail = 0.012 + v * 0.07;
        let (vw, vh) = (c.view_w, c.view_h);
        for i in 0..self.stars.len() {
            let mut s = self.stars[i];
            s.z -= v * dt;
            let hx = cx + s.x / s.z.max(0.001) * reach;
            let hy = cy + s.y / s.z.max(0.001) * reach;
            if s.z <= 0.02 || hx < -40.0 || hy < -40.0 || hx > vw + 40.0 || hy > vh + 40.0 {
                self.stars[i] = self.star(true);
                continue;
            }
            self.stars[i] = s;
            let tz = (s.z + trail).min(1.2);
            let tx = cx + s.x / tz * reach;
            let ty = cy + s.y / tz * reach;
            let near = 1.0 - s.z;
            let size = (0.6 + near * 1.8).round().max(1.0);
            let alpha = (0.15 + near * 2.0).min(1.0);
            let bright = 0.75 + 0.25 * near;
            let (dx, dy) = (hx - tx, hy - ty);
            let n = ((dx.abs().max(dy.abs()) / size).ceil() as usize).clamp(1, DOTS);
            for d in 0..=n {
                let f = d as f32 / n as f32;
                // brightest at the head, fading along the tail
                let a = alpha * (0.15 + 0.85 * f);
                c.rect(
                    r,
                    (tx + dx * f - size / 2.0).floor(),
                    (ty + dy * f - size / 2.0).floor(),
                    size,
                    size,
                    [
                        s.color[0] * bright,
                        s.color[1] * bright,
                        s.color[2] * bright,
                        a,
                    ],
                );
            }
        }
    }

    /// The arena's name, the word for this step, the progress line, and how to
    /// give up.
    fn words(&self, c: &Canvas, r: &mut Renderer, lettering: &mut Lettering, net: &Online, t: f32) {
        let (text, u) = lettering.get(r);
        let name = match (net.stage, net.arena_name()) {
            (Stage::Replay, _) => "replay".to_string(),
            (_, Some(arena)) => arena.to_string(),
            (_, None) => "public".to_string(),
        }
        .to_uppercase();
        // Text is set in the window's own pixels; the stars and the line in
        // the game's.
        let (cx, cy) = (c.view_w * c.scale / 2.0, c.view_h * c.scale / 2.0);
        // as big as fits: the name's own size, the cover's, or cut short
        let room = c.view_w * c.scale - 24.0 * u;
        let style = if text.width(Style::Arena, &name) <= room {
            Style::Arena
        } else {
            Style::Cover
        };
        let name = text.fit(style, &name, room);
        let tall = text.line(style);
        let top = (cy - tall / 2.0 - 10.0 * u).floor();

        let small = text.line(Style::Spaced);
        centred(
            text,
            r,
            Style::Spaced,
            (cx, top - small - 6.0 * u),
            [ACCENT[0], ACCENT[1], ACCENT[2], 0.85],
            "ENTERING",
        );
        // a halo behind the name: the same letters in the accent, a pixel out
        // each way
        let halo = [ACCENT[0], ACCENT[1], ACCENT[2], 0.35];
        let px = u.round().max(1.0);
        for (ox, oy) in [(-px, 0.0), (px, 0.0), (0.0, -px), (0.0, px)] {
            centred(text, r, style, (cx + ox, top + oy), halo, &name);
        }
        centred(text, r, style, (cx, top), INK, &name);

        // the progress line, in game pixels: blue into cyan into white at the
        // head
        let lw = (c.view_w * 0.5).clamp(80.0, 240.0).floor();
        let lx = (c.view_w / 2.0 - lw / 2.0).floor();
        let ly = ((top + tall + 14.0 * u) / c.scale).floor();
        c.rect(r, lx, ly, lw, 1.0, [1.0, 1.0, 1.0, 0.12]);
        let fill = (lw * self.shown).floor();
        if fill > 0.0 {
            let parts = [
                (0.0, [0.16, 0.48, 1.0]),
                (0.6, [0.44, 0.89, 0.98]),
                (0.92, [1.0, 1.0, 1.0]),
            ];
            for (i, (from, col)) in parts.iter().enumerate() {
                let to = parts.get(i + 1).map_or(1.0, |n| n.0);
                let a = (fill * from).floor();
                let b = (fill * to).floor();
                if b > a {
                    c.rect(r, lx + a, ly, b - a, 1.0, [col[0], col[1], col[2], 1.0]);
                }
            }
            c.rect(
                r,
                lx + fill - 2.0,
                ly - 1.0,
                3.0,
                3.0,
                [0.7, 0.95, 1.0, 0.5],
            );
        }

        // what the ship is getting ready, faded in as it changes
        let fade = ((t - self.phrase_at) / 0.25).clamp(0.0, 1.0);
        centred(
            text,
            r,
            Style::Spaced,
            (cx, (ly + 1.0) * c.scale + 10.0 * u),
            [MUTED[0], MUTED[1], MUTED[2], fade],
            &self.phrase.to_uppercase(),
        );
        let esc = "Esc to cancel";
        centred(
            text,
            r,
            Style::Small,
            (cx, c.view_h * c.scale - 24.0 * u - text.line(Style::Small)),
            DIM,
            esc,
        );
    }
}

/// The light ahead: discs, faint and fainter outward, stacked so together they
/// read as a soft round glow, brighter the faster the ship goes.
fn glow(c: &Canvas, r: &mut Renderer, cx: f32, cy: f32, radius: f32, v: f32) {
    // Many faint discs, each a little smaller and whiter: their edges are too
    // faint to see one by one, so what shows is a falloff rather than rings.
    const LAYERS: usize = 18;
    for i in 0..LAYERS {
        let f = i as f32 / (LAYERS - 1) as f32;
        let k = 1.0 - 0.92 * f;
        let alpha = (0.006 + 0.012 * f) * (0.5 + v);
        let col = [0.16 + 0.6 * f * f, 0.35 + 0.57 * f, 1.0];
        disc(c, r, cx, cy, radius * k, [col[0], col[1], col[2], alpha]);
    }
}

/// A filled disc of thin bands.
fn disc(c: &Canvas, r: &mut Renderer, cx: f32, cy: f32, radius: f32, color: [f32; 4]) {
    let band = (radius / 40.0).max(2.0).floor();
    let mut y = -radius;
    while y < radius {
        let mid = y + band / 2.0;
        let half = (radius * radius - mid * mid).max(0.0).sqrt();
        c.rect(
            r,
            (cx - half).floor(),
            (cy + y).floor(),
            (half * 2.0).floor(),
            band,
            color,
        );
        y += band;
    }
}

/// `s` in `style`, centred on `at.0` with the top of its line at `at.1`, in
/// the window's pixels.
fn centred(text: &Text, r: &mut Renderer, style: Style, at: (f32, f32), rgba: [f32; 4], s: &str) {
    let w = text.width(style, s);
    text.draw(r, style, (at.0 - w / 2.0).floor(), at.1.floor(), rgba, s);
}

/// The screen's type, set for the window's size and kept from one way in to
/// the next; set again when the window changes size.
#[derive(Default)]
pub struct Lettering {
    built_for: (u32, u32),
    text: Option<(Text, f32)>,
}

impl Lettering {
    /// The type for the window as it is now, and how many of the window's
    /// pixels one of the lobby's layout pixels is.
    fn get(&mut self, r: &mut Renderer) -> (&Text, f32) {
        let size = r.size();
        if self.built_for != size {
            self.release(r);
        }
        self.built_for = size;
        let (text, u) = self.text.get_or_insert_with(|| {
            let u = Frame::fit(size.0, size.1).u;
            (Text::new(r, u), u)
        });
        (text, *u)
    }

    /// Frees the type's texture, until the screen is drawn again.
    pub fn release(&mut self, r: &mut Renderer) {
        if let Some((t, _)) = self.text.take() {
            t.release(r);
        }
        self.built_for = (0, 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With motion reduced the tunnel keeps one slow speed all the way in;
    /// without, it starts at a cruise and rises with the line.
    #[test]
    fn reduced_motion_keeps_the_tunnel_at_one_slow_speed() {
        let steps: Vec<f32> = (0..=20).map(|i| i as f32 / 20.0).collect();
        for &shown in &steps {
            assert_eq!(tunnel_speed(shown, true), STEADY, "reduced, at {shown}");
        }
        let full: Vec<f32> = steps.iter().map(|&s| tunnel_speed(s, false)).collect();
        for pair in full.windows(2) {
            assert!(pair[1] > pair[0], "rises with the line: {full:?}");
        }
        assert!(
            full[0] > STEADY,
            "the reduced speed is slower than the cruise"
        );
    }

    #[test]
    fn the_steps_share_the_line_in_order_and_fill_it() {
        let steps = [Stage::Connect, Stage::SignIn, Stage::Enter, Stage::Download];
        let mut end = share(steps[0]).0;
        for s in steps {
            let (lo, hi) = share(s);
            assert_eq!(lo, end, "{s:?} starts where the last ended");
            assert!(hi > lo);
            end = hi;
        }
        assert_eq!(end, 1.0);
    }

    #[test]
    fn the_line_creeps_on_but_not_past_its_cap_and_phrases_change() {
        // Nothing reports for a long while: the line still moves every frame,
        // into the next step's share, and stops short of its cap.
        let (lo, hi) = share(Stage::Connect);
        let cap = creep_cap(Stage::Connect);
        let mut shown = lo;
        for _ in 0..4000 {
            let next = move_line(shown, lo, cap, 0.05);
            assert!(next > shown || next == cap, "stood still at {shown}");
            assert!(next <= cap);
            shown = next;
        }
        assert!(shown > hi, "it crept into the next share");
        // A real figure ahead of the creep pulls it on faster, but not past the cap.
        assert!(move_line(lo, hi, cap, 0.05) > move_line(lo, lo, cap, 0.05));
        assert_eq!(move_line(cap, 1.0, cap, 0.05), cap);

        // The preparations go forward through a step's list, none twice,
        // until it is used up; then it starts over at the top. The picks are
        // random, so this runs over many fixed seeds rather than whatever the
        // clock gives: one clock in three used to land on the case where a
        // jump onto the last phrase starts the list over at a phrase it had
        // skipped, which is the start-over, not a step back.
        let at = |p| DOWNLOAD.iter().position(|q| *q == p).unwrap();
        let mut warp = Warp::default();
        for seed in (1..2000u32).step_by(2) {
            warp = Warp {
                seed,
                ..Warp::default()
            };
            let mut seen: Vec<&str> = Vec::new();
            loop {
                warp.say(Stage::Download, seen.len() as f32);
                match seen.last() {
                    Some(&last) if at(warp.phrase) <= at(last) => break,
                    _ => {}
                }
                assert!(!seen.contains(&warp.phrase), "seed {seed}: said twice");
                seen.push(warp.phrase);
                assert!(
                    seen.len() <= DOWNLOAD.len(),
                    "seed {seed}: never started over"
                );
            }
            assert!(
                seen.len() >= DOWNLOAD.len() / 3,
                "seed {seed}: skipped too many: {seen:?}"
            );
            assert!(
                warp.phrase_index <= 2,
                "seed {seed}: started over near the top"
            );
        }
        // a new step starts near the top of its own list
        warp.say(Stage::Enter, 99.0);
        assert!(warp.phrase_index <= 2 && ENTER.contains(&warp.phrase));
    }

    #[test]
    fn a_step_that_comes_round_again_says_something_new() {
        // A zone that sends the player on starts the way in again at
        // Connect: its preparations go on from those not shown yet, rather
        // than from the top.
        for seed in (1..2000u32).step_by(2) {
            let mut warp = Warp {
                seed,
                ..Warp::default()
            };
            let mut seen = Vec::new();
            for t in 0..3 {
                warp.say(Stage::Connect, t as f32);
                seen.push(warp.phrase);
            }
            warp.say(Stage::SignIn, 3.0);
            warp.say(Stage::Connect, 4.0);
            assert!(
                !seen.contains(&warp.phrase),
                "seed {seed}: {} again after {seen:?}",
                warp.phrase
            );
        }
    }

    #[test]
    fn stars_start_inside_the_tunnel_and_off_its_axis() {
        let warp = Warp::default();
        assert_eq!(warp.stars.len(), STARS);
        for s in &warp.stars {
            assert!((-1.0..=1.0).contains(&s.x) && (-1.0..=1.0).contains(&s.y));
            assert!(s.x * s.x + s.y * s.y >= 0.004);
            assert!((0.05..=1.0).contains(&s.z));
        }
    }
}
