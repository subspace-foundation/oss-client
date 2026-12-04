//! What lighting needs from the game's art: which atlas sheets give light,
//! and the emissive masks and look a lighting pack brings (spec page
//! `lighting`). The light model and its passes are in [`crate::gfx::lighting`];
//! the look file and the `[lighting]` table are read by
//! [`oss_session::lighting`].

use std::collections::HashMap;

use oss_assets::Image;

use super::art::Art;
use crate::gfx::lighting::{Kind, Look, Sheet};
use crate::gfx::{AtlasBuilder, Region, Renderer, TextureId};

/// The sides tried for the emissive atlas, smallest first. Each mask is the size
/// of its sheet; WebGL2 guarantees 2048.
const EMISSIVE_ATLAS: [u32; 2] = [1024, 2048];

/// Every sheet in the atlas by name, with the light its sprites give.
pub fn sheets(art: &Art) -> Vec<(String, Region, Option<Kind>)> {
    let named: [(&str, Region, Option<Kind>); 34] = [
        // Tiles first: most of a frame's quads are tiles, and the lookup stops at
        // the first sheet that holds the quad.
        ("tiles", art.tiles, None),
        ("ships", art.ships, Some(Kind::Ships)),
        ("bullets", art.bullets, Some(Kind::Bullets)),
        ("bombs", art.bombs, Some(Kind::Bombs)),
        ("mines", art.mines, Some(Kind::Mines)),
        ("shrapnel", art.shrapnel, Some(Kind::Shrapnel)),
        ("explode0", art.explode0, Some(Kind::Explode0)),
        ("explode1", art.explode1, Some(Kind::Explode1)),
        ("explode2", art.explode2, Some(Kind::Explode2)),
        ("empburst", art.empburst, Some(Kind::Empburst)),
        ("warp", art.warp, Some(Kind::Warp)),
        ("exhaust", art.exhaust, Some(Kind::Exhaust)),
        ("rocket", art.rocket, Some(Kind::Rocket)),
        ("warppnt", art.warppnt, Some(Kind::Warppnt)),
        ("repel", art.repel, Some(Kind::Repel)),
        ("powerb", art.powerb, Some(Kind::Powerb)),
        ("wall", art.wall, None),
        ("over1", art.over1, None),
        ("over2", art.over2, None),
        ("over3", art.over3, None),
        ("over4", art.over4, None),
        ("over5", art.over5, None),
        ("goal", art.goal, None),
        ("flag", art.flag, None),
        ("prizes", art.prizes, None),
        ("shield", art.shield, None),
        ("super", art.superpower, None),
        // HUD sheets: listed so a mask is never matched to them, and they never
        // give light (the HUD is drawn after the world anyway).
        ("colors", art.colors, None),
        ("hlthbar", art.hlthbar, None),
        ("gradient", art.gradient, None),
        ("engyfont", art.engyfont, None),
        ("tallfont", art.tallfont, None),
        ("icons", art.icons, None),
        ("icondoor", art.icondoor, None),
    ];
    let mut out: Vec<(String, Region, Option<Kind>)> = named
        .into_iter()
        .map(|(n, r, k)| (n.to_string(), r, k))
        .collect();
    // A zone's own ship sheets, and packs' ship sheets, light like ships; no
    // pack can give them a mask (they aren't on the page's list).
    for (k, sheet) in art.ship_sheets.iter().enumerate() {
        if let Some((r, _, _)) = sheet {
            out.push((format!("ship{}", k + 1), *r, Some(Kind::Ships)));
        }
    }
    let mut packed: Vec<_> = art.pack_ships.iter().collect();
    packed.sort_by_key(|(k, _)| **k);
    for ((pack_idx, id), (r, _, _)) in packed {
        out.push((format!("pack{pack_idx}:{id}"), *r, Some(Kind::Ships)));
    }
    out.retain(|(_, r, _)| r.w > 0 && r.h > 0);
    out
}

/// A freshly built atlas: its texture, what is where in it, and its pixels.
pub struct Atlas<'a> {
    pub texture: TextureId,
    pub art: &'a Art,
    /// Side, in pixels.
    pub size: u32,
    /// RGBA, `size` on a side.
    pub pixels: &'a [u8],
}

/// The sheet sizes a lighting pack's masks are checked against, by name.
pub fn sheet_sizes(art: &Art) -> HashMap<String, (u32, u32)> {
    sheets(art)
        .into_iter()
        .map(|(n, r, _)| (n, (r.w, r.h)))
        .collect()
}

/// Tells the renderer's lighting about a freshly built atlas: its sheets, the
/// lighting pack's emissive masks by sheet name (already checked against the
/// sheets' sizes), and the pack's look.
pub fn apply(r: &mut Renderer, atlas: Atlas<'_>, masks: &HashMap<String, Image>, look: Look) {
    let named = sheets(atlas.art);
    let masks: Vec<Option<Image>> = named
        .iter()
        .map(|(name, region, _)| {
            let img = masks.get(name)?;
            ((img.width, img.height) == (region.w, region.h)).then(|| img.clone())
        })
        .collect();
    let (emissive, placed) = pack(&masks);
    let sheets = named
        .into_iter()
        .zip(placed)
        .map(|((_, region, kind), emissive)| Sheet {
            region,
            kind,
            emissive,
        })
        .collect();
    r.set_light_sheets(atlas.texture, atlas.size, atlas.pixels, sheets, emissive);
    r.lighting().set_look(look);
}

/// Packs the masks into one atlas: its side and pixels, and where each mask went.
/// No masks, or masks that do not fit, give no atlas.
/// The emissive atlas (side and pixels), if any, and where each mask went in it.
type Packed = (Option<(u32, Vec<u8>)>, Vec<Option<Region>>);

fn pack(masks: &[Option<Image>]) -> Packed {
    let none = || vec![None; masks.len()];
    if masks.iter().all(Option::is_none) {
        return (None, none());
    }
    for side in EMISSIVE_ATLAS {
        let mut atlas = AtlasBuilder::new(side);
        let placed: Option<Vec<Option<Region>>> = masks
            .iter()
            .map(|m| match m {
                Some(img) => atlas.add(img).map(Some),
                None => Some(None),
            })
            .collect();
        if let Some(placed) = placed {
            return (Some((side, atlas.into_pixels())), placed);
        }
    }
    log::warn!("emissive masks don't fit in one atlas; drawn without them");
    (None, none())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_light_kind_has_its_sheet() {
        let art = Art {
            tiles: Region {
                x: 0,
                y: 0,
                w: 16,
                h: 16,
            },
            ..Art::default()
        };
        // Empty sheets are left out, so a missing optional sheet costs nothing.
        assert_eq!(sheets(&art).len(), 1);
        let names: Vec<String> = sheets(&Art {
            ships: Region {
                x: 0,
                y: 0,
                w: 1,
                h: 1,
            },
            ..art
        })
        .into_iter()
        .map(|(n, _, _)| n)
        .collect();
        assert_eq!(names, ["tiles", "ships"]);
        for kind in Kind::ALL {
            assert!(
                [
                    "bullets", "shrapnel", "bombs", "mines", "explode0", "explode1", "explode2",
                    "empburst", "warp", "exhaust", "rocket", "ships", "warppnt", "repel", "powerb"
                ]
                .contains(&kind.name()),
                "{kind:?}"
            );
        }
    }

    #[test]
    fn masks_are_packed_and_missing_ones_stay_missing() {
        let img = Image::filled(4, 2, [255, 0, 0, 255]).unwrap();
        let (atlas, placed) = pack(&[None, Some(img), None]);
        let (side, px) = atlas.expect("one mask makes an atlas");
        assert_eq!(side, 1024);
        assert_eq!(px.len(), (side * side * 4) as usize);
        assert_eq!(placed[0], None);
        assert_eq!(
            placed[1],
            Some(Region {
                x: 0,
                y: 0,
                w: 4,
                h: 2
            })
        );
        assert_eq!(pack(&[None, None]).0, None);
    }
}
