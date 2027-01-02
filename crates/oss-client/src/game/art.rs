//! Loads the Continuum graphics the game draws into one texture atlas.

use std::collections::HashMap;

use oss_assets::{AssetDirs, Image, decode_image};

use crate::gfx::{AtlasBuilder, Region};

/// Atlas side length. Every stock Continuum sheet fits comfortably.
const ATLAS_SIZE: u32 = 4096;

/// Tileset grid: 19×10 tiles of 16×16 pixels (ids 1..=190).
pub const TILESET_COLUMNS: u32 = 19;

/// Atlas regions for every sheet. Missing optional sheets are empty regions and simply
/// don't draw.
#[derive(Debug, Default, Clone)]
pub struct Art {
    pub white: Region,
    pub tiles: Region,
    pub ships: Region,
    pub bullets: Region,
    pub bombs: Region,
    pub mines: Region,
    pub explode0: Region,
    pub explode1: Region,
    pub explode2: Region,
    pub warp: Region,
    pub exhaust: Region,
    /// `trail.bm2`: weapon trails, 16-pixel frames, a row per weapon level.
    /// Drawn only with the trails effect on ([`crate::config::Cosmetics`]).
    pub trail: Region,
    pub over1: Region,
    pub over2: Region,
    pub over3: Region,
    pub over4: Region,
    pub over5: Region,
    pub goal: Region,
    pub flag: Region,
    pub hlthbar: Region,
    pub gradient: Region,
    pub engyfont: Region,
    /// `led.bm2`: the status panel's digits, ten 7×10 frames, 0 to 9.
    pub led: Region,
    /// `disp.bm2`: the status panel at the top right, 84×68, which the
    /// `led` digits are drawn into.
    pub disp: Region,
    pub tallfont: Region,
    /// `colors.bm2`: Continuum's UI palette, one colour per row and 128 columns of
    /// animation. Rows 1-3 are the three plies of a panel border and row 16 is the
    /// panel fill, which is what gives every box in the game its look.
    pub colors: Region,
    pub prizes: Region,
    pub shrapnel: Region,
    pub wall: Region,
    pub warppnt: Region,
    pub repel: Region,
    pub shield: Region,
    pub superpower: Region,
    pub icons: Region,
    pub icondoor: Region,
    pub empburst: Region,
    pub rocket: Region,
    /// Powerball: normal, phased and trail frames, a third each.
    pub powerb: Region,
    /// `spectate.bm2`: the 8×8 marks before a row of the stat box (the
    /// selection arrow, a spectator's S, and both together first).
    pub spectate: Region,
    /// Per-ship replacement sheets (`ship1`..`ship8` from LVZ files): region,
    /// and the width and height of its 40 frames, which need not be square.
    pub ship_sheets: [Option<(Region, u32, u32)>; 8],
    /// Packs' ship sheets (spec page `ship-visual`), by the session's
    /// `pack_idx` and the sheet id: region and frame width and height.
    pub pack_ships: HashMap<(u16, u16), (Region, u32, u32)>,
    /// The stock roll files (`wbroll.bm2` .. `shroll.bm2`), by ship: the 10
    /// roll blocks of 36-pixel frames. `None` where the file is missing or
    /// the ship's flat frames are replaced, so the ship is drawn level.
    pub ship_rolls: [Option<RollBlocks>; 8],
    /// Packs' roll images, keyed like [`Art::pack_ships`].
    pub pack_rolls: HashMap<(u16, u16), RollBlocks>,
    /// The game's 256 colours (the colour table of the install's
    /// `tiles.bm2`), which banners are drawn in. `None` when that file is
    /// missing or is not 8-bit; banners are then not drawn.
    pub banner_palette: Option<Box<super::banner::Palette>>,
}

/// A roll image in the atlas: one region per roll block (left 45 .. left 9,
/// right 9 .. right 45), each 40 headings in 10 columns and 4 rows.
pub type RollBlocks = [Region; 10];

/// The stock roll files, by ship (Warbird .. Shark), without extension.
pub const ROLL_FILES: [&str; 8] = [
    "wbroll", "jvroll", "sproll", "lvroll", "teroll", "weroll", "nwroll", "shroll",
];

/// A pack's ship sheet ready for the atlas: the image and its frame width and
/// height (10 columns and 4 rows of them).
#[derive(Debug, Clone)]
pub struct PackSheet {
    pub image: Image,
    pub frame_width: u32,
    pub frame_height: u32,
    /// The sheet's roll image (10 × 40 frames of the same size), if usable.
    pub roll: Option<Image>,
    /// For a skin sheet, the ships that may wear it (spec page `ship-visual`,
    /// "Skins"); `None` for a sheet that is not a skin.
    pub skin: Option<Vec<u8>>,
}

/// A running pack, as a source of stock sheets (pack-format "Stock
/// sheets"): one the zone offered, the HUD style, or a personal pack.
pub struct SheetPack<'a> {
    /// Its `pack_id`; for a personal pack, its entry name in the folder.
    pub pack_id: &'a str,
    pub decl: &'a oss_session::stock_sheets::StockSheetsDecl,
    pub files: &'a std::collections::BTreeMap<String, Vec<u8>>,
}

/// The sheets to draw in place of the stock ones: the LVZ's `lvz`, with the
/// replacements of `zone_packs` (running, in `CAPS_ACK` order) over them,
/// the player's running `personal` packs over those (keyed by entry name;
/// the first by the byte order of those names wins), and the player's HUD
/// `style` (while it runs) over all of them, as pack-format "Which
/// replacement is drawn" orders them. Keyed like [`load_with`]'s overrides.
/// Also gives the entries that broke a rule: a style's entry for a sheet
/// that isn't a HUD sheet is one (`sheet_style`).
///
/// Each source's images are kept apart by where it comes from, so a
/// personal pack whose entry name is a zone pack's id never draws that
/// pack's image, or the other way round, and an image refused on one side
/// doesn't count as loaded for the other. An image the client refuses under
/// the image limits replaces nothing, and the next source is drawn. One
/// whose pixels don't decode is `sheet_size`, reported like any broken
/// entry, and falls through too.
/// A ship drawn from a replacement has no roll image: [`load_full`] draws
/// it level.
pub fn stock_overrides(
    lvz: &HashMap<String, Image>,
    zone_packs: &[SheetPack<'_>],
    personal: &[SheetPack<'_>],
    style: Option<&SheetPack<'_>>,
) -> (
    HashMap<String, Image>,
    Vec<oss_session::stock_sheets::Ignored>,
) {
    stock_overrides_held(lvz, zone_packs, personal, style, |_, _| 0)
}

/// [`stock_overrides`], with each pack's image budget starting at
/// `start(origin, pack_id)` bytes instead of none. Every stock sheet
/// together is well within a pack's budget, so only a test, by starting it
/// spent, can make the client refuse a sheet.
fn stock_overrides_held(
    lvz: &HashMap<String, Image>,
    zone_packs: &[SheetPack<'_>],
    personal: &[SheetPack<'_>],
    style: Option<&SheetPack<'_>>,
    start: impl Fn(oss_session::stock_sheets::Origin, &str) -> u64,
) -> (
    HashMap<String, Image>,
    Vec<oss_session::stock_sheets::Ignored>,
) {
    use oss_session::stock_sheets::{self, Origin, Source, StockSheetsDecl};
    use std::collections::{BTreeMap, BTreeSet};

    // Every source with where it comes from: the zone's packs, the personal
    // packs, then the style.
    let all: Vec<(Origin, &SheetPack<'_>)> = zone_packs
        .iter()
        .map(|p| (Origin::ZonePack, p))
        .chain(personal.iter().map(|p| (Origin::Personal, p)))
        .chain(style.map(|p| (Origin::Style, p)))
        .collect();
    let mut decoded: BTreeMap<(Origin, String, String), Image> = BTreeMap::new();
    let mut images: Vec<BTreeMap<String, Option<(u32, u32)>>> = Vec::new();
    for &(origin, pack) in &all {
        let mut sizes: BTreeMap<String, Option<(u32, u32)>> = pack
            .files
            .iter()
            .map(|(path, data)| (path.clone(), oss_session::pack::image_size(data)))
            .collect();
        // The images the entries name, in key order, checked and decoded
        // against the pack's budget. One whose pixels don't decode is not an
        // image that decodes (`sheet_size`, reported); one over the limits
        // is refused (falls through, not reported).
        let mut held = start(origin, pack.pack_id);
        if let StockSheetsDecl::Table(t) = pack.decl {
            for (sheet, path) in t.iter().filter_map(|(k, v)| Some((k, v.as_ref()?))) {
                let (Some(want), Some(data)) =
                    (stock_sheets::sheet_size(sheet), pack.files.get(path))
                else {
                    continue;
                };
                let key = (origin, pack.pack_id.to_string(), path.clone());
                if sizes[path] != Some(want) || decoded.contains_key(&key) {
                    continue;
                }
                match oss_session::pack::check_image(data, held) {
                    Ok(bytes) => match decode_image(data) {
                        Ok(mut img) => {
                            held += bytes;
                            img.key_black_transparent();
                            decoded.insert(key, img);
                        }
                        Err(e) => {
                            log::warn!("pack {}: {path}: {e}", pack.pack_id);
                            sizes.insert(path.clone(), None);
                        }
                    },
                    Err(why) => log::warn!("pack {}: {path} not loaded: {why}", pack.pack_id),
                }
            }
        }
        images.push(sizes);
    }
    let source = |i: usize| Source {
        source: all[i].1.pack_id,
        decl: all[i].1.decl,
        images: &images[i],
    };
    let of = |origin: Origin| -> Vec<Source<'_>> {
        (0..all.len())
            .filter(|&i| all[i].0 == origin)
            .map(source)
            .collect()
    };
    let (zone_sources, personal_sources) = (of(Origin::ZonePack), of(Origin::Personal));
    let style_source = of(Origin::Style).pop();
    let zone_files: BTreeSet<String> = lvz.keys().cloned().collect();
    // By origin as well as name: a personal pack's entry name may be a zone
    // pack's id, and each side loads its own images.
    let refused = |from: Origin, source: &str, path: &str| {
        !decoded.contains_key(&(from, source.to_string(), path.to_string()))
    };
    let chosen = stock_sheets::resolve(
        &zone_files,
        &zone_sources,
        &personal_sources,
        style_source.as_ref(),
        refused,
    );

    let mut out = lvz.clone();
    for (sheet, choice) in &chosen.sheets {
        if choice.from == Origin::ZoneFiles {
            continue;
        }
        let (Some(source), Some(path)) = (&choice.source, &choice.path) else {
            continue;
        };
        if let Some(img) = decoded.get(&(choice.from, source.clone(), path.clone())) {
            out.insert(sheet.clone(), img.clone());
        }
    }
    // A ship whose first source replaces `ships` but not its own sheet is
    // drawn from `ships`, whatever a later source replaces.
    for (n, art) in &chosen.ship_art {
        if art.sheet == "ships" {
            out.remove(&format!("ship{n}"));
        }
    }
    (out, chosen.ignored)
}

/// Sheets an LVZ file can replace, by file name without extension (lowercase),
/// besides `ship1`..`ship8`. Mirrors the graphics nullspace lets zones override.
pub const OVERRIDABLE: &[&str] = &[
    "ships", "bullets", "bombs", "mines", "explode0", "explode1", "explode2", "warp", "exhaust",
    "trail", "goal", "flag", "prizes", "shrapnel", "warppnt", "repel", "shield", "super",
    "empburst", "rocket", "powerb", "over1", "over2", "over3", "over4", "over5", "wall",
    "gradient",
];

/// Whether an LVZ file named `stem` (no extension, lowercase) replaces a standard sheet.
pub fn is_overridable(stem: &str) -> bool {
    OVERRIDABLE.contains(&stem)
        || stem
            .strip_prefix("ship")
            .and_then(|n| n.parse::<u8>().ok())
            .is_some_and(|n| (1..=8).contains(&n))
}

impl Art {
    /// Region for tile id `id` (1..=190) in the tileset.
    pub fn tile(&self, id: u8) -> Region {
        self.tiles.frame(16, 16, id.saturating_sub(1) as u32)
    }

    /// Ship sprite for ship type `kind` (0..8) facing `direction` (0..40).
    pub fn ship(&self, kind: u8, direction: u8) -> Region {
        if let Some(Some((sheet, fw, fh))) = self.ship_sheets.get(kind as usize) {
            return sheet.frame(*fw, *fh, direction as u32 % 40);
        }
        self.ships
            .frame(36, 36, kind as u32 * 40 + direction as u32 % 40)
    }

    /// [`Art::ship`] rolled `roll` steps of 9 degrees (negative: left),
    /// from the stock roll file; level when there is none.
    pub fn ship_rolled(&self, kind: u8, direction: u8, roll: i8) -> Region {
        if let (Some(Some(blocks)), Some(b)) =
            (self.ship_rolls.get(kind as usize), super::roll::block(roll))
        {
            return blocks[b as usize].frame(36, 36, direction as u32 % 40);
        }
        self.ship(kind, direction)
    }

    /// Frame `direction` (0..40) of a pack's ship sheet, if it is in the
    /// atlas.
    pub fn pack_ship(&self, pack_idx: u16, sprite_id: u16, direction: u8) -> Option<Region> {
        let (sheet, fw, fh) = self.pack_ships.get(&(pack_idx, sprite_id))?;
        Some(sheet.frame(*fw, *fh, direction as u32 % 40))
    }

    /// [`Art::pack_ship`] rolled `roll` steps, from the sheet's roll image;
    /// level when it has none.
    pub fn pack_ship_rolled(
        &self,
        pack_idx: u16,
        sprite_id: u16,
        direction: u8,
        roll: i8,
    ) -> Option<Region> {
        let (_, fw, fh) = self.pack_ships.get(&(pack_idx, sprite_id))?;
        if let (Some(blocks), Some(b)) = (
            self.pack_rolls.get(&(pack_idx, sprite_id)),
            super::roll::block(roll),
        ) {
            return Some(blocks[b as usize].frame(*fw, *fh, direction as u32 % 40));
        }
        self.pack_ship(pack_idx, sprite_id, direction)
    }
}

/// The frame size of an LVZ ship sheet (`ship1`..`ship8`): 40 square frames
/// (10 by 4 in the stock layout), whatever the image's proportions. `None`
/// when that gives frames under a pixel. Packs' `[[ship_sheet]]` tables give
/// their frame size instead, and may be non-square; [`Art::ship_sheets`]
/// holds width and height for those.
pub fn lvz_ship_frame(width: u32, height: u32) -> Option<(u32, u32)> {
    let side = ((f64::from(width) * f64::from(height) / 40.0).sqrt()) as u32;
    (side > 0).then_some((side, side))
}

/// Adds a roll image of `fw` × `fh` frames to the atlas a block at a time:
/// blocks pack better than one tall image. `None` if a block doesn't fit.
fn add_roll(atlas: &mut AtlasBuilder, roll: &Image, fw: u32, fh: u32) -> Option<RollBlocks> {
    let blocks: Option<Vec<Region>> = (0..10)
        .map(|b| atlas.add(&roll.crop(0, b * 4 * fh, 10 * fw, 4 * fh)))
        .collect();
    blocks.and_then(|b| RollBlocks::try_from(b).ok())
}

/// The pack sheets with a roll image whose flat sheet made it into the atlas.
fn sheets_with_roll<'a>(
    pack_sheets: &'a HashMap<(u16, u16), PackSheet>,
    art: &Art,
) -> Vec<(&'a (u16, u16), &'a PackSheet)> {
    pack_sheets
        .iter()
        .filter(|(k, s)| s.roll.is_some() && art.pack_ships.contains_key(k))
        .collect()
}

/// Picks the frame of a looping animation of `count` frames lasting `duration` seconds.
pub fn anim_frame(
    sheet: Region,
    fw: u32,
    fh: u32,
    first: u32,
    count: u32,
    duration: f32,
    t: f32,
) -> Region {
    if count == 0 || duration <= 0.0 {
        return sheet.frame(fw, fh, first);
    }
    let phase = (t / duration).rem_euclid(1.0);
    let i = ((phase * count as f32) as u32).min(count - 1);
    sheet.frame(fw, fh, first + i)
}

/// Picks the frame of a one-shot animation; `None` once it has finished.
pub fn once_frame(sheet: Region, fw: u32, fh: u32, duration: f32, t: f32) -> Option<Region> {
    let count = sheet.frame_count(fw, fh);
    if t < 0.0 || t >= duration || count == 0 {
        return None;
    }
    let i = ((t / duration * count as f32) as u32).min(count - 1);
    Some(sheet.frame(fw, fh, i))
}

/// Prepares a tileset image: black is transparent only in fly-over/under and later
/// tiles (ids 173+), matching Continuum, so walls stay opaque.
pub fn prepare_tileset(mut img: Image) -> Image {
    let w = img.width;
    for id in 173u32..=190 {
        let i = id - 1;
        let (tx, ty) = ((i % TILESET_COLUMNS) * 16, (i / TILESET_COLUMNS) * 16);
        for y in ty..(ty + 16).min(img.height) {
            for x in tx..(tx + 16).min(w) {
                let p = ((y * w + x) * 4) as usize;
                if img.rgba[p] == 0 && img.rgba[p + 1] == 0 && img.rgba[p + 2] == 0 {
                    img.rgba[p + 3] = 0;
                }
            }
        }
    }
    img
}

/// Builds the atlas. `level_tileset` is the `.lvl`'s embedded BMP, if any; otherwise
/// the install's `tiles.bm2` is used.
pub fn load(dir: &AssetDirs, level_tileset: Option<&[u8]>) -> Result<(Art, u32, Vec<u8>), String> {
    load_with(dir, level_tileset, &HashMap::new())
}

/// [`load`] with sheets replaced by `overrides` (keyed by lowercase name without
/// extension, as in [`OVERRIDABLE`] and `ship1`..`ship8`; already colour-keyed).
pub fn load_with(
    dir: &AssetDirs,
    level_tileset: Option<&[u8]>,
    overrides: &HashMap<String, Image>,
) -> Result<(Art, u32, Vec<u8>), String> {
    load_full(dir, level_tileset, overrides, &HashMap::new())
}

/// [`load_with`] plus packs' ship sheets, keyed by `pack_idx` and sheet id.
/// A sheet the atlas has no room for is left out (its ships are drawn stock).
pub fn load_full(
    dir: &AssetDirs,
    level_tileset: Option<&[u8]>,
    overrides: &HashMap<String, Image>,
    pack_sheets: &HashMap<(u16, u16), PackSheet>,
) -> Result<(Art, u32, Vec<u8>), String> {
    let mut atlas = AtlasBuilder::new(ATLAS_SIZE);
    let mut add = |img: &Image| {
        atlas
            .add(img)
            .ok_or_else(|| "texture atlas full".to_string())
    };

    let mut art = Art {
        white: add(&Image::filled(1, 1, [255; 4]).map_err(|e| e.to_string())?)?,
        ..Art::default()
    };

    // Banners index Continuum's own colours, whatever tileset the map has.
    art.banner_palette = dir
        .graphic_bytes("tiles")
        .ok()
        .and_then(|data| oss_assets::bmp_palette(&data))
        .map(Box::new);

    let tileset = match level_tileset.map(decode_image) {
        Some(Ok(img)) => img,
        Some(Err(e)) => {
            log::warn!("map tileset unreadable ({e}); using default tiles");
            dir.load_graphic("tiles").map_err(|e| e.to_string())?
        }
        None => dir.load_graphic("tiles").map_err(|e| e.to_string())?,
    };
    art.tiles = add(&prepare_tileset(tileset))?;
    // Loaded before the sheet helper below, because black is a colour here (row 0
    // is "blank") and must not be keyed out.
    art.colors = match dir.load_graphic("colors") {
        Ok(img) => add(&img)?,
        Err(e) => {
            log::warn!("{e}");
            Region::default()
        }
    };

    let mut sheet = |name: &str, required: bool| -> Result<Region, String> {
        if let Some(img) = overrides.get(&name.to_ascii_lowercase()) {
            return add(img);
        }
        match dir.load_graphic(name) {
            Ok(mut img) => {
                img.key_black_transparent();
                add(&img)
            }
            Err(e) if required => Err(e.to_string()),
            Err(e) => {
                log::warn!("{e}");
                Ok(Region::default())
            }
        }
    };
    art.ships = sheet("ships", true)?;
    art.bullets = sheet("bullets", false)?;
    art.bombs = sheet("bombs", false)?;
    art.mines = sheet("mines", false)?;
    art.explode0 = sheet("explode0", false)?;
    art.explode1 = sheet("explode1", false)?;
    art.explode2 = sheet("explode2", false)?;
    art.warp = sheet("warp", false)?;
    art.exhaust = sheet("exhaust", false)?;
    art.trail = sheet("trail", false)?;
    art.over1 = sheet("over1", false)?;
    art.over2 = sheet("over2", false)?;
    art.over3 = sheet("over3", false)?;
    art.over4 = sheet("over4", false)?;
    art.over5 = sheet("over5", false)?;
    art.goal = sheet("goal", false)?;
    art.flag = sheet("flag", false)?;
    art.hlthbar = sheet("hlthbar", false)?;
    art.gradient = sheet("gradient", false)?;
    art.engyfont = sheet("engyfont", false)?;
    art.led = sheet("led", false)?;
    art.disp = sheet("disp", false)?;
    art.tallfont = sheet("tallfont", false)?;
    art.prizes = sheet("prizes", false)?;
    art.shrapnel = sheet("shrapnel", false)?;
    art.wall = sheet("wall", false)?;
    art.warppnt = sheet("warppnt", false)?;
    art.repel = sheet("repel", false)?;
    art.shield = sheet("shield", false)?;
    art.superpower = sheet("super", false)?;
    art.icons = sheet("Icons", false)?;
    art.icondoor = sheet("icondoor", false)?;
    art.empburst = sheet("empburst", false)?;
    art.rocket = sheet("rocket", false)?;
    art.powerb = sheet("powerb", false)?;
    art.spectate = sheet("spectate", false)?;
    drop(sheet);
    for (k, slot) in art.ship_sheets.iter_mut().enumerate() {
        if let Some(img) = overrides.get(&format!("ship{}", k + 1))
            && let Some((fw, fh)) = lvz_ship_frame(img.width, img.height)
        {
            *slot = Some((add(img)?, fw, fh));
        }
    }
    // The stock roll files, for ships whose flat frames are stock.
    let ships_replaced = overrides.contains_key("ships");
    let mut stock_rolls = Vec::new();
    for (k, name) in ROLL_FILES.iter().enumerate() {
        if ships_replaced || art.ship_sheets[k].is_some() {
            continue;
        }
        match dir.load_graphic(name) {
            Ok(mut img) if img.width == 360 && img.height == 1440 => {
                img.key_black_transparent();
                stock_rolls.push((k, img));
            }
            Ok(img) => log::warn!(
                "{name} is {}x{}, not 360x1440; that ship is drawn level",
                img.width,
                img.height
            ),
            Err(e) => log::debug!("no roll frames: {e}"),
        }
    }
    drop(add);
    // Biggest first, so one sheet that won't fit doesn't push out the rest.
    let mut sheets: Vec<(&(u16, u16), &PackSheet)> = pack_sheets.iter().collect();
    sheets.sort_by_key(|(k, s)| (std::cmp::Reverse(s.image.width * s.image.height), **k));
    for (&key, sheet) in sheets {
        match atlas.add(&sheet.image) {
            Some(region) => {
                art.pack_ships
                    .insert(key, (region, sheet.frame_width, sheet.frame_height));
            }
            None => log::warn!(
                "ship sheet {} of pack {} ({}x{}) doesn't fit the texture atlas; drawn stock",
                key.1,
                key.0,
                sheet.image.width,
                sheet.image.height
            ),
        }
    }
    // Roll frames are a nicety: they go in after every flat sheet, stock
    // ones first, and a roll image that doesn't fit is drawn level.
    for (k, img) in stock_rolls {
        match add_roll(&mut atlas, &img, 36, 36) {
            Some(blocks) => art.ship_rolls[k] = Some(blocks),
            None => log::warn!(
                "{} doesn't fit the texture atlas; drawn level",
                ROLL_FILES[k]
            ),
        }
    }
    let mut rolls: Vec<(&(u16, u16), &PackSheet)> = sheets_with_roll(pack_sheets, &art);
    rolls.sort_by_key(|(k, s)| (std::cmp::Reverse(s.image.width * s.image.height), **k));
    for (&key, sheet) in rolls {
        let Some(roll) = &sheet.roll else { continue };
        match add_roll(&mut atlas, roll, sheet.frame_width, sheet.frame_height) {
            Some(blocks) => {
                art.pack_rolls.insert(key, blocks);
            }
            None => log::warn!(
                "the roll image of ship sheet {} of pack {} doesn't fit the texture atlas; drawn level",
                key.1,
                key.0
            ),
        }
    }

    let size = atlas.size();
    Ok((art, size, atlas.into_pixels()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_lvz_ship_sheet_has_forty_square_frames() {
        // The stock 10 by 4 layout at the stock size and larger.
        assert_eq!(lvz_ship_frame(360, 144), Some((36, 36)));
        assert_eq!(lvz_ship_frame(960, 384), Some((96, 96)));
        // Other proportions still give 40 frames' worth of square side.
        assert_eq!(lvz_ship_frame(1440, 36), Some((36, 36)));
        assert_eq!(lvz_ship_frame(4, 2), None);
        assert_eq!(lvz_ship_frame(0, 0), None);
    }

    /// The stat box's marks come from the bundled `spectate.bm2`, which
    /// has a tile for each of them.
    #[test]
    fn the_stat_box_marks_are_in_the_atlas() {
        use crate::game::statbox::{MARKER_TILE, Marker};
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dirs = AssetDirs::locate(&oss_assets::AssetSearch {
            dev_dir: Some(root.join("assets/classic")),
            ..Default::default()
        })
        .expect("the bundled assets");
        let (art, _, _) = load(&dirs, None).expect("atlas");
        let tiles = art.spectate.frame_count(MARKER_TILE, MARKER_TILE);
        for m in [
            Marker::Selected,
            Marker::Spectator,
            Marker::SelectedSpectator,
        ] {
            assert!(m.tile() < tiles, "{m:?} has a tile");
        }
        assert_eq!(
            art.spectate.frame(MARKER_TILE, MARKER_TILE, 0).w,
            MARKER_TILE
        );
    }

    /// The status panel's sheets come from the bundled `led.bm2` and
    /// `disp.bm2`, and a replaced `led` (a pack's or HUD style's, through
    /// the overrides) is the one in the atlas (oss-client#626).
    #[test]
    fn the_status_panel_sheets_are_in_the_atlas_and_led_can_be_replaced() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dirs = AssetDirs::locate(&oss_assets::AssetSearch {
            dev_dir: Some(root.join("assets/classic")),
            ..Default::default()
        })
        .expect("the bundled assets");
        let (art, ..) = load(&dirs, None).expect("atlas");
        assert_eq!((art.led.w, art.led.h), (70, 10));
        assert_eq!((art.disp.w, art.disp.h), (84, 68));
        let pixel = |atlas: &[u8], width: u32, r: Region| {
            let i = ((r.y * width + r.x) * 4) as usize;
            [atlas[i], atlas[i + 1], atlas[i + 2], atlas[i + 3]]
        };
        let replaced = [10, 200, 30, 255];
        let overrides = HashMap::from([(
            "led".to_string(),
            Image::filled(70, 10, replaced).expect("image"),
        )]);
        let (art, width, atlas) = load_with(&dirs, None, &overrides).expect("atlas");
        assert_eq!((art.led.w, art.led.h), (70, 10));
        assert_eq!(pixel(&atlas, width, art.led), replaced);
        assert_eq!(pixel(&atlas, width, art.led.frame(7, 10, 9)), replaced);
    }

    /// The example Big Ship pack's sheet goes into the atlas under its
    /// `pack_idx` and id, in 56-pixel frames; one too big for the atlas is
    /// left out instead of failing the build.
    #[test]
    fn pack_ship_sheets_join_the_atlas() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dirs = AssetDirs::locate(&oss_assets::AssetSearch {
            dev_dir: Some(root.join("assets/classic")),
            ..Default::default()
        })
        .expect("the bundled assets");
        let pack = oss_session::pack::load_local(&root.join("examples/big-ship"))
            .expect("the example pack loads");
        let sheets = pack.ship_sheets();
        assert!(sheets.invalid.is_empty());
        let sheet = &sheets.valid[0];
        assert_eq!(
            (sheet.id, sheet.frame_width, sheet.frame_height),
            (1, 56, 56)
        );
        let image = decode_image(&pack.files[&sheet.asset]).expect("a PNG");

        let mut packs = HashMap::new();
        packs.insert(
            (2, 1),
            PackSheet {
                image,
                frame_width: 56,
                frame_height: 56,
                roll: None,
                skin: None,
            },
        );
        packs.insert(
            (2, 9),
            PackSheet {
                image: Image::filled(ATLAS_SIZE + 10, 40, [1; 4]).expect("image"),
                frame_width: (ATLAS_SIZE + 10) / 10,
                frame_height: 10,
                roll: None,
                skin: None,
            },
        );
        let (art, _, _) = load_full(&dirs, None, &HashMap::new(), &packs).expect("atlas");
        let up = art.pack_ship(2, 1, 0).expect("in the atlas");
        let right = art.pack_ship(2, 1, 10).expect("in the atlas");
        assert_eq!((up.w, up.h), (56, 56));
        assert_ne!((up.x, up.y), (right.x, right.y));
        assert_eq!(art.pack_ship(2, 9, 0), None, "too big: drawn stock");
        assert_eq!(art.pack_ship(3, 1, 0), None, "another pack_idx");
    }

    fn bundled() -> AssetDirs {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        AssetDirs::locate(&oss_assets::AssetSearch {
            dev_dir: Some(root.join("assets/classic")),
            ..Default::default()
        })
        .expect("the bundled assets")
    }

    /// The summed difference of two equal-sized regions of the atlas.
    fn difference(pixels: &[u8], size: u32, a: Region, b: Region) -> u64 {
        let mut d = 0;
        for y in 0..a.h.min(b.h) {
            for x in 0..a.w.min(b.w) {
                let pa = (((a.y + y) * size + a.x + x) * 4) as usize;
                let pb = (((b.y + y) * size + b.x + x) * 4) as usize;
                for c in 0..4 {
                    d += u64::from(pixels[pa + c].abs_diff(pixels[pb + c]));
                }
            }
        }
        d
    }

    /// Every bundled roll file loads in 10 blocks, and each belongs to its
    /// ship: its slightest roll looks more like that ship than any other.
    #[test]
    fn stock_roll_files_load_for_their_ships() {
        let (art, size, pixels) = load(&bundled(), None).expect("atlas");
        for kind in 0..8u8 {
            let blocks = art.ship_rolls[kind as usize].expect("a roll file");
            assert!(blocks.iter().all(|b| (b.w, b.h) == (360, 144)));
            assert_eq!(art.ship_rolled(kind, 7, 0), art.ship(kind, 7), "level");
            let right9 = art.ship_rolled(kind, 7, 1);
            assert_eq!((right9.w, right9.h), (36, 36));
            assert_ne!(right9, art.ship(kind, 7));
            let closest = (0..8u8)
                .min_by_key(|&k| difference(&pixels, size, right9, art.ship(k, 7)))
                .unwrap();
            assert_eq!(closest, kind, "{}", ROLL_FILES[kind as usize]);
        }
        // Left 45 is the top block, right 45 the bottom one.
        let wb = art.ship_rolls[0].unwrap();
        assert_eq!(art.ship_rolled(0, 0, -5), wb[0].frame(36, 36, 0));
        assert_eq!(art.ship_rolled(0, 39, 5), wb[9].frame(36, 36, 39));
    }

    /// A zone's own ship graphics have no matching roll frames: drawn level.
    #[test]
    fn replaced_ships_have_no_stock_roll() {
        let lvz = Image::filled(360, 144, [9; 4]).expect("image");
        let mut overrides = HashMap::new();
        overrides.insert("ship2".to_string(), lvz.clone());
        let (art, _, _) = load_with(&bundled(), None, &overrides).expect("atlas");
        assert!(art.ship_rolls[1].is_none());
        assert!(art.ship_rolls[0].is_some());
        assert_eq!(art.ship_rolled(1, 3, 4), art.ship(1, 3));
        overrides.insert(
            "ships".to_string(),
            Image::filled(360, 1152, [9; 4]).unwrap(),
        );
        let (art, _, _) = load_with(&bundled(), None, &overrides).expect("atlas");
        assert!(art.ship_rolls.iter().all(Option::is_none));
    }

    /// The example skins pack: three Warbird skins with roll images, all
    /// usable, and all of them fit the atlas beside the stock ships.
    #[test]
    fn example_skins_join_the_atlas() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let pack = oss_session::pack::load_local(&root.join("examples/skins"))
            .expect("the example pack loads");
        let sheets = pack.ship_sheets();
        assert!(sheets.invalid.is_empty());
        assert_eq!(sheets.valid.len(), 3);
        let mut packs = HashMap::new();
        for sheet in &sheets.valid {
            assert_eq!(sheet.skin.as_deref(), Some(&[0u8][..]), "Warbird skins");
            assert_eq!((sheet.frame_width, sheet.frame_height), (36, 36));
            let roll = sheet.roll_asset.as_ref().expect("a roll image");
            packs.insert(
                (3, sheet.id),
                PackSheet {
                    image: decode_image(&pack.files[&sheet.asset]).expect("a PNG"),
                    frame_width: 36,
                    frame_height: 36,
                    roll: Some(decode_image(&pack.files[roll]).expect("a PNG")),
                    skin: sheet.skin.clone(),
                },
            );
        }
        let (art, _, _) = load_full(&bundled(), None, &HashMap::new(), &packs).expect("atlas");
        for id in 1..=3 {
            let level = art.pack_ship(3, id, 7).expect("in the atlas");
            let rolled = art.pack_ship_rolled(3, id, 7, 4).expect("rolled");
            assert_ne!(level, rolled, "skin {id} has roll frames");
        }
    }

    /// A pack sheet's roll image goes into the atlas a block at a time, at
    /// the largest frames a roll image may have, beside the stock roll files.
    #[test]
    fn pack_roll_images_join_the_atlas() {
        let (fw, fh) = (64, 64);
        let mut roll = Image::filled(10 * fw, 40 * fh, [0; 4]).expect("image");
        // Mark each block with its own colour.
        for b in 0..10u32 {
            for y in b * 4 * fh..(b + 1) * 4 * fh {
                for x in 0..10 * fw {
                    let p = ((y * 10 * fw + x) * 4) as usize;
                    roll.rgba[p..p + 4].copy_from_slice(&[b as u8 + 1, 0, 0, 255]);
                }
            }
        }
        let mut packs = HashMap::new();
        packs.insert(
            (1, 4),
            PackSheet {
                image: Image::filled(10 * fw, 4 * fh, [200; 4]).expect("image"),
                frame_width: fw,
                frame_height: fh,
                roll: Some(roll),
                skin: None,
            },
        );
        packs.insert(
            (1, 5),
            PackSheet {
                image: Image::filled(360, 144, [100; 4]).expect("image"),
                frame_width: 36,
                frame_height: 36,
                roll: None,
                skin: None,
            },
        );
        let (art, size, pixels) =
            load_full(&bundled(), None, &HashMap::new(), &packs).expect("atlas");
        let at = |r: Region| pixels[((r.y * size + r.x) * 4) as usize];
        assert_eq!(art.pack_ship_rolled(1, 4, 3, 0), art.pack_ship(1, 4, 3));
        for (step, colour) in [(-5, 1), (-1, 5), (1, 6), (5, 10)] {
            let r = art.pack_ship_rolled(1, 4, 3, step).expect("rolled");
            assert_eq!((r.w, r.h), (fw, fh));
            assert_eq!(at(r), colour, "roll step {step}");
        }
        // No roll image: level.
        assert_eq!(art.pack_ship_rolled(1, 5, 3, 5), art.pack_ship(1, 5, 3));
        assert_eq!(art.pack_ship_rolled(1, 6, 3, 5), None, "no such sheet");
    }

    /// A PNG of `w` × `h` pixels, every one opaque `rgb`.
    fn png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, w, h);
            enc.set_color(png::ColorType::Rgba);
            let mut wr = enc.write_header().unwrap();
            let px: Vec<u8> = (0..w * h)
                .flat_map(|_| [rgb[0], rgb[1], rgb[2], 255])
                .collect();
            wr.write_image_data(&px).unwrap();
        }
        out
    }

    fn sheet_pack(
        entries: &[(&str, &str)],
        files: &[(&str, Vec<u8>)],
    ) -> (
        oss_session::stock_sheets::StockSheetsDecl,
        std::collections::BTreeMap<String, Vec<u8>>,
    ) {
        (
            oss_session::stock_sheets::StockSheetsDecl::Table(
                entries
                    .iter()
                    .map(|(k, v)| (k.to_string(), Some(v.to_string())))
                    .collect(),
            ),
            files
                .iter()
                .map(|(p, d)| (p.to_string(), d.clone()))
                .collect(),
        )
    }

    fn red_at_origin(img: &Image) -> bool {
        img.pixel(0, 0).unwrap()[..3] == [255, 0, 0]
    }

    /// #627: the HUD style's HUD sheet beats a zone pack's and the LVZ's;
    /// its entry for a sheet that isn't a HUD sheet is `sheet_style`, and
    /// the zone pack's is drawn.
    #[test]
    fn the_style_replaces_hud_sheets_only_ahead_of_the_rest() {
        let blue = |w, h| Image::filled(w, h, [0, 0, 255, 255]).unwrap();
        let lvz = HashMap::from([
            ("hlthbar".to_string(), blue(232, 28)),
            ("bombs".to_string(), blue(160, 208)),
        ]);
        let (dz, fz) = sheet_pack(
            &[("hlthbar", "assets/h.png"), ("bombs", "assets/b.png")],
            &[
                ("assets/h.png", png(232, 28, [0, 255, 0])),
                ("assets/b.png", png(160, 208, [0, 255, 0])),
            ],
        );
        let (ds, fs) = sheet_pack(
            &[("hlthbar", "assets/h.png"), ("bombs", "assets/b.png")],
            &[
                ("assets/h.png", png(232, 28, [255, 0, 0])),
                ("assets/b.png", png(160, 208, [255, 0, 0])),
            ],
        );
        let zone = [SheetPack {
            pack_id: "zone.pack",
            decl: &dz,
            files: &fz,
        }];
        let style = SheetPack {
            pack_id: "example.style",
            decl: &ds,
            files: &fs,
        };
        let (out, ignored) = stock_overrides(&lvz, &zone, &[], Some(&style));
        assert!(red_at_origin(&out["hlthbar"]), "the style's");
        assert_eq!(
            out["bombs"].pixel(0, 0).unwrap()[..3],
            [0, 255, 0],
            "the zone pack's"
        );
        let named: Vec<_> = ignored
            .iter()
            .map(|i| (i.source.as_str(), i.sheet.as_deref(), i.code))
            .collect();
        assert_eq!(named, [("example.style", Some("bombs"), "sheet_style")]);
        let (out, ignored) = stock_overrides(&lvz, &zone, &[], None);
        assert_eq!(
            out["hlthbar"].pixel(0, 0).unwrap()[..3],
            [0, 255, 0],
            "no style"
        );
        assert!(ignored.is_empty());
    }

    fn rgb_at_origin(img: &Image) -> [u8; 3] {
        let px = img.pixel(0, 0).unwrap();
        [px[0], px[1], px[2]]
    }

    /// #577: a personal pack's replacement beats a zone pack's, which beats
    /// the LVZ's; a sheet the personal pack doesn't replace is the zone
    /// pack's, and one neither replaces the LVZ's.
    #[test]
    fn a_personal_pack_beats_a_zone_pack_which_beats_the_lvz() {
        let blue = |w, h| Image::filled(w, h, [0, 0, 255, 255]).unwrap();
        let lvz = HashMap::from([
            ("ship3".to_string(), blue(360, 144)),
            ("bombs".to_string(), blue(160, 208)),
            ("wall".to_string(), blue(160, 32)),
        ]);
        let (dz, fz) = sheet_pack(
            &[("ship3", "assets/z/s.png"), ("bombs", "assets/z/b.png")],
            &[
                ("assets/z/s.png", png(360, 144, [0, 255, 0])),
                ("assets/z/b.png", png(160, 208, [0, 255, 0])),
            ],
        );
        let (dp, fp) = sheet_pack(
            &[("ship3", "assets/p/s.png")],
            &[("assets/p/s.png", png(360, 144, [255, 0, 0]))],
        );
        let zone = [SheetPack {
            pack_id: "zone.pack",
            decl: &dz,
            files: &fz,
        }];
        let personal = [SheetPack {
            pack_id: "mine.zip",
            decl: &dp,
            files: &fp,
        }];
        let (out, ignored) = stock_overrides(&lvz, &zone, &personal, None);
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_eq!(
            rgb_at_origin(&out["ship3"]),
            [255, 0, 0],
            "the personal pack's"
        );
        assert_eq!(rgb_at_origin(&out["bombs"]), [0, 255, 0], "the zone pack's");
        assert_eq!(rgb_at_origin(&out["wall"]), [0, 0, 255], "the LVZ's");
        // Without the personal pack, the zone pack's again.
        let (out, _) = stock_overrides(&lvz, &zone, &[], None);
        assert_eq!(rgb_at_origin(&out["ship3"]), [0, 255, 0]);
    }

    /// #577: between two personal packs, the first by the byte order of
    /// their entry names wins, whatever order they are given in; a sheet
    /// only the second replaces is the second's.
    #[test]
    fn the_first_personal_pack_by_entry_name_wins() {
        let (da, fa) = sheet_pack(
            &[("ship1", "assets/s.png")],
            &[("assets/s.png", png(360, 144, [255, 0, 0]))],
        );
        let (db, fb) = sheet_pack(
            &[("ship1", "assets/s.png"), ("bombs", "assets/b.png")],
            &[
                ("assets/s.png", png(360, 144, [0, 255, 0])),
                ("assets/b.png", png(160, 208, [0, 255, 0])),
            ],
        );
        // "B.zip" sorts before "a.zip" by bytes ('B' is 0x42, 'a' 0x61).
        let personal = [
            SheetPack {
                pack_id: "a.zip",
                decl: &da,
                files: &fa,
            },
            SheetPack {
                pack_id: "B.zip",
                decl: &db,
                files: &fb,
            },
        ];
        let (out, ignored) = stock_overrides(&HashMap::new(), &[], &personal, None);
        assert!(ignored.is_empty(), "{ignored:?}");
        assert_eq!(rgb_at_origin(&out["ship1"]), [0, 255, 0], "B.zip's");
        assert_eq!(rgb_at_origin(&out["bombs"]), [0, 255, 0]);
        let reversed = [
            SheetPack {
                pack_id: "B.zip",
                decl: &db,
                files: &fb,
            },
            SheetPack {
                pack_id: "a.zip",
                decl: &da,
                files: &fa,
            },
        ];
        let (out, _) = stock_overrides(&HashMap::new(), &[], &reversed, None);
        assert_eq!(
            rgb_at_origin(&out["ship1"]),
            [0, 255, 0],
            "the order given doesn't count"
        );
    }

    /// #577: a personal pack whose entry name is a zone pack's id draws its
    /// own image, not the zone pack's at the same path, and the zone pack's
    /// other sheets are still the zone pack's.
    #[test]
    fn a_personal_entry_named_like_a_zone_pack_draws_its_own_images() {
        let (dz, fz) = sheet_pack(
            &[("ship2", "assets/s.png"), ("bombs", "assets/b.png")],
            &[
                ("assets/s.png", png(360, 144, [0, 255, 0])),
                ("assets/b.png", png(160, 208, [0, 255, 0])),
            ],
        );
        let (dp, fp) = sheet_pack(
            &[("ship2", "assets/s.png")],
            &[("assets/s.png", png(360, 144, [255, 0, 0]))],
        );
        let zone = [SheetPack {
            pack_id: "same.name",
            decl: &dz,
            files: &fz,
        }];
        let personal = [SheetPack {
            pack_id: "same.name",
            decl: &dp,
            files: &fp,
        }];
        let (out, _) = stock_overrides(&HashMap::new(), &zone, &personal, None);
        assert_eq!(
            rgb_at_origin(&out["ship2"]),
            [255, 0, 0],
            "the personal pack's own"
        );
        assert_eq!(rgb_at_origin(&out["bombs"]), [0, 255, 0], "the zone pack's");
    }

    /// #682: where a personal pack's entry name is a zone pack's id, an
    /// image the client refuses on one side counts as refused for that side
    /// only, and the next source in order is drawn. The personal copies
    /// refused: the zone pack's `bombs` and `ships` are drawn (and the LVZ's
    /// `ship2` gives way to `ships`). The zone pack's copies refused while
    /// the personal pack loaded the same paths: the personal pack's are
    /// drawn, and its `flag`, holding the zone pack's `wall` image, doesn't
    /// stop `wall` falling through to the next zone pack.
    #[test]
    fn a_refused_image_falls_through_by_origin_when_names_clash() {
        use oss_session::pack::MAX_IMAGES_HELD;
        use oss_session::stock_sheets::Origin;
        let blue = |w, h| Image::filled(w, h, [0, 0, 255, 255]).unwrap();
        let lvz = HashMap::from([
            ("bombs".to_string(), blue(160, 208)),
            ("wall".to_string(), blue(160, 32)),
            ("ships".to_string(), blue(360, 1152)),
            ("ship2".to_string(), blue(360, 144)),
        ]);
        let (dz, fz) = sheet_pack(
            &[
                ("bombs", "assets/b.png"),
                ("ships", "assets/s.png"),
                ("wall", "assets/w.png"),
            ],
            &[
                ("assets/b.png", png(160, 208, [0, 255, 0])),
                ("assets/s.png", png(360, 1152, [0, 255, 0])),
                ("assets/w.png", png(160, 32, [0, 255, 0])),
            ],
        );
        let (dn, fn_) = sheet_pack(
            &[("wall", "assets/w.png")],
            &[("assets/w.png", png(160, 32, [255, 255, 0]))],
        );
        let (dp, fp) = sheet_pack(
            &[
                ("bombs", "assets/b.png"),
                ("ships", "assets/s.png"),
                ("flag", "assets/w.png"),
            ],
            &[
                ("assets/b.png", png(160, 208, [255, 0, 0])),
                ("assets/s.png", png(360, 1152, [255, 0, 0])),
                ("assets/w.png", png(160, 32, [255, 0, 0])),
            ],
        );
        let zone = [
            SheetPack {
                pack_id: "same.name",
                decl: &dz,
                files: &fz,
            },
            SheetPack {
                pack_id: "zone.next",
                decl: &dn,
                files: &fn_,
            },
        ];
        let personal = [SheetPack {
            pack_id: "same.name",
            decl: &dp,
            files: &fp,
        }];
        // The packs from `same.name` of one origin start with a spent budget.
        let spent = |side: Origin| {
            move |o: Origin, id: &str| {
                if o == side && id == "same.name" {
                    MAX_IMAGES_HELD
                } else {
                    0
                }
            }
        };

        let (out, ignored) =
            stock_overrides_held(&lvz, &zone, &personal, None, spent(Origin::Personal));
        assert_eq!(rgb_at_origin(&out["bombs"]), [0, 255, 0], "the zone pack's");
        assert_eq!(rgb_at_origin(&out["ships"]), [0, 255, 0], "the zone pack's");
        assert!(
            !out.contains_key("ship2"),
            "drawn from the zone pack's ships"
        );
        assert_eq!(rgb_at_origin(&out["wall"]), [0, 255, 0], "the zone pack's");
        assert!(!out.contains_key("flag"), "the personal flag was refused");
        assert!(ignored.is_empty(), "a refused image is not a broken entry");

        let (out, ignored) =
            stock_overrides_held(&lvz, &zone, &personal, None, spent(Origin::ZonePack));
        assert_eq!(
            rgb_at_origin(&out["bombs"]),
            [255, 0, 0],
            "the personal pack's"
        );
        assert_eq!(
            rgb_at_origin(&out["ships"]),
            [255, 0, 0],
            "the personal pack's"
        );
        assert_eq!(
            rgb_at_origin(&out["flag"]),
            [255, 0, 0],
            "the personal pack's"
        );
        assert_eq!(
            rgb_at_origin(&out["wall"]),
            [255, 255, 0],
            "the next zone pack's: same.name's wall was refused"
        );
        assert!(ignored.is_empty());
    }

    #[test]
    fn a_zone_pack_beats_the_lvz_and_the_first_pack_wins() {
        let lvz = HashMap::from([
            (
                "bombs".to_string(),
                Image::filled(160, 208, [0, 0, 255, 255]).unwrap(),
            ),
            (
                "wall".to_string(),
                Image::filled(160, 32, [0, 0, 255, 255]).unwrap(),
            ),
        ]);
        let (d1, f1) = sheet_pack(
            &[("bombs", "assets/b.png")],
            &[("assets/b.png", png(160, 208, [255, 0, 0]))],
        );
        let (d2, f2) = sheet_pack(
            &[("bombs", "assets/b.png"), ("mines", "assets/m.png")],
            &[
                ("assets/b.png", png(160, 208, [0, 255, 0])),
                ("assets/m.png", png(160, 128, [0, 255, 0])),
            ],
        );
        let packs = [
            SheetPack {
                pack_id: "zone.first",
                decl: &d1,
                files: &f1,
            },
            SheetPack {
                pack_id: "zone.second",
                decl: &d2,
                files: &f2,
            },
        ];
        let (out, ignored) = stock_overrides(&lvz, &packs, &[], None);
        assert!(ignored.is_empty());
        assert!(
            red_at_origin(&out["bombs"]),
            "the first zone pack, over the LVZ"
        );
        assert_eq!(out["mines"].pixel(0, 0).unwrap()[..3], [0, 255, 0]);
        assert_eq!(
            out["wall"].pixel(0, 0).unwrap()[..3],
            [0, 0, 255],
            "the LVZ's own"
        );
    }

    #[test]
    fn broken_and_undecodable_entries_fall_through() {
        let lvz = HashMap::from([(
            "bombs".to_string(),
            Image::filled(160, 208, [0, 0, 255, 255]).unwrap(),
        )]);
        let mut bad = png(160, 208, [255, 0, 0]);
        bad.truncate(60); // the header says 160x208; the pixels are gone
        let (d1, f1) = sheet_pack(
            &[("bombs", "assets/b.png"), ("flag", "assets/f.png")],
            &[
                ("assets/b.png", bad),
                ("assets/f.png", png(16, 16, [255, 0, 0])),
            ],
        );
        let packs = [SheetPack {
            pack_id: "zone.broken",
            decl: &d1,
            files: &f1,
        }];
        let (out, ignored) = stock_overrides(&lvz, &packs, &[], None);
        assert_eq!(
            out["bombs"].pixel(0, 0).unwrap()[..3],
            [0, 0, 255],
            "the LVZ's"
        );
        assert!(!out.contains_key("flag"));
        let codes: Vec<_> = ignored
            .iter()
            .map(|i| (i.sheet.as_deref(), i.code))
            .collect();
        assert_eq!(
            codes,
            [(Some("bombs"), "sheet_size"), (Some("flag"), "sheet_size")],
            "an image whose pixels don't decode is sheet_size, like a wrong size"
        );
    }

    #[test]
    fn ships_follow_the_first_source_that_replaces_them() {
        // The LVZ replaces ship5; a zone pack replaces `ships` and ship2.
        let lvz = HashMap::from([(
            "ship5".to_string(),
            Image::filled(360, 144, [0, 0, 255, 255]).unwrap(),
        )]);
        let (d, f) = sheet_pack(
            &[("ships", "assets/all.png"), ("ship2", "assets/s2.png")],
            &[
                ("assets/all.png", png(360, 1152, [255, 0, 0])),
                ("assets/s2.png", png(360, 144, [0, 255, 0])),
            ],
        );
        let packs = [SheetPack {
            pack_id: "zone.hull",
            decl: &d,
            files: &f,
        }];
        let (out, _) = stock_overrides(&lvz, &packs, &[], None);
        assert!(red_at_origin(&out["ships"]));
        assert!(out.contains_key("ship2"));
        assert!(
            !out.contains_key("ship5"),
            "ship5 is drawn from the pack's ships"
        );
        let (art, _, _) = load_with(&bundled(), None, &out).expect("atlas");
        assert!(art.ship_sheets[1].is_some(), "ship2 from its own sheet");
        assert!(art.ship_sheets[4].is_none());
        assert!(
            art.ship_rolls.iter().all(Option::is_none),
            "replaced ships are drawn level"
        );
    }

    #[test]
    fn no_zone_packs_leaves_the_lvz_as_it_is() {
        let lvz = HashMap::from([(
            "ship3".to_string(),
            Image::filled(360, 144, [0, 0, 255, 255]).unwrap(),
        )]);
        let (out, ignored) = stock_overrides(&lvz, &[], &[], None);
        assert_eq!(out.keys().collect::<Vec<_>>(), ["ship3"]);
        assert!(ignored.is_empty());
    }
}
