//! Snapping, as an aid to placing HUD parts in the layout editor.
//!
//! A part dragged near another part's edge, or the screen's, snaps flush
//! beside it, clear of the other part. It is a pull, not a wall: each step of
//! a drag is snapped from where the pointer really is, so a part dragged on
//! past [`SNAP`] leaves the edge, and goes where it is let go, over another
//! part if that is where the player puts it. Nothing here refuses or undoes
//! an overlap. The editor turns snapping off while Shift is held, by not
//! calling these.
//!
//! Everything is in whole HUD units, the units the interface is drawn in, so
//! the distance grows with the interface size as everything else does.

use oss_sandbox::hud_slots::Rect;

/// How near, in HUD units, an edge comes to another before it snaps flush.
pub const SNAP: i32 = 6;

/// A line the editor draws while a part is snapped to it: a vertical line at
/// `x`, or a horizontal one at `y`, across the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Guide {
    Vertical(i32),
    Horizontal(i32),
}

/// One axis of a rect: its low edge and its length.
#[derive(Clone, Copy)]
struct Span {
    lo: i32,
    len: i32,
}

impl Span {
    fn hi(self) -> i32 {
        self.lo + self.len
    }
}

fn spans(r: &Rect, vertical: bool) -> (Span, Span) {
    let x = Span { lo: r.x, len: r.w };
    let y = Span { lo: r.y, len: r.h };
    if vertical { (y, x) } else { (x, y) }
}

/// Whether two spans meet or come within [`SNAP`] of meeting: only then is
/// another part beside this one, and worth snapping to.
fn near(a: Span, b: Span) -> bool {
    a.lo < b.hi() + SNAP && b.lo < a.hi() + SNAP
}

/// The lines a span's low edge may snap to (the screen's start, and the far
/// side of each part beside it) and its high edge may snap to (the screen's
/// end, and the near side of each part beside it), on one axis.
fn lines(r: &Rect, others: &[Rect], size: i32, vertical: bool) -> (Vec<i32>, Vec<i32>) {
    let (_, across) = spans(r, vertical);
    let (mut lo, mut hi) = (vec![0], vec![size]);
    for o in others.iter().filter(|o| o.w > 0 && o.h > 0) {
        let (along, o_across) = spans(o, vertical);
        if near(across, o_across) {
            lo.push(along.hi());
            hi.push(along.lo);
        }
    }
    (lo, hi)
}

/// The nearest of `lines` to `edge` within [`SNAP`], as (how far to move,
/// the line).
fn nearest(edge: i32, lines: &[i32]) -> Option<(i32, i32)> {
    lines
        .iter()
        .map(|&l| (l - edge, l))
        .filter(|(d, _)| d.abs() <= SNAP)
        .min_by_key(|(d, l)| (d.abs(), *l))
}

fn guide(vertical: bool, at: i32) -> Guide {
    if vertical {
        Guide::Horizontal(at)
    } else {
        Guide::Vertical(at)
    }
}

/// A part being moved, at `r`: moved flush against the nearest edge within
/// [`SNAP`] on each axis, if there is one, with the lines it snapped to.
/// `others` are the other parts on screen, `screen` its size.
pub fn snap_move(r: Rect, others: &[Rect], screen: (i32, i32)) -> (Rect, Vec<Guide>) {
    let mut r = r;
    let mut guides = Vec::new();
    for vertical in [false, true] {
        let size = if vertical { screen.1 } else { screen.0 };
        let (lo, hi) = lines(&r, others, size, vertical);
        let (along, _) = spans(&r, vertical);
        let best = [nearest(along.lo, &lo), nearest(along.hi(), &hi)]
            .into_iter()
            .flatten()
            .min_by_key(|(d, l)| (d.abs(), *l));
        if let Some((d, line)) = best {
            if vertical {
                r.y += d;
            } else {
                r.x += d;
            }
            guides.push(guide(vertical, line));
        }
    }
    (r, guides)
}

/// A part being resized from its bottom right corner, at `r`: its right and
/// bottom edges moved flush against the nearest edge within [`SNAP`], with
/// the lines they snapped to. Its top left stays where it is.
pub fn snap_resize(r: Rect, others: &[Rect], screen: (i32, i32)) -> (Rect, Vec<Guide>) {
    let mut r = r;
    let mut guides = Vec::new();
    for vertical in [false, true] {
        let size = if vertical { screen.1 } else { screen.0 };
        let (_, hi) = lines(&r, others, size, vertical);
        let (along, _) = spans(&r, vertical);
        // Only lines past the part's own start: an edge can't snap behind it.
        let hi: Vec<i32> = hi.into_iter().filter(|&l| l > along.lo).collect();
        if let Some((d, line)) = nearest(along.hi(), &hi) {
            if vertical {
                r.h += d;
            } else {
                r.w += d;
            }
            guides.push(guide(vertical, line));
        }
    }
    (r, guides)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (i32, i32) = (640, 480);

    /// A part 5 short of another's left edge snaps flush beside it, clear of
    /// it, and the line it snapped to is the one to draw.
    #[test]
    fn a_part_near_another_snaps_flush_beside_it() {
        let other = Rect::new(300, 100, 50, 50);
        let (r, guides) = snap_move(Rect::new(225, 110, 70, 20), &[other], SCREEN);
        assert_eq!(
            r,
            Rect::new(230, 110, 70, 20),
            "its right edge on the other's left"
        );
        assert!(!r.overlaps(&other));
        assert_eq!(guides, vec![Guide::Vertical(300)]);
        // From the other side: its left edge on the other's right.
        let (r, _) = snap_move(Rect::new(354, 110, 70, 20), &[other], SCREEN);
        assert_eq!(r.x, 350);
    }

    /// Past the distance the part is left where it is: dragging on breaks
    /// the snap. One more step, and the drop lands where it is let go.
    #[test]
    fn dragging_further_breaks_the_snap() {
        let other = Rect::new(300, 100, 50, 50);
        let at = |x| snap_move(Rect::new(x, 110, 70, 20), &[other], SCREEN);
        assert_eq!(at(230 - SNAP).0.x, 230, "just inside the distance: snapped");
        let (r, guides) = at(230 - SNAP - 1);
        assert_eq!(
            r.x,
            230 - SNAP - 1,
            "just past it: where the pointer put it"
        );
        assert!(guides.is_empty());
    }

    /// Overlap is the player's to choose: a part dragged well into another
    /// stays there, overlapping.
    #[test]
    fn a_part_dragged_onto_another_stays_on_it() {
        let other = Rect::new(300, 100, 50, 50);
        let (r, guides) = snap_move(Rect::new(310, 110, 20, 20), &[other], SCREEN);
        assert_eq!(r, Rect::new(310, 110, 20, 20));
        assert!(r.overlaps(&other) && guides.is_empty());
    }

    /// The screen's edges pull as a part's do, on both axes at once.
    #[test]
    fn the_screen_edges_snap_too() {
        let (r, guides) = snap_move(Rect::new(3, 476 - 20, 40, 20), &[], SCREEN);
        assert_eq!(r, Rect::new(0, 460, 40, 20), "into the bottom left corner");
        assert_eq!(guides, vec![Guide::Vertical(0), Guide::Horizontal(480)]);
        let (r, _) = snap_move(Rect::new(640 - 40 - 4, 200, 40, 20), &[], SCREEN);
        assert_eq!(r.x, 600, "flush with the right edge");
    }

    /// A part far away on the other axis isn't beside this one, so its edge
    /// doesn't pull: only parts the moving one would sit next to.
    #[test]
    fn only_a_part_alongside_pulls() {
        let other = Rect::new(300, 400, 50, 50);
        let (r, guides) = snap_move(Rect::new(226, 110, 70, 20), &[other], SCREEN);
        assert_eq!(r.x, 226);
        assert!(guides.is_empty());
    }

    /// Hidden and closed parts take no room (an empty rect) and pull nothing.
    #[test]
    fn an_empty_part_pulls_nothing() {
        let (r, _) = snap_move(
            Rect::new(226, 110, 70, 20),
            &[Rect::new(300, 100, 0, 0)],
            SCREEN,
        );
        assert_eq!(r.x, 226);
    }

    /// Resizing pulls the moving edges the same way, and only those: the
    /// top left stays put.
    #[test]
    fn resizing_snaps_the_moving_edges() {
        let right = Rect::new(300, 100, 50, 50);
        let below = Rect::new(100, 200, 50, 50);
        let (r, guides) = snap_resize(Rect::new(100, 100, 196, 97), &[right, below], SCREEN);
        assert_eq!(
            r,
            Rect::new(100, 100, 200, 100),
            "flush with both neighbours"
        );
        assert_eq!(guides, vec![Guide::Vertical(300), Guide::Horizontal(200)]);
        // And past the distance, the size the pointer gave.
        let (r, guides) = snap_resize(Rect::new(100, 100, 180, 80), &[right, below], SCREEN);
        assert_eq!(r, Rect::new(100, 100, 180, 80));
        assert!(guides.is_empty());
    }

    /// The screen's far edges pull a resize too.
    #[test]
    fn resizing_snaps_to_the_screen() {
        let (r, _) = snap_resize(Rect::new(500, 300, 137, 178), &[], SCREEN);
        assert_eq!(r, Rect::new(500, 300, 140, 180));
    }
}
