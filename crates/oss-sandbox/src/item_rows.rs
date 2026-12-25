//! Item rows (lua-client-api 0.20.0): rows a pack adds to the client's item
//! column with `ui.item_row`, in the client's own item frame. They continue
//! the `items` slot wherever it is, so the player places them by placing the
//! column. This module places them: during the hook, for what `ui.item_row`
//! returns, and in every frame after it, for the `item_rows` operation (the
//! client draws them where it says, and runs the hook again when a row would
//! be somewhere else than its call returned).

/// A rect in HUD units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    /// Whether the two overlap. Rects that only touch do not.
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

/// The `items` slot as the client draws it this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Items {
    pub at: Rect,
    /// Turned into a row: the rows go on to its right.
    pub row: bool,
}

/// What places a frame's item rows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Column {
    /// The screen's size in HUD units.
    pub width: f64,
    pub height: f64,
    /// The `items` slot, or `None` while the client draws no item column of
    /// its own (dead, spectating, the slot not shown, or drawn `own` or
    /// `hidden` by its owner).
    pub items: Option<Items>,
    /// The client's item frame, `(w, h)`: each row's size.
    pub frame: (f64, f64),
    /// The shown `chat` slot's lines, or `None`.
    pub chat: Option<Rect>,
}

/// The test host's item frame when it gives none.
pub const DEFAULT_FRAME: (f64, f64) = (24.0, 25.0);

/// The page's `cooldown` and `count` ranges.
pub const MAX_COUNT: u32 = 9999;

/// One row a hook asked for, as the client keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub icon: String,
    pub count: Option<u32>,
    /// Seconds, from the run that asked.
    pub cooldown: Option<f64>,
    pub id: Option<String>,
    /// What `ui.item_row` returned for it: its rect, or `None` for `nil`.
    pub returned: Option<Rect>,
}

/// A row placed in a frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub at: Rect,
    /// Time is left of its cooldown: drawn dimmed.
    pub dim: bool,
    /// What its count tab shows, or `None` for nothing.
    pub tab: Option<u32>,
}

impl Column {
    /// Where the `n`th row of the frame goes (the first is 0, counting the
    /// rows earlier packs drew), or `None` when it isn't drawn: no column,
    /// or it, or a row before it, would not be wholly on screen or would
    /// overlap the chat lines.
    pub fn place(&self, n: usize) -> Option<Rect> {
        if (0..n).all(|k| self.spot(k).is_some()) {
            self.spot(n)
        } else {
            None
        }
    }

    /// The `k`th row's rect, judged alone.
    fn spot(&self, k: usize) -> Option<Rect> {
        let items = self.items?;
        let (fw, fh) = self.frame;
        let a = items.at;
        let k = k as f64;
        let r = if items.row {
            Rect {
                x: a.x + a.w + k * fw,
                y: a.y + a.h - fh,
                w: fw,
                h: fh,
            }
        } else {
            Rect {
                x: a.x + a.w - fw,
                y: a.y + a.h + k * fh,
                w: fw,
                h: fh,
            }
        };
        let on_screen =
            r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= self.width && r.y + r.h <= self.height;
        let clear = self.chat.is_none_or(|c| !r.overlaps(&c));
        (on_screen && clear).then_some(r)
    }
}

/// The `item_rows` operation: a pack's kept `rows` placed in this frame,
/// after `before` rows of earlier packs, `elapsed` seconds after the run
/// that asked for them; and whether any is somewhere else than its call
/// returned, so the hook runs again.
pub fn item_rows(
    column: &Column,
    before: usize,
    rows: &[Row],
    elapsed: f64,
) -> (Vec<Option<Placed>>, bool) {
    let mut rerun = false;
    let placed = rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let at = column.place(before + i);
            rerun |= at != r.returned;
            at.map(|at| {
                let left = r.cooldown.map_or(0.0, |c| c - elapsed);
                let dim = left > 0.0;
                Placed {
                    at,
                    dim,
                    tab: if dim {
                        Some(left.ceil() as u32)
                    } else {
                        r.count
                    },
                }
            })
        })
        .collect();
    (placed, rerun)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column(items: Option<(f64, f64, f64, f64, bool)>) -> Column {
        Column {
            width: 1280.0,
            height: 800.0,
            items: items.map(|(x, y, w, h, row)| Items {
                at: Rect { x, y, w, h },
                row,
            }),
            frame: DEFAULT_FRAME,
            chat: None,
        }
    }

    #[test]
    fn rows_continue_the_column_and_stop_for_good() {
        let mut c = column(Some((0.0, 300.0, 36.0, 100.0, false)));
        assert_eq!(
            c.place(0),
            Some(Rect {
                x: 12.0,
                y: 400.0,
                w: 24.0,
                h: 25.0
            })
        );
        assert_eq!(
            c.place(1),
            Some(Rect {
                x: 12.0,
                y: 425.0,
                w: 24.0,
                h: 25.0
            })
        );
        // The chat lines are under the second: it and every later row are nil,
        // even one that would be clear of them.
        c.chat = Some(Rect {
            x: 0.0,
            y: 430.0,
            w: 40.0,
            h: 10.0,
        });
        assert_eq!(c.place(1), None);
        assert_eq!(c.place(2), None);
        assert_eq!(c.place(9), None);
        assert!(c.place(0).is_some());
    }

    #[test]
    fn a_cooldown_counts_down_and_then_shows_the_count() {
        let c = column(Some((0.0, 300.0, 36.0, 100.0, false)));
        let row = |cooldown, count| Row {
            icon: "a.png".into(),
            count,
            cooldown,
            id: None,
            returned: c.place(0),
        };
        let (p, rerun) = item_rows(&c, 0, &[row(Some(2.5), Some(4))], 0.0);
        assert_eq!(
            (p[0].unwrap().dim, p[0].unwrap().tab, rerun),
            (true, Some(3), false)
        );
        let (p, _) = item_rows(&c, 0, &[row(Some(2.5), Some(4))], 2.5);
        assert_eq!((p[0].unwrap().dim, p[0].unwrap().tab), (false, Some(4)));
        let (p, _) = item_rows(&c, 0, &[row(Some(2.5), None)], 3.0);
        assert_eq!((p[0].unwrap().dim, p[0].unwrap().tab), (false, None));
    }
}
