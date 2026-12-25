//! A manifest's `[[hud_slot]]` and `[[hud_panel]]` (pack-format 0.13.0,
//! "HUD slots and panels", the spec's `load_hud`): the slots a pack asks
//! for and the panels it adds, as requests made for it when it starts,
//! before its `on_load`.
//!
//! Each entry is checked on its own and one that breaks a rule is skipped
//! with a problem; a bad entry never makes the pack invalid.

use oss_sandbox::hud_slots::{Anchor, Draw, How, MAX_PANELS, Panel, Place, Requests, Size, Slot};
use toml_edit::{Item, TableLike, Value};

use super::PackError;

/// A manifest's HUD entries: what applies, in order, and a problem for each
/// entry that was skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HudDecl {
    /// Each `[[hud_slot]]` that applies: an `oss.hud_take(name, how)`.
    pub slots: Vec<(Slot, How)>,
    /// Each `[[hud_panel]]` that applies: an `oss.hud_panel(name, spec)`,
    /// for the pack whose manifest it is.
    pub panels: Vec<Panel>,
    /// The skipped entries, in order: the slots' first.
    pub problems: Vec<PackError>,
}

impl HudDecl {
    /// Whether the manifest asks for nothing.
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty() && self.panels.is_empty()
    }

    /// The requests to make on the HUD slot board.
    pub fn requests(&self) -> Requests {
        Requests {
            slots: self.slots.clone(),
            panels: self.panels.clone(),
        }
    }
}

/// The spec's `load_hud`: `doc`'s `hud_slot` and `hud_panel`, with the
/// panels given to the pack `pack_id`.
pub fn load_hud(doc: &dyn TableLike, pack_id: &str) -> HudDecl {
    let mut out = HudDecl::default();
    match entries(doc.get("hud_slot")) {
        Ok(list) => {
            for (n, t) in list.into_iter().enumerate() {
                let i = n + 1;
                match slot(t, i, &out.slots) {
                    Ok(s) => out.slots.push(s),
                    Err(e) => out.problems.push(e),
                }
            }
        }
        Err(()) => out.problems.push(PackError::new(
            "hud_slot_type",
            Some("hud_slot"),
            "hud_slot must be a list of tables.".into(),
        )),
    }
    match entries(doc.get("hud_panel")) {
        Ok(list) => {
            for (n, t) in list.into_iter().enumerate() {
                let i = n + 1;
                match panel(t, i, &out.panels, pack_id) {
                    Ok(p) => out.panels.push(p),
                    Err(e) => out.problems.push(e),
                }
            }
        }
        Err(()) => out.problems.push(PackError::new(
            "hud_panel_type",
            Some("hud_panel"),
            "hud_panel must be a list of tables.".into(),
        )),
    }
    out
}

/// The list's tables, written as `[[x]]` or `x = [{ .. }]`; none for no
/// value, and `Err` for anything but a list of tables.
fn entries(item: Option<&Item>) -> Result<Vec<&dyn TableLike>, ()> {
    let Some(item) = item.filter(|i| !i.is_none()) else {
        return Ok(Vec::new());
    };
    if let Some(a) = item.as_array_of_tables() {
        return Ok(a.iter().map(|t| t as &dyn TableLike).collect());
    }
    let a = item.as_array().ok_or(())?;
    a.iter()
        .map(|v| v.as_inline_table().map(|t| t as &dyn TableLike).ok_or(()))
        .collect()
}

fn value<'a>(t: &'a dyn TableLike, f: &str) -> Option<&'a Value> {
    t.get(f).and_then(Item::as_value)
}

/// `t` has the field `f`, of any type.
fn has(t: &dyn TableLike, f: &str) -> bool {
    t.get(f).is_some_and(|i| !i.is_none())
}

/// An integer field's value, if it is an integer that fits.
fn int(v: &Value) -> Option<i32> {
    v.as_integer().and_then(|n| i32::try_from(n).ok())
}

/// [`int`] of an item that is a value.
fn int_item(i: &Item) -> Option<i32> {
    i.as_value().and_then(int)
}

/// A look anchor, written inline or as a table of its own: `anchor`
/// required and one of the nine, `dx` and `dy` integers from -1000 to
/// 1000, each default 0; other members ignored.
fn place(item: &Item) -> Option<Place> {
    let t = item.as_table_like()?;
    let anchor = Anchor::from_name(t.get("anchor")?.as_str()?)?;
    let offset = |f: &str| match t.get(f) {
        None => Some(0),
        Some(v) => int_item(v).filter(|n| (-1000..=1000).contains(n)),
    };
    Some(Place {
        anchor,
        dx: offset("dx")?,
        dy: offset("dy")?,
    })
}

/// A slot's size fields: every value an integer, then those the slot has.
fn size(item: &Item, slot: Slot) -> Option<Size> {
    let t = item.as_table_like()?;
    let mut all = Vec::new();
    for (k, v) in t.iter() {
        all.push((k, int_item(v)?));
    }
    let get = |f: &str| all.iter().find(|(k, _)| *k == f).map(|(_, n)| *n);
    let mut s = Size::default();
    match slot {
        Slot::EnergyBar => s.half = get("half"),
        Slot::Radar => s.side = get("side"),
        Slot::Chat => {
            s.lines = get("lines");
            s.width = get("width");
        }
        _ => {}
    }
    Some(s)
}

fn slot(t: &dyn TableLike, i: usize, earlier: &[(Slot, How)]) -> Result<(Slot, How), PackError> {
    let bad = |f: &str| {
        PackError::new(
            "hud_slot_value",
            Some(&format!("hud_slot.{i}.{f}")),
            format!("hud_slot {i} {f} is not valid."),
        )
    };
    if !has(t, "name") {
        return Err(PackError::new(
            "hud_slot_missing",
            Some(&format!("hud_slot.{i}.name")),
            format!("hud_slot {i} is missing the field \"name\"."),
        ));
    }
    let name = value(t, "name")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("name"))?;
    let Some(slot) = Slot::from_name(name) else {
        return Err(PackError::new(
            "hud_slot_unknown",
            Some(&format!("hud_slot.{i}.name")),
            format!("hud_slot {i} name \"{name}\" is not a HUD slot."),
        ));
    };
    let draw = match t.get("draw") {
        None => Draw::Classic,
        Some(v) => match v.as_str() {
            Some("classic") => Draw::Classic,
            Some("own") => Draw::Own,
            Some("hidden") => Draw::Hidden,
            _ => return Err(bad("draw")),
        },
    };
    let place = match t.get("place") {
        None => None,
        Some(v) => Some(place(v).ok_or_else(|| bad("place"))?),
    };
    let size = match t.get("size") {
        None => Size::default(),
        Some(v) => size(v, slot).ok_or_else(|| bad("size"))?,
    };
    let row = match t.get("row") {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad("row"))?,
    };
    if earlier.iter().any(|(s, _)| *s == slot) {
        return Err(PackError::new(
            "hud_slot_duplicate",
            Some(&format!("hud_slot.{i}.name")),
            format!("hud_slot {i} name \"{name}\" is already used by an earlier entry."),
        ));
    }
    let row = row && matches!(slot, Slot::Items | Slot::Weapons);
    Ok((
        slot,
        How {
            draw,
            place,
            size,
            row,
        },
    ))
}

/// A panel name: 1 to 32 of `a`-`z`, `0`-`9` and `_`, and not a slot's.
fn panel_name(name: &str) -> bool {
    (1..=32).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        && Slot::from_name(name).is_none()
}

fn panel(
    t: &dyn TableLike,
    i: usize,
    earlier: &[Panel],
    pack_id: &str,
) -> Result<Panel, PackError> {
    let bad = |f: &str| {
        PackError::new(
            "hud_panel_value",
            Some(&format!("hud_panel.{i}.{f}")),
            format!("hud_panel {i} {f} is not valid."),
        )
    };
    for f in ["name", "w", "h", "place"] {
        if !has(t, f) {
            return Err(PackError::new(
                "hud_panel_missing",
                Some(&format!("hud_panel.{i}.{f}")),
                format!("hud_panel {i} is missing the field \"{f}\"."),
            ));
        }
    }
    let name = value(t, "name")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("name"))?;
    if !panel_name(name) {
        return Err(PackError::new(
            "hud_panel_name",
            Some(&format!("hud_panel.{i}.name")),
            format!(
                "hud_panel {i} name \"{name}\" is not valid: use lowercase letters, digits or \"_\" (at most 32), and not the name of a HUD slot."
            ),
        ));
    }
    let dim = |f: &str| {
        value(t, f)
            .and_then(int)
            .filter(|n| (8..=1000).contains(n))
            .ok_or_else(|| bad(f))
    };
    let (w, h) = (dim("w")?, dim("h")?);
    // Each min at most the size, each max at least it, and all within
    // 8..=1000 as `oss.hud_panel` has them; each the size when it is not
    // given.
    let bound = |f: &str, size: i32, min: bool| match t.get(f) {
        None => Ok(size),
        Some(v) => int_item(v)
            .filter(|n| (8..=1000).contains(n))
            .filter(|n| if min { *n <= size } else { *n >= size })
            .ok_or_else(|| bad(f)),
    };
    let min = (bound("min_w", w, true)?, bound("min_h", h, true)?);
    let max = (bound("max_w", w, false)?, bound("max_h", h, false)?);
    let place = t.get("place").and_then(place).ok_or_else(|| bad("place"))?;
    let boxed = match t.get("frame") {
        None => false,
        Some(v) => match v.as_str() {
            Some("none") => false,
            Some("box") => true,
            _ => return Err(bad("frame")),
        },
    };
    if earlier.iter().any(|p| p.name == name) {
        return Err(PackError::new(
            "hud_panel_duplicate",
            Some(&format!("hud_panel.{i}.name")),
            format!("hud_panel {i} name \"{name}\" is already used by an earlier entry."),
        ));
    }
    if earlier.len() >= MAX_PANELS {
        return Err(PackError::new(
            "hud_panel_count",
            Some(&format!("hud_panel.{i}")),
            format!("hud_panel {i} would be more than the {MAX_PANELS} panels a pack may have."),
        ));
    }
    Ok(Panel {
        pack: pack_id.to_string(),
        name: name.to_string(),
        w,
        h,
        min,
        max,
        place,
        boxed,
    })
}
