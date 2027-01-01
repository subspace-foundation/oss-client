//! Who owns each HUD slot and where it is: lua-client-api 0.23.0's
//! [HUD slots](https://github.com/subspace-foundation/subspace-extensions/blob/main/spec/lua-client-api.md#hud-slots-api-2)
//! and its `hud_slots` operation.
//!
//! Everything here is in whole HUD units. [`resolve`] takes the classic
//! rects the client draws its parts in, the player's pins, the packs'
//! requests and panels and the zone's `HUD_POLICY`, and gives every slot's
//! rect, whether it is shown and who has it, and whether each request got
//! its slot. [`events`] compares two results for the `on_hud_slot` calls a
//! change makes, and [`refs`] gives the `ui.ref` points on the resolved
//! slots.
//!
//! The client keeps one [`Board`] for every pack: the packs' requests and
//! panels as they make them, resolved on each change. It tells
//! `on_hud_slot` from what each pack was last told
//! ([`Board::take_events`]), not from [`events`], so a slot that changes
//! hands and back between two looks makes no call.

use std::collections::{BTreeMap, HashMap};

/// The slots of the slot table, in `HUD_POLICY` bit order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    EnergyBar,
    EnergyNumber,
    Effects,
    Status,
    Items,
    Weapons,
    Radar,
    StatBox,
    Chat,
    CentreNote,
}

impl Slot {
    /// Every slot, in table order.
    pub const ALL: [Slot; 10] = [
        Slot::EnergyBar,
        Slot::EnergyNumber,
        Slot::Effects,
        Slot::Status,
        Slot::Items,
        Slot::Weapons,
        Slot::Radar,
        Slot::StatBox,
        Slot::Chat,
        Slot::CentreNote,
    ];

    /// The slot's name in the API.
    pub fn name(self) -> &'static str {
        [
            "energy_bar",
            "energy_number",
            "effects",
            "status",
            "items",
            "weapons",
            "radar",
            "stat_box",
            "chat",
            "centre_note",
        ][self as usize]
    }

    /// The slot named `name`, if it is in the table.
    pub fn from_name(name: &str) -> Option<Slot> {
        Slot::ALL.into_iter().find(|s| s.name() == name)
    }

    /// The point of its rect that stays put when it is resized or turned
    /// without a place.
    /// Whether the slot is resized by its whole-number `scale` (1 to 4): the
    /// slots with no size field of their own. The energy bar, the radar and
    /// the chat have theirs, and ignore `scale`.
    pub fn scales(self) -> bool {
        !matches!(self, Slot::EnergyBar | Slot::Radar | Slot::Chat)
    }

    pub fn home(self) -> Anchor {
        use Anchor::*;
        [TC, TR, TR, TR, ML, MR, BR, TL, BL, MC][self as usize]
    }
}

/// A look anchor's name: a row (top, middle, bottom) and a column (left,
/// centre, right).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Anchor {
    TL,
    TC,
    TR,
    ML,
    MC,
    MR,
    BL,
    BC,
    BR,
}

impl Anchor {
    pub fn from_name(name: &str) -> Option<Anchor> {
        use Anchor::*;
        Some(match name {
            "tl" => TL,
            "tc" => TC,
            "tr" => TR,
            "ml" => ML,
            "mc" => MC,
            "mr" => MR,
            "bl" => BL,
            "bc" => BC,
            "br" => BR,
            _ => return None,
        })
    }

    /// 0, 1 or 2 for top, middle, bottom.
    fn row(self) -> u8 {
        self as u8 / 3
    }

    /// 0, 1 or 2 for left, centre, right.
    fn col(self) -> u8 {
        self as u8 % 3
    }
}

/// A look anchor with its offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub anchor: Anchor,
    pub dx: i32,
    pub dy: i32,
}

/// A rect in whole HUD units.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Rect {
        Rect { x, y, w, h }
    }

    /// Whether the two share any area; rects that only touch do not.
    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }

    /// The rect's point named like an anchor.
    pub fn point(&self, a: Anchor) -> (i32, i32) {
        let x = [self.x, self.x + self.w / 2, self.x + self.w][a.col() as usize];
        let y = [self.y, self.y + self.h / 2, self.y + self.h][a.row() as usize];
        (x, y)
    }

    /// Cut to a `sw` x `sh` screen and moved onto it.
    fn on_screen(self, sw: i32, sh: i32) -> Rect {
        let (w, h) = (self.w.min(sw), self.h.min(sh));
        Rect::new(self.x.clamp(0, sw - w), self.y.clamp(0, sh - h), w, h)
    }
}

/// A `w` x `h` rect at a look anchor on an `sw` x `sh` screen, kept on screen.
pub fn place(p: Place, w: i32, h: i32, sw: i32, sh: i32) -> Rect {
    let (w, h) = (w.min(sw), h.min(sh));
    let x = [0, (sw - w).div_euclid(2), sw - w][p.anchor.col() as usize] + p.dx;
    let y = [0, (sh - h).div_euclid(2), sh - h][p.anchor.row() as usize] + p.dy;
    Rect::new(x, y, w, h).on_screen(sw, sh)
}

/// Who draws a slot taken by a pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Draw {
    Classic,
    Own,
    Hidden,
}

/// A slot's size fields, or a panel's `w` and `h`. Fields a slot does not
/// have are ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Size {
    pub half: Option<i32>,
    pub side: Option<i32>,
    pub lines: Option<i32>,
    pub width: Option<i32>,
    pub w: Option<i32>,
    pub h: Option<i32>,
    /// The whole-number scale, 1 to 4, of a slot with no size field of its
    /// own (lua-client-api 0.21.0): see [`Slot::scales`].
    pub scale: Option<i32>,
}

/// A pack's request for a slot (`oss.hud_take`'s `how`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct How {
    pub draw: Draw,
    pub place: Option<Place>,
    pub size: Size,
    pub row: bool,
}

impl Default for How {
    fn default() -> How {
        How {
            draw: Draw::Classic,
            place: None,
            size: Size::default(),
            row: false,
        }
    }
}

/// The player's pin on a slot or a panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Pin {
    pub place: Option<Place>,
    pub size: Size,
    pub row: bool,
    pub hidden: bool,
}

/// Where a request ranks in the owner order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rank {
    Required,
    Style,
    Pack,
}

/// A pack's request, in the order the packs load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    pub pack: String,
    pub rank: Rank,
    pub slot: Slot,
    pub how: How,
}

/// Why a request does not have its slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Player,
    PlayerOff,
    ZonePack,
    Style,
    Earlier,
    ZoneRule,
}

impl Why {
    pub fn name(self) -> &'static str {
        match self {
            Why::Player => "player",
            Why::PlayerOff => "player_off",
            Why::ZonePack => "zone_pack",
            Why::Style => "style",
            Why::Earlier => "earlier",
            Why::ZoneRule => "zone_rule",
        }
    }

    fn lost_to(rank: Rank) -> Why {
        match rank {
            Rank::Required => Why::ZonePack,
            Rank::Style => Why::Style,
            Rank::Pack => Why::Earlier,
        }
    }
}

/// A pack's panel, in the order the packs load and then the order added.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Panel {
    pub pack: String,
    pub name: String,
    pub w: i32,
    pub h: i32,
    pub min: (i32, i32),
    pub max: (i32, i32),
    pub place: Place,
    pub boxed: bool,
}

/// Requests made for a pack before its script runs: its manifest's
/// `[[hud_slot]]` and `[[hud_panel]]` (pack-format "HUD slots and panels"),
/// each table an `oss.hud_take` or `oss.hud_panel` call, the slots first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Requests {
    pub slots: Vec<(Slot, How)>,
    pub panels: Vec<Panel>,
}

impl Requests {
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.panels.is_empty()
    }
}

impl Panel {
    /// The slot name, `<pack id>:<name>`.
    pub fn key(&self) -> String {
        format!("{}:{}", self.pack, self.name)
    }
}

/// The classic HUD: where the client draws each part with nothing moved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Classic {
    pub screen: (i32, i32),
    /// Each slot's rect, in table order.
    pub rects: [Rect; 10],
    /// Where `radar_text` is from the radar's top right.
    pub radar_text: (i32, i32),
    /// The height of one chat line.
    pub chat_line: i32,
}

/// What [`resolve`] works from, besides the classic HUD.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct State {
    /// The zone's `pack_slots`, or `None` when it sent no `HUD_POLICY`.
    pub pack_slots: Option<u16>,
    /// "Let packs change my HUD".
    pub packs_on: bool,
    /// The player's pins: a slot's name, or `<pack id>:<name>` for a panel.
    pub pins: BTreeMap<String, Pin>,
    pub claims: Vec<Claim>,
    pub panels: Vec<Panel>,
    /// Room kept round each slot the client still places when the client
    /// places a pack's panel: the frame a client draws round its own parts
    /// and its gap from others (0 when it draws none).
    pub margin: i32,
}

impl Default for State {
    fn default() -> State {
        State {
            pack_slots: None,
            packs_on: true,
            pins: BTreeMap::new(),
            claims: Vec::new(),
            panels: Vec::new(),
            margin: 0,
        }
    }
}

/// Who has a slot.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum By {
    Classic,
    Player,
    Pack(String),
}

/// Where a slot is and who has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub rect: Rect,
    pub shown: bool,
    pub by: By,
    /// For a slot in the table held by a pack: how it is drawn.
    pub draw: Option<Draw>,
    /// The item or weapon column drawn as a row.
    pub row: bool,
    /// A panel with the box frame.
    pub boxed: bool,
    /// The whole scale the part is drawn at: 1, or for a slot that
    /// [scales](Slot::scales), the one its rect was worked out at.
    pub scale: i32,
}

/// One request's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub got: bool,
    pub why: Option<Why>,
}

/// Every slot and request, resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resolved {
    /// The slots of the table, in table order.
    pub slots: Vec<Placed>,
    /// Each panel, in [`State::panels`] order, with its slot name.
    pub panels: Vec<(String, Placed)>,
    /// Each claim's outcome, in [`State::claims`] order.
    pub claims: Vec<Outcome>,
}

const ENERGY_HALF: (i32, i32) = (80, 240);
const RADAR_MIN: i32 = 64;
const CHAT_LINES: (i32, i32) = (1, 16);
const CHAT_WIDTH_MIN: i32 = 160;
const SCALE: (i32, i32) = (1, 4);
/// Kept between a panel that was moved and what it moved for.
pub const GAP: i32 = 4;

/// The slot's size with `size` and `row`: its width and height, whether it
/// is turned, and the scale it is drawn at.
fn sized(slot: Slot, c: &Classic, size: &Size, row: bool) -> (i32, i32, bool, i32) {
    let r = c.rects[slot as usize];
    let (mut w, mut h) = (r.w, r.h);
    match slot {
        Slot::EnergyBar => {
            if let Some(half) = size.half {
                w = 2 * half.clamp(ENERGY_HALF.0, ENERGY_HALF.1);
            }
        }
        Slot::Radar => {
            if let Some(side) = size.side {
                let max = (r.w * 3) / 2;
                let side = side.min(max).max(RADAR_MIN);
                (w, h) = (side, side);
            }
        }
        Slot::Chat => {
            if let Some(lines) = size.lines {
                h = lines.clamp(CHAT_LINES.0, CHAT_LINES.1) * c.chat_line;
            }
            if let Some(width) = size.width {
                w = width.min(c.screen.0).max(CHAT_WIDTH_MIN);
            }
        }
        _ => {}
    }
    let turned = row && matches!(slot, Slot::Items | Slot::Weapons);
    if turned {
        (w, h) = (h, w);
    }
    // Turned first, then scaled: the largest whole scale up to the one asked
    // for at which the rect fits the HUD, and 1 when even 1 does not.
    let mut scale = 1;
    if slot.scales()
        && let Some(want) = size.scale
    {
        let (sw, sh) = c.screen;
        scale = want.clamp(SCALE.0, SCALE.1);
        while scale > 1 && (w * scale > sw || h * scale > sh) {
            scale -= 1;
        }
        (w, h) = (w * scale, h * scale);
    }
    (w, h, turned, scale)
}

/// The slot's rect, whether it is turned, and its scale.
fn classic_rect(
    slot: Slot,
    c: &Classic,
    how: Option<(&Option<Place>, &Size, bool)>,
) -> (Rect, bool, i32) {
    let (sw, sh) = c.screen;
    let r = c.rects[slot as usize];
    let Some((place_at, size, row)) = how else {
        return (r.on_screen(sw, sh), false, 1);
    };
    let (w, h, turned, scale) = sized(slot, c, size, row);
    if let Some(p) = place_at {
        return (place(*p, w, h, sw, sh), turned, scale);
    }
    let home = slot.home();
    let (hx, hy) = r.point(home);
    let x = hx - [0, w / 2, w][home.col() as usize];
    let y = hy - [0, h / 2, h][home.row() as usize];
    (Rect::new(x, y, w, h).on_screen(sw, sh), turned, scale)
}

fn panel_size(p: &Panel, size: Option<&Size>) -> (i32, i32) {
    let w = size.and_then(|s| s.w).unwrap_or(p.w);
    let h = size.and_then(|s| s.h).unwrap_or(p.h);
    (w.min(p.max.0).max(p.min.0), h.min(p.max.1).max(p.min.1))
}

fn free(r: &Rect, taken: &[Rect]) -> bool {
    !taken.iter().any(|t| r.overlaps(t))
}

fn slide(start: Rect, vertical: bool, taken: &[Rect], sw: i32, sh: i32) -> Option<Rect> {
    let (at, len, lim) = if vertical {
        (start.y, start.h, sh - start.h)
    } else {
        (start.x, start.w, sw - start.w)
    };
    let mut cands = vec![at];
    for t in taken {
        let (tp, tl) = if vertical { (t.y, t.h) } else { (t.x, t.w) };
        cands.push(tp + tl + GAP);
        cands.push(tp - len - GAP);
    }
    let mut cands: Vec<i32> = cands.into_iter().map(|c| c.clamp(0, lim)).collect();
    cands.sort_by_key(|&c| ((c - at).abs(), c));
    cands.dedup();
    cands.into_iter().find_map(|c| {
        let r = if vertical {
            Rect::new(start.x, c, start.w, start.h)
        } else {
            Rect::new(c, start.y, start.w, start.h)
        };
        free(&r, taken).then_some(r)
    })
}

/// The free place nearest `start` over both axes (lua-client-api 0.23.0),
/// when no place along its anchor's edge is: the candidate `x`s are
/// `start`'s and, for each place already taken, those just past either of
/// its edges with [`GAP`] between, the `y`s likewise, each kept on screen.
/// Every `x` is paired with every `y`; the nearest free pair by
/// `|dx| + |dy|` wins, then the lower `y`, then the lower `x`. `None` when
/// no pair is free.
fn nearest_free(start: Rect, taken: &[Rect], sw: i32, sh: i32) -> Option<Rect> {
    let mut xs = vec![start.x];
    let mut ys = vec![start.y];
    for t in taken {
        xs.extend([t.x + t.w + GAP, t.x - start.w - GAP]);
        ys.extend([t.y + t.h + GAP, t.y - start.h - GAP]);
    }
    let mut xs: Vec<i32> = xs.into_iter().map(|x| x.clamp(0, sw - start.w)).collect();
    let mut ys: Vec<i32> = ys.into_iter().map(|y| y.clamp(0, sh - start.h)).collect();
    xs.sort_unstable();
    xs.dedup();
    ys.sort_unstable();
    ys.dedup();
    let mut pairs: Vec<(i32, i32)> = xs
        .iter()
        .flat_map(|&x| ys.iter().map(move |&y| (x, y)))
        .collect();
    pairs.sort_by_key(|&(x, y)| ((x - start.x).abs() + (y - start.y).abs(), y, x));
    pairs.into_iter().find_map(|(x, y)| {
        let r = Rect::new(x, y, start.w, start.h);
        free(&r, taken).then_some(r)
    })
}

/// Works out every slot, panel and request.
pub fn resolve(c: &Classic, s: &State) -> Resolved {
    let (sw, sh) = c.screen;
    let mask = s.pack_slots.unwrap_or(u16::MAX);
    let mut outcome = vec![
        Outcome {
            got: false,
            why: None
        };
        s.claims.len()
    ];
    let mut slots = Vec::with_capacity(Slot::ALL.len());
    for (bit, slot) in Slot::ALL.into_iter().enumerate() {
        let mut idx: Vec<usize> = (0..s.claims.len())
            .filter(|&i| s.claims[i].slot == slot)
            .collect();
        idx.sort_by_key(|&i| (s.claims[i].rank, i));
        let placed = if let Some(pin) = s.pins.get(slot.name()) {
            for &i in &idx {
                outcome[i] = Outcome {
                    got: false,
                    why: Some(Why::Player),
                };
            }
            let (rect, row, scale) = classic_rect(slot, c, Some((&pin.place, &pin.size, pin.row)));
            Placed {
                rect,
                shown: !pin.hidden,
                by: By::Player,
                draw: None,
                row,
                boxed: false,
                scale,
            }
        } else {
            let mut live = Vec::new();
            for &i in &idx {
                if !s.packs_on {
                    outcome[i] = Outcome {
                        got: false,
                        why: Some(Why::PlayerOff),
                    };
                } else if mask >> bit & 1 == 0 {
                    outcome[i] = Outcome {
                        got: false,
                        why: Some(Why::ZoneRule),
                    };
                } else {
                    live.push(i);
                }
            }
            if let Some(&win) = live.first() {
                let cl = &s.claims[win];
                outcome[win] = Outcome {
                    got: true,
                    why: None,
                };
                for &i in &live[1..] {
                    outcome[i] = Outcome {
                        got: false,
                        why: Some(Why::lost_to(cl.rank)),
                    };
                }
                let (rect, row, scale) =
                    classic_rect(slot, c, Some((&cl.how.place, &cl.how.size, cl.how.row)));
                Placed {
                    rect,
                    shown: cl.how.draw != Draw::Hidden,
                    by: By::Pack(cl.pack.clone()),
                    draw: Some(cl.how.draw),
                    row,
                    boxed: false,
                    scale,
                }
            } else {
                let (rect, _, _) = classic_rect(slot, c, None);
                Placed {
                    rect,
                    shown: true,
                    by: By::Classic,
                    draw: None,
                    row: false,
                    boxed: false,
                    scale: 1,
                }
            }
        };
        slots.push(placed);
    }

    // With a margin, the client's own empty slots and the kill notice
    // (never boxed) are no obstacle.
    let mut taken: Vec<Rect> = Slot::ALL
        .iter()
        .zip(&slots)
        .filter(|(_, p)| p.shown)
        .filter_map(|(&slot, p)| match p.by {
            By::Classic if s.margin > 0 => {
                let empty = p.rect.w <= 0 || p.rect.h <= 0 || slot == Slot::CentreNote;
                let m = s.margin;
                (!empty).then(|| {
                    Rect::new(
                        p.rect.x - m,
                        p.rect.y - m,
                        p.rect.w + 2 * m,
                        p.rect.h + 2 * m,
                    )
                })
            }
            _ => Some(p.rect),
        })
        .collect();
    let mut panels: Vec<Option<Placed>> = vec![None; s.panels.len()];
    // The player's pins first: only kept on screen, never moved.
    for (i, p) in s.panels.iter().enumerate() {
        let Some(pin) = s.pins.get(&p.key()) else {
            continue;
        };
        let (w, h) = panel_size(p, Some(&pin.size));
        let rect = place(pin.place.unwrap_or(p.place), w, h, sw, sh);
        if !pin.hidden {
            taken.push(rect);
        }
        panels[i] = Some(Placed {
            rect,
            shown: !pin.hidden,
            by: By::Player,
            draw: None,
            row: false,
            boxed: p.boxed,
            scale: 1,
        });
    }
    // Then each default, kept clear of what is placed.
    let mut stacks: HashMap<(bool, bool), i32> = HashMap::new();
    for (i, p) in s.panels.iter().enumerate() {
        if panels[i].is_some() {
            continue;
        }
        let (w, h) = panel_size(p, None);
        let start = place(p.place, w, h, sw, sh);
        let a = p.place.anchor;
        let axes: &[bool] = match (a.row(), a.col()) {
            (0 | 2, 1) => &[false],
            (_, 0 | 2) if a.row() == 1 => &[true],
            (1, 1) => &[true],
            _ => &[true, false],
        };
        let mut rect = free(&start, &taken).then_some(start);
        if rect.is_none() {
            rect = axes.iter().find_map(|&v| slide(start, v, &taken, sw, sh));
        }
        if rect.is_none() {
            rect = nearest_free(start, &taken, sw, sh);
        }
        let rect = rect.unwrap_or_else(|| {
            let bottom = a.row() == 2;
            let left = a.col() == 0;
            let depth = stacks.entry((bottom, left)).or_insert(0);
            let x = if left { 0 } else { sw - start.w };
            let y = if bottom {
                sh - start.h - *depth
            } else {
                *depth
            };
            *depth += start.h + GAP;
            Rect::new(x, y, start.w, start.h).on_screen(sw, sh)
        });
        taken.push(rect);
        panels[i] = Some(Placed {
            rect,
            shown: true,
            by: By::Pack(p.pack.clone()),
            draw: None,
            row: false,
            boxed: p.boxed,
            scale: 1,
        });
    }
    Resolved {
        slots,
        panels: s
            .panels
            .iter()
            .zip(panels)
            .map(|(p, placed)| (p.key(), placed.expect("every panel is placed")))
            .collect(),
        claims: outcome,
    }
}

/// An `on_hud_slot` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub pack: String,
    pub slot: Slot,
    pub got: bool,
    pub why: Option<Why>,
}

/// The `on_hud_slot` calls a change makes: for each claim in both states
/// whose `got` changed, in the order of `now`'s claims.
pub fn events(before: (&State, &Resolved), now: (&State, &Resolved)) -> Vec<Event> {
    let was: HashMap<(&str, Slot), bool> = before
        .0
        .claims
        .iter()
        .zip(&before.1.claims)
        .map(|(c, o)| ((c.pack.as_str(), c.slot), o.got))
        .collect();
    now.0
        .claims
        .iter()
        .zip(&now.1.claims)
        .filter_map(|(c, o)| {
            let &got = was.get(&(c.pack.as_str(), c.slot))?;
            (got != o.got).then(|| Event {
                pack: c.pack.clone(),
                slot: c.slot,
                got: o.got,
                why: o.why,
            })
        })
        .collect()
}

/// The `ui.ref` names, in LVZ order.
pub const REF_NAMES: [&str; 12] = [
    "top_left",
    "center",
    "bottom_right",
    "stat_box",
    "specials_top",
    "specials_bottom",
    "energy_below",
    "chat_top",
    "radar",
    "radar_text",
    "weapons_top",
    "weapons_bottom",
];

/// The `ui.ref` points, in [`REF_NAMES`] order, on the resolved slots.
pub fn refs(c: &Classic, r: &Resolved) -> [(i32, i32); 12] {
    use Anchor::*;
    let (sw, sh) = c.screen;
    let at = |slot: Slot, a: Anchor| r.slots[slot as usize].rect.point(a);
    let (rx, ry) = at(Slot::Radar, TR);
    [
        (0, 0),
        (sw / 2, sh / 2),
        (sw, sh),
        at(Slot::StatBox, BR),
        at(Slot::Items, TR),
        at(Slot::Items, BR),
        at(Slot::EnergyBar, BC),
        at(Slot::Chat, TL),
        at(Slot::Radar, TL),
        (rx + c.radar_text.0, ry + c.radar_text.1),
        at(Slot::Weapons, TL),
        at(Slot::Weapons, BL),
    ]
}

/// `energy_below`'s `half_width`: the energy bar slot's `w / 2`, and 0
/// while it is not shown.
pub fn energy_half_width(r: &Resolved) -> i32 {
    let bar = &r.slots[Slot::EnergyBar as usize];
    if bar.shown { bar.rect.w / 2 } else { 0 }
}

/// The most panels one pack may have.
pub const MAX_PANELS: usize = 16;

/// Who has a slot, as `ui.slot` tells the pack asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seen {
    Classic,
    Player,
    /// Another pack.
    Pack,
    /// The pack asking: it took the slot, or it is its panel unpinned.
    You,
}

impl Seen {
    pub fn name(self) -> &'static str {
        match self {
            Seen::Classic => "classic",
            Seen::Player => "player",
            Seen::Pack => "pack",
            Seen::You => "you",
        }
    }
}

/// A slot as one pack reads it (`ui.slot`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub rect: Rect,
    pub shown: bool,
    pub by: Seen,
    /// For a panel: whether the client draws its box (`frame = "box"`).
    pub boxed: Option<bool>,
}

/// One running pack on the board.
#[derive(Clone, Debug)]
struct Member {
    pack: String,
    /// Where the pack is in the order the client starts packs.
    order: u16,
    rank: Rank,
    /// Its requests, by slot, in the order first made.
    requests: Vec<(Slot, How)>,
    /// Its panels, in the order added.
    panels: Vec<Panel>,
}

#[derive(Debug)]
struct BoardInner {
    classic: Classic,
    /// The zone's `pack_slots`, "Let packs change my HUD" and the player's
    /// pins: what the board resolves from besides the packs.
    base: State,
    /// In the order the packs start.
    members: Vec<Member>,
    state: State,
    resolved: Resolved,
    /// What each request's pack was last told about it: by `oss.hud_take`'s
    /// return or by `on_hud_slot`. A change is told only where what the
    /// board resolves to now differs from this, so a slot that changes
    /// hands and back between two looks is no change.
    told: HashMap<(String, Slot), bool>,
    changes: u64,
}

impl Default for BoardInner {
    fn default() -> BoardInner {
        let classic = Classic::default();
        let state = State::default();
        BoardInner {
            resolved: resolve(&classic, &state),
            classic,
            base: state.clone(),
            members: Vec::new(),
            state,
            told: HashMap::new(),
            changes: 0,
        }
    }
}

impl BoardInner {
    fn member(&mut self, pack: &str) -> Option<&mut Member> {
        self.members.iter_mut().find(|m| m.pack == pack)
    }

    /// Resolves again from what changed.
    fn settle(&mut self) {
        let mut state = State {
            claims: Vec::new(),
            panels: Vec::new(),
            ..self.base.clone()
        };
        for m in &self.members {
            for (slot, how) in &m.requests {
                state.claims.push(Claim {
                    pack: m.pack.clone(),
                    rank: m.rank,
                    slot: *slot,
                    how: *how,
                });
            }
            state.panels.extend(m.panels.iter().cloned());
        }
        let resolved = resolve(&self.classic, &state);
        if state == self.state && resolved == self.resolved {
            return;
        }
        self.state = state;
        self.resolved = resolved;
        self.changes = self.changes.wrapping_add(1);
    }

    fn outcome(&self, pack: &str, slot: Slot) -> Outcome {
        self.state
            .claims
            .iter()
            .zip(&self.resolved.claims)
            .find(|(c, _)| c.pack == pack && c.slot == slot)
            .map_or(
                Outcome {
                    got: false,
                    why: None,
                },
                |(_, o)| *o,
            )
    }
}

/// A pack's requests and panels while it reloads ([`Board::forget`]).
#[derive(Debug, Default)]
pub struct Saved {
    requests: Vec<(Slot, How)>,
    panels: Vec<Panel>,
    told: Vec<((String, Slot), bool)>,
}

/// One client's slot board, shared by every pack's sandbox: the classic
/// HUD, the player's side and every running pack's requests and panels,
/// resolved whenever one of them changes. Cloning shares it; it lives on
/// the render thread with the packs.
#[derive(Clone, Debug, Default)]
pub struct Board(std::rc::Rc<std::cell::RefCell<BoardInner>>);

impl Board {
    /// The client's side, each frame: the classic HUD and what the zone and
    /// the player set (`base`'s claims and panels are not read). Nothing
    /// happens unless something differs.
    pub fn set_view(&self, classic: Classic, base: &State) {
        let mut b = self.0.borrow_mut();
        let base = State {
            claims: Vec::new(),
            panels: Vec::new(),
            ..base.clone()
        };
        if b.classic == classic && b.base == base {
            return;
        }
        b.classic = classic;
        b.base = base;
        b.settle();
    }

    /// A pack starts, at `order` in the order packs start: it has no
    /// requests and no panels yet. One already on the board starts afresh.
    pub fn join(&self, pack: &str, order: u16, rank: Rank) {
        let mut b = self.0.borrow_mut();
        b.members.retain(|m| m.pack != pack);
        let at = b
            .members
            .iter()
            .position(|m| (m.order, m.pack.as_str()) > (order, pack))
            .unwrap_or(b.members.len());
        b.members.insert(
            at,
            Member {
                pack: pack.to_string(),
                order,
                rank,
                requests: Vec::new(),
                panels: Vec::new(),
            },
        );
        b.settle();
    }

    /// A pack stops: its requests and panels go.
    pub fn leave(&self, pack: &str) {
        let mut b = self.0.borrow_mut();
        b.told.retain(|(p, _), _| p != pack);
        let before = b.members.len();
        b.members.retain(|m| m.pack != pack);
        if b.members.len() != before {
            b.settle();
        }
    }

    /// A pack about to reload starts over: its requests and panels go,
    /// keeping its place in the order, and are given back to put back with
    /// [`Board::restore`] if the new version fails to start. Nothing is
    /// resolved or told until the next change or [`Board::settle`], so what
    /// the new version asks for again is no change to the other packs.
    pub fn forget(&self, pack: &str) -> Saved {
        let mut b = self.0.borrow_mut();
        let told = b
            .told
            .iter()
            .filter(|((p, _), _)| p == pack)
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        b.told.retain(|(p, _), _| p != pack);
        match b.member(pack) {
            Some(m) => Saved {
                requests: std::mem::take(&mut m.requests),
                panels: std::mem::take(&mut m.panels),
                told,
            },
            None => Saved::default(),
        }
    }

    /// Puts back what [`Board::forget`] set aside, in place of whatever the
    /// pack has now: the old version's, while its unload hook runs or when
    /// the new version failed to start, and then the new version's.
    pub fn restore(&self, pack: &str, saved: Saved) {
        let mut b = self.0.borrow_mut();
        b.told.retain(|(p, _), _| p != pack);
        b.told.extend(saved.told);
        if let Some(m) = b.member(pack) {
            m.requests = saved.requests;
            m.panels = saved.panels;
        }
        b.settle();
    }

    /// Resolves again now, after [`Board::forget`].
    pub fn settle(&self) {
        self.0.borrow_mut().settle();
    }

    /// A pack's rank changed (the zone now requires it, or no longer does).
    pub fn set_rank(&self, pack: &str, rank: Rank) {
        let mut b = self.0.borrow_mut();
        match b.member(pack) {
            Some(m) if m.rank != rank => m.rank = rank,
            _ => return,
        }
        b.settle();
    }

    /// `oss.hud_take`: the pack's request for `slot`, replacing any it had.
    /// The answer is whether it has the slot now. A pack not on the board
    /// gets nothing.
    pub fn take(&self, pack: &str, slot: Slot, how: How) -> Outcome {
        let mut b = self.0.borrow_mut();
        let Some(m) = b.member(pack) else {
            return Outcome {
                got: false,
                why: None,
            };
        };
        match m.requests.iter_mut().find(|(s, _)| *s == slot) {
            Some(r) => r.1 = how,
            None => m.requests.push((slot, how)),
        }
        // The answer is what the pack is told: no `on_hud_slot` comes of
        // its own call.
        b.settle();
        let o = b.outcome(pack, slot);
        b.told.insert((pack.to_string(), slot), o.got);
        o
    }

    /// `oss.hud_release`: withdraws the pack's request for the slot named
    /// `name`, or removes its panel of that name. Whether there was one.
    pub fn release(&self, pack: &str, name: &str) -> bool {
        let mut b = self.0.borrow_mut();
        let Some(m) = b.member(pack) else {
            return false;
        };
        let had = match Slot::from_name(name) {
            Some(slot) => {
                let n = m.requests.len();
                m.requests.retain(|(s, _)| *s != slot);
                let had = m.requests.len() != n;
                b.told.remove(&(pack.to_string(), slot));
                had
            }
            None => {
                let n = m.panels.len();
                m.panels.retain(|p| p.name != name);
                m.panels.len() != n
            }
        };
        if had {
            b.settle();
        }
        had
    }

    /// Makes `requests` for `pack`, in order: each slot as
    /// [`Board::take`], then each panel as [`Board::panel`], given to
    /// `pack`. They are requests like the script's own, which can read,
    /// change or release them.
    pub fn apply(&self, pack: &str, requests: &Requests) {
        for (slot, how) in &requests.slots {
            self.take(pack, *slot, *how);
        }
        for p in &requests.panels {
            self.panel(Panel {
                pack: pack.to_string(),
                ..p.clone()
            });
        }
    }

    /// `oss.hud_panel`: adds the panel, or changes the pack's panel of that
    /// name. `false` for a panel past [`MAX_PANELS`].
    pub fn panel(&self, panel: Panel) -> bool {
        let mut b = self.0.borrow_mut();
        let Some(m) = b.member(&panel.pack) else {
            return false;
        };
        match m.panels.iter().position(|p| p.name == panel.name) {
            Some(i) => m.panels[i] = panel,
            None if m.panels.len() >= MAX_PANELS => return false,
            None => m.panels.push(panel),
        }
        b.settle();
        true
    }

    /// `ui.slot(name)` for `pack`: a slot in the table, or one of the pack's
    /// own panels by its slot name, `<pack id>:<name>`.
    pub fn slot(&self, pack: &str, name: &str) -> Option<View> {
        let b = self.0.borrow();
        let seen = |by: &By| match by {
            By::Classic => Seen::Classic,
            By::Player => Seen::Player,
            By::Pack(p) if p == pack => Seen::You,
            By::Pack(_) => Seen::Pack,
        };
        if let Some(slot) = Slot::from_name(name) {
            let p = &b.resolved.slots[slot as usize];
            return Some(View {
                rect: p.rect,
                shown: p.shown,
                by: seen(&p.by),
                boxed: None,
            });
        }
        let (own, _) = name.split_once(':')?;
        if own != pack {
            return None;
        }
        b.resolved
            .panels
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, p)| View {
                rect: p.rect,
                shown: p.shown,
                by: seen(&p.by),
                boxed: Some(p.boxed),
            })
    }

    /// The `on_hud_slot` calls due now, in the order of the requests: each
    /// request whose `got` differs from what its pack was last told, which
    /// it is then told. However often a slot changed hands since the last
    /// look, a request makes at most one call.
    pub fn take_events(&self) -> Vec<Event> {
        let b = &mut *self.0.borrow_mut();
        let mut out = Vec::new();
        for (c, o) in b.state.claims.iter().zip(&b.resolved.claims) {
            let told = b.told.entry((c.pack.clone(), c.slot)).or_insert(o.got);
            if *told != o.got {
                *told = o.got;
                out.push(Event {
                    pack: c.pack.clone(),
                    slot: c.slot,
                    got: o.got,
                    why: o.why,
                });
            }
        }
        out
    }

    /// Everything the board resolves from: the client's side with every
    /// running pack's requests and panels.
    pub fn state(&self) -> State {
        self.0.borrow().state.clone()
    }

    /// How many times what the board resolves to has changed.
    pub fn changes(&self) -> u64 {
        self.0.borrow().changes
    }
}
