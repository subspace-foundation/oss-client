//! Stock sheets from packs (pack-format "Stock sheets", since 0.11.0): a
//! pack's `[stock_sheets]` table replaces the game's standard images on the
//! screen of the player whose client runs it, and nothing else.
//!
//! [`StockSheetsDecl`] is the table as written. [`resolve`] checks each pack's
//! entries and picks, for each sheet, the first source that replaces it: the
//! HUD style, then personal packs, then the zone's packs, then the zone's
//! level files. It is the spec's `stock_sheets` operation; the three rules the
//! operation leaves to the client (image limits, ships drawn level, cosmetic
//! packs) are the caller's.

use std::collections::{BTreeMap, BTreeSet};

/// The stock sheets a pack may replace, and their sizes in pixels.
pub const SHEETS: &[(&str, u32, u32)] = &[
    ("ships", 360, 1152),
    ("ship1", 360, 144),
    ("ship2", 360, 144),
    ("ship3", 360, 144),
    ("ship4", 360, 144),
    ("ship5", 360, 144),
    ("ship6", 360, 144),
    ("ship7", 360, 144),
    ("ship8", 360, 144),
    ("bullets", 20, 50),
    ("bombs", 160, 208),
    ("mines", 160, 128),
    ("shrapnel", 80, 48),
    ("prizes", 160, 16),
    ("explode0", 112, 16),
    ("explode1", 288, 288),
    ("powerb", 160, 48),
    ("goal", 144, 32),
    ("flag", 160, 32),
    ("warppnt", 160, 16),
    ("wall", 160, 32),
    ("gradient", 14, 8),
    ("explode2", 320, 880),
    ("empburst", 400, 160),
    ("warp", 288, 144),
    ("exhaust", 304, 32),
    ("trail", 160, 80),
    ("rocket", 312, 48),
    ("repel", 480, 192),
    ("shield", 160, 16),
    ("super", 160, 16),
    ("over1", 240, 32),
    ("over2", 320, 96),
    ("over3", 240, 32),
    ("over4", 480, 192),
    ("over5", 320, 480),
    // The HUD sheets (since 0.13.0).
    ("hlthbar", 232, 28),
    ("engyfont", 160, 24),
    ("icons", 234, 144),
    ("icondoor", 132, 26),
    ("led", 70, 10),
    ("radarh", 75, 7),
    ("radarv", 7, 62),
];

/// The sheets a HUD style may replace.
pub const HUD_SHEETS: &[&str] = &[
    "hlthbar", "engyfont", "icons", "icondoor", "led", "radarh", "radarv",
];

/// The size a replacement for stock sheet `name` must be, if it is one.
pub fn sheet_size(name: &str) -> Option<(u32, u32)> {
    SHEETS
        .iter()
        .find(|(n, _, _)| *n == name)
        .map(|&(_, w, h)| (w, h))
}

/// A manifest's `[stock_sheets]`, as written. A bad entry never makes the
/// pack invalid; [`resolve`] checks the entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum StockSheetsDecl {
    /// The manifest has no `stock_sheets`.
    #[default]
    Absent,
    /// `stock_sheets` is there but not a table (`sheet_type`).
    NotTable,
    /// Each key, in byte order, with its value when that is text.
    Table(BTreeMap<String, Option<String>>),
}

impl StockSheetsDecl {
    /// Reads `stock_sheets` from a parsed manifest.
    pub fn from_manifest(doc: &toml_edit::Table) -> StockSheetsDecl {
        let Some(item) = doc.get("stock_sheets") else {
            return StockSheetsDecl::Absent;
        };
        match item.as_table_like() {
            Some(t) => StockSheetsDecl::Table(
                t.iter()
                    .map(|(k, v)| (k.to_string(), v.as_str().map(str::to_string)))
                    .collect(),
            ),
            None => StockSheetsDecl::NotTable,
        }
    }

    /// Whether the manifest has a `stock_sheets` at all.
    pub fn is_present(&self) -> bool {
        !matches!(self, StockSheetsDecl::Absent)
    }
}

/// Where a replacement comes from, in the order they win.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Origin {
    Style,
    Personal,
    ZonePack,
    ZoneFiles,
}

impl Origin {
    /// The spec's name for it.
    pub fn name(self) -> &'static str {
        match self {
            Origin::Style => "style",
            Origin::Personal => "personal",
            Origin::ZonePack => "zone_pack",
            Origin::ZoneFiles => "zone_files",
        }
    }
}

/// One pack as [`resolve`] sees it.
#[derive(Debug, Clone, Copy)]
pub struct Source<'a> {
    /// Its `pack_id`, or for a personal pack its entry name.
    pub source: &'a str,
    pub decl: &'a StockSheetsDecl,
    /// Each path in the pack's `[files]`, with its image size, or `None`
    /// where it is not an image that decodes.
    pub images: &'a BTreeMap<String, Option<(u32, u32)>>,
}

/// The replacement drawn for one sheet. `source` and `path` are `None` for
/// the zone's level files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub from: Origin,
    pub source: Option<String>,
    pub path: Option<String>,
}

/// Where a ship is drawn from: `sheet` is `ship`*n* or `ships`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShipArt {
    pub sheet: String,
    pub choice: Choice,
}

/// An entry that broke a rule, and is ignored. `sheet` is `None` when the
/// whole table is not a table. `from` and `source` together name the pack:
/// a personal pack's entry name may be a zone pack's id too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ignored {
    pub from: Origin,
    pub source: String,
    pub sheet: Option<String>,
    pub code: &'static str,
    pub message: String,
}

/// What [`resolve`] decided.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Resolution {
    /// Each replaced sheet and what replaces it; a sheet nothing replaces is
    /// absent.
    pub sheets: BTreeMap<String, Choice>,
    /// For ships 1..=8 that something replaces, where each is drawn from.
    pub ship_art: BTreeMap<u8, ShipArt>,
    /// Every entry that broke a rule, in the spec's order.
    pub ignored: Vec<Ignored>,
}

/// Whether `path` is a pack path under `assets/` with an image's extension.
fn sheet_path_ok(path: &str) -> bool {
    crate::pack::is_pack_path(path)
        && path.starts_with("assets/")
        && [".png", ".bmp", ".bm2"].iter().any(|e| path.ends_with(e))
}

/// A pack's entries that hold, each sheet with its path, and those that
/// don't. `from`: where the pack comes from; a HUD style's entries may
/// replace only HUD sheets.
fn check(src: &Source<'_>, from: Origin) -> (BTreeMap<String, String>, Vec<Ignored>) {
    let style = from == Origin::Style;
    let mut valid = BTreeMap::new();
    let mut ignored = Vec::new();
    let bad = |sheet: Option<&str>, code: &'static str, message: String| Ignored {
        from,
        source: src.source.to_string(),
        sheet: sheet.map(str::to_string),
        code,
        message,
    };
    let entries = match src.decl {
        StockSheetsDecl::Absent => return (valid, ignored),
        StockSheetsDecl::NotTable => {
            ignored.push(bad(
                None,
                "sheet_type",
                "stock_sheets must be a table of text values.".into(),
            ));
            return (valid, ignored);
        }
        StockSheetsDecl::Table(t) => t,
    };
    for (k, v) in entries {
        let Some(v) = v else {
            ignored.push(bad(
                Some(k),
                "sheet_type",
                "stock_sheets must be a table of text values.".into(),
            ));
            continue;
        };
        let Some((w, h)) = sheet_size(k) else {
            ignored.push(bad(
                Some(k),
                "sheet_unknown",
                format!("stock_sheets.{k} is not a stock sheet."),
            ));
            continue;
        };
        if !sheet_path_ok(v) {
            ignored.push(bad(
                Some(k),
                "sheet_path",
                format!(
                    "stock_sheets.{k} must be a pack path under assets/ ending .png, .bmp or .bm2."
                ),
            ));
            continue;
        }
        let Some(size) = src.images.get(v) else {
            ignored.push(bad(
                Some(k),
                "sheet_missing",
                format!("stock_sheets.{k} names {v}, which is not in the pack."),
            ));
            continue;
        };
        if *size != Some((w, h)) {
            ignored.push(bad(
                Some(k),
                "sheet_size",
                format!("stock_sheets.{k} must be a {w}×{h} image."),
            ));
            continue;
        }
        if style && !HUD_SHEETS.contains(&k.as_str()) {
            ignored.push(bad(
                Some(k),
                "sheet_style",
                format!(
                    "stock_sheets.{k} is not a HUD sheet, and a HUD style replaces only HUD sheets."
                ),
            ));
            continue;
        }
        valid.insert(k.clone(), v.clone());
    }
    (valid, ignored)
}

/// Picks each sheet's replacement (pack-format "Which replacement is
/// drawn"). `zone_files`: the sheets the zone's level files replace.
/// `zone_packs`: the zone's running packs in `CAPS_ACK` order. `personal`:
/// the running personal packs, in any order. `style`: the HUD style while it
/// runs.
///
/// `refused(from, source, path)` says the client won't load that image
/// (image limits) from the pack `source` of origin `from`: such an entry
/// replaces nothing and isn't reported, and the next source is drawn. The
/// origin keeps a personal pack apart from a zone pack whose id is the
/// personal pack's entry name. The spec's operation is this with nothing
/// refused.
pub fn resolve(
    zone_files: &BTreeSet<String>,
    zone_packs: &[Source<'_>],
    personal: &[Source<'_>],
    style: Option<&Source<'_>>,
    refused: impl Fn(Origin, &str, &str) -> bool,
) -> Resolution {
    let mut personal: Vec<&Source<'_>> = personal.iter().collect();
    personal.sort_by(|a, b| a.source.as_bytes().cmp(b.source.as_bytes()));
    let mut order: Vec<(Origin, &Source<'_>)> = Vec::new();
    if let Some(s) = style {
        order.push((Origin::Style, s));
    }
    order.extend(personal.into_iter().map(|s| (Origin::Personal, s)));
    order.extend(zone_packs.iter().map(|s| (Origin::ZonePack, s)));

    let mut out = Resolution::default();
    // Each source's usable entries, in winning order; the level files last.
    let mut layers: Vec<(Choice, BTreeMap<String, String>)> = Vec::new();
    for (from, src) in order {
        let (valid, ignored) = check(src, from);
        out.ignored.extend(ignored);
        let usable = valid
            .into_iter()
            .filter(|(_, path)| !refused(from, src.source, path))
            .collect();
        let choice = Choice {
            from,
            source: Some(src.source.to_string()),
            path: None,
        };
        layers.push((choice, usable));
    }
    let files = zone_files
        .iter()
        .filter(|s| sheet_size(s).is_some())
        .map(|s| (s.clone(), String::new()))
        .collect();
    layers.push((
        Choice {
            from: Origin::ZoneFiles,
            source: None,
            path: None,
        },
        files,
    ));

    let pick = |base: &Choice, path: &str| Choice {
        path: (base.from != Origin::ZoneFiles).then(|| path.to_string()),
        ..base.clone()
    };
    for (base, sheets) in &layers {
        for (sheet, path) in sheets {
            out.sheets
                .entry(sheet.clone())
                .or_insert_with(|| pick(base, path));
        }
    }
    for n in 1..=8u8 {
        let own = format!("ship{n}");
        let found = layers.iter().find_map(|(base, sheets)| {
            sheets
                .get_key_value(&own)
                .or_else(|| sheets.get_key_value("ships"))
                .map(|(sheet, path)| ShipArt {
                    sheet: sheet.clone(),
                    choice: pick(base, path),
                })
        });
        if let Some(art) = found {
            out.ship_art.insert(n, art);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(entries: &[(&str, &str)]) -> StockSheetsDecl {
        StockSheetsDecl::Table(
            entries
                .iter()
                .map(|(k, v)| (k.to_string(), Some(v.to_string())))
                .collect(),
        )
    }

    fn images(entries: &[(&str, u32, u32)]) -> BTreeMap<String, Option<(u32, u32)>> {
        entries
            .iter()
            .map(|&(p, w, h)| (p.to_string(), Some((w, h))))
            .collect()
    }

    #[test]
    fn manifest_table_is_read_in_byte_order() {
        let doc: toml_edit::DocumentMut =
            "[stock_sheets]\nwall = \"assets/w.png\"\nbombs = 7\nShips = \"x\"\n"
                .parse()
                .unwrap();
        let decl = StockSheetsDecl::from_manifest(doc.as_table());
        let StockSheetsDecl::Table(t) = decl else {
            panic!("a table")
        };
        let keys: Vec<&str> = t.keys().map(String::as_str).collect();
        assert_eq!(keys, ["Ships", "bombs", "wall"]);
        assert_eq!(t["bombs"], None);
        let doc: toml_edit::DocumentMut = "stock_sheets = [\"a\"]\n".parse().unwrap();
        assert_eq!(
            StockSheetsDecl::from_manifest(doc.as_table()),
            StockSheetsDecl::NotTable
        );
        let doc: toml_edit::DocumentMut = "name = \"x\"\n".parse().unwrap();
        assert!(!StockSheetsDecl::from_manifest(doc.as_table()).is_present());
    }

    #[test]
    fn a_refused_image_falls_through_to_the_next_source() {
        let a_decl = table(&[("bombs", "assets/b.png")]);
        let a_img = images(&[("assets/b.png", 160, 208)]);
        let b_decl = table(&[("bombs", "assets/b.png")]);
        let b_img = images(&[("assets/b.png", 160, 208)]);
        let packs = [
            Source {
                source: "zone.a",
                decl: &a_decl,
                images: &a_img,
            },
            Source {
                source: "zone.b",
                decl: &b_decl,
                images: &b_img,
            },
        ];
        let files = BTreeSet::from(["bombs".to_string()]);
        let r = resolve(&files, &packs, &[], None, |_, src, _| src == "zone.a");
        assert_eq!(r.sheets["bombs"].source.as_deref(), Some("zone.b"));
        assert!(
            r.ignored.is_empty(),
            "a refused image is not a broken entry"
        );
        let r = resolve(&files, &packs, &[], None, |_, _, _| true);
        assert_eq!(r.sheets["bombs"].from, Origin::ZoneFiles);
    }

    /// #682: a personal pack's entry name that is also a zone pack's id.
    /// Refusing one side's image refuses only that side: the next source in
    /// the spec's order is drawn, in each direction.
    #[test]
    fn a_refusal_is_by_origin_when_a_personal_entry_is_named_like_a_zone_pack() {
        let decl = table(&[("bombs", "assets/b.png")]);
        let img = images(&[("assets/b.png", 160, 208)]);
        let same = Source {
            source: "same.name",
            decl: &decl,
            images: &img,
        };
        let files = BTreeSet::from(["bombs".to_string()]);

        // The personal copy refused: the zone pack's is drawn.
        let r = resolve(&files, &[same], &[same], None, |from, _, _| {
            from == Origin::Personal
        });
        assert_eq!(r.sheets["bombs"].from, Origin::ZonePack);
        assert_eq!(r.sheets["bombs"].source.as_deref(), Some("same.name"));
        assert!(
            r.ignored.is_empty(),
            "a refused image is not a broken entry"
        );

        // The zone pack's copy refused, and the personal pack, holding the
        // same path, replaces another sheet: the level files are drawn.
        let other = table(&[("wall", "assets/w.png")]);
        let other_img = images(&[("assets/b.png", 160, 208), ("assets/w.png", 160, 32)]);
        let personal = Source {
            source: "same.name",
            decl: &other,
            images: &other_img,
        };
        let r = resolve(&files, &[same], &[personal], None, |from, _, _| {
            from == Origin::ZonePack
        });
        assert_eq!(r.sheets["bombs"].from, Origin::ZoneFiles);
        assert_eq!(r.sheets["wall"].from, Origin::Personal);
        assert!(r.ignored.is_empty());
    }

    /// #682: a broken entry names where its pack comes from, so a personal
    /// pack's is told from a zone pack's of the same name.
    #[test]
    fn an_ignored_entry_names_its_origin() {
        let decl = table(&[("bombs", "assets/b.png")]);
        let good = images(&[("assets/b.png", 160, 208)]);
        let wrong = images(&[("assets/b.png", 16, 16)]);
        let zone = Source {
            source: "same.name",
            decl: &decl,
            images: &good,
        };
        let personal = Source {
            images: &wrong,
            ..zone
        };
        let r = resolve(&BTreeSet::new(), &[zone], &[personal], None, |_, _, _| {
            false
        });
        assert_eq!(r.sheets["bombs"].from, Origin::ZonePack);
        let named: Vec<_> = r
            .ignored
            .iter()
            .map(|i| (i.from, i.source.as_str(), i.code))
            .collect();
        assert_eq!(named, [(Origin::Personal, "same.name", "sheet_size")]);
        let r = resolve(&BTreeSet::new(), &[personal], &[zone], None, |_, _, _| {
            false
        });
        assert_eq!(r.sheets["bombs"].from, Origin::Personal);
        assert_eq!(r.ignored[0].from, Origin::ZonePack);
    }

    #[test]
    fn every_hud_sheet_has_a_size() {
        for s in HUD_SHEETS {
            assert!(sheet_size(s).is_some(), "{s}");
        }
        assert_eq!(SHEETS.len(), 29 + 7 + 7, "the two size tables");
    }
}
