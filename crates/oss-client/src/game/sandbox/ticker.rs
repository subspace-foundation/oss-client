//! The help ticker (Esc then F6): short tips about the game's keys and
//! commands, one at a time, moving right to left along the line above the
//! message log.
//!
//! The original client has one, on the same key. Its tips are not copied:
//! ours are in `help/tips.txt`, written for this client, and `%K` in them
//! shows the player's own key the way the help pages do. It is off unless the
//! player turns it on, so nobody gets a moving line they did not ask for.

use super::Sandbox;
use crate::game::input::Bindings;
use crate::game::view::{Canvas, color};
use crate::gfx::Renderer;

/// The tips, one a line; `#` lines are notes.
const TIPS: &str = include_str!("help/tips.txt");
/// How fast a tip moves, in HUD units a second.
const SPEED: f32 = 60.0;
/// The width of one character of the HUD font.
const CHAR_W: f32 = 8.0;
/// The tips' colour.
const COLOUR: u32 = color::GREEN;

/// The tips as written, notes left out.
fn raw_tips() -> impl Iterator<Item = &'static str> {
    TIPS.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
}

/// Where the ticker is: which tip, and how far it has moved since it came in
/// at the right-hand end.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct Ticker {
    tip: usize,
    moved: f32,
}

impl Ticker {
    /// Time passing while it shows.
    pub(super) fn advance(&mut self, secs: f32) {
        self.moved += secs * SPEED;
    }

    /// The tip to show on a line `width` units wide, given `chars` long, and
    /// the x of its first character from the line's left. A tip that has
    /// gone off the left end gives way to the next one, coming in on the
    /// right; `count` is how many tips there are.
    fn place(&mut self, width: f32, chars: impl Fn(usize) -> usize, count: usize) -> (usize, f32) {
        if count == 0 {
            return (0, width);
        }
        self.tip %= count;
        while self.moved > width + chars(self.tip) as f32 * CHAR_W {
            self.moved -= width + chars(self.tip) as f32 * CHAR_W;
            self.tip = (self.tip + 1) % count;
        }
        (self.tip, width - self.moved)
    }
}

/// One tip as it reads: `%K` and a key name becomes the player's key, `%%`
/// a percent sign. `None` when `key` has no key for a name in it.
pub(super) fn tip_text(raw: &str, key: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        match (c, chars.peek().copied()) {
            ('%', Some('%')) => {
                chars.next();
                out.push('%');
            }
            ('%', Some('K')) => {
                chars.next();
                let mut name = String::new();
                while let Some(&n) = chars.peek().filter(|n| !n.is_whitespace()) {
                    name.push(n);
                    chars.next();
                }
                out.push_str(&key(&name)?);
            }
            _ => out.push(c),
        }
    }
    Some(out)
}

/// Every tip with the player's own keys in it, leaving out a tip about a key
/// the player has unbound.
pub(super) fn tips(bindings: &Bindings) -> Vec<String> {
    let key = |name: &str| super::help::bound_key_text(bindings, name);
    raw_tips().filter_map(|t| tip_text(t, &key)).collect()
}

impl Sandbox {
    /// Whether the ticker is on screen: Esc+F6 has it on, and none of the
    /// client's own menus or pages is up.
    pub(super) fn ticker_shown(&self) -> bool {
        self.display.help_ticker && !self.client_menu_open()
    }

    /// The ticker on the line at `y`, from 4 past the log's left edge
    /// `left` across `cols` characters, the log's own width. Only whole characters inside the line are drawn,
    /// so a tip comes in and goes out at the ends of the line.
    pub(super) fn draw_ticker(
        &mut self,
        c: &Canvas,
        r: &mut Renderer,
        left: f32,
        y: f32,
        cols: usize,
    ) {
        if !self.ticker_shown() {
            return;
        }
        if self.tips.is_empty() {
            self.tips = tips(&self.bindings);
        }
        let width = cols as f32 * CHAR_W;
        let tips = &self.tips;
        let (i, x0) = self
            .ticker
            .place(width, |i| tips[i].chars().count(), tips.len());
        let Some(tip) = tips.get(i) else {
            return;
        };
        let first = ((-x0) / CHAR_W).ceil().max(0.0) as usize;
        let shown: String = tip
            .chars()
            .enumerate()
            .skip(first)
            .take_while(|(n, _)| x0 + (*n as f32 + 1.0) * CHAR_W <= width)
            .map(|(_, ch)| ch)
            .collect();
        if !shown.is_empty() {
            let x = left + 4.0 + (x0 + first as f32 * CHAR_W).round();
            c.text(r, x, y, COLOUR, &shown);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CHAR_W, SPEED, Ticker, raw_tips, tip_text, tips};
    use crate::game::input::Bindings;

    /// A tip comes in at the right-hand end, moves left at a steady speed,
    /// and once it is off the left end the next comes in; after the last,
    /// the first again.
    #[test]
    fn tips_move_left_and_follow_each_other() {
        let mut t = Ticker::default();
        let len = |_| 10usize;
        assert_eq!(t.place(400.0, len, 3), (0, 400.0), "starts at the right");
        t.advance(1.0);
        assert_eq!(t.place(400.0, len, 3), (0, 400.0 - SPEED));
        // Off the left end: the line and the tip's own length.
        let through = (400.0 + 10.0 * CHAR_W) / SPEED;
        t.advance(through - 1.0 + 0.01);
        let (tip, x) = t.place(400.0, len, 3);
        assert_eq!(tip, 1, "the next tip");
        assert!(x > 399.0 && x <= 400.0, "{x}");
        t.advance(2.0 * through);
        assert_eq!(t.place(400.0, len, 3).0, 0, "round to the first");
    }

    /// `%K` becomes the player's key, `%%` a percent sign, and the rest is
    /// as written.
    #[test]
    fn a_tip_shows_the_players_own_keys() {
        let key = |n: &str| Some(format!("<{n}>"));
        assert_eq!(
            tip_text("%KB_BOMB drops a bomb", &key).as_deref(),
            Some("<B_BOMB> drops a bomb")
        );
        assert_eq!(
            tip_text("100%% sure, %KEsc", &key).as_deref(),
            Some("100% sure, <Esc>")
        );
        assert_eq!(tip_text("%KB_BOMB drops a bomb", &|_| None), None);
    }

    /// A tip about a key the player has unbound is left out, not shown with
    /// "(unbound)" in it; the others stay.
    #[test]
    fn a_tip_for_an_unbound_key_is_left_out() {
        let all = tips(&Bindings::default());
        let mut bindings = Bindings::default();
        bindings.set(crate::game::input::Action::Bomb, Vec::new());
        let left = tips(&bindings);
        assert!(left.len() < all.len());
        assert!(left.iter().all(|t| !t.contains("(unbound)")), "{left:?}");
        assert!(left.iter().all(|t| !t.contains("drops a bomb")), "{left:?}");
    }

    /// The spectator's keys are told in the ticker (there is no line on
    /// screen for them): following names the player's own gun key.
    #[test]
    fn the_ticker_tells_a_spectator_how_to_follow() {
        use crate::game::input::Action;
        let mut bindings = Bindings::default();
        let gun = bindings.label(Action::Gun);
        let follow = |b: &Bindings| {
            tips(b)
                .into_iter()
                .find(|t| t.starts_with("While spectating") && t.contains("follows"))
        };
        let tip = follow(&bindings).expect("a tip on following");
        assert!(tip.contains(&gun), "{tip:?} names {gun}");
        bindings.set(Action::Gun, Vec::new());
        assert_eq!(follow(&bindings), None, "no gun key, no tip");
    }

    /// Every tip names only keys the client knows, and with the default keys
    /// fits on the log's line at 640 wide, so it can be read whole.
    #[test]
    fn every_tip_reads_and_fits_at_640() {
        assert!((15..=30).contains(&raw_tips().count()));
        let cols = super::super::chat_columns(640.0, true);
        for tip in tips(&Bindings::default()) {
            assert!(!tip.contains("(no key)"), "{tip}");
            assert!(!tip.contains('%'), "{tip}");
            assert!(tip.chars().count() <= cols, "{tip:?} is over {cols}");
        }
    }
}
