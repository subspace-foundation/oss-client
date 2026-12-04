//! Lighting packs (spec page `lighting`): what a pack's `[lighting]` table
//! asks for, and the look file that sets a zone's lighting. The light model
//! and its passes are the client's (`oss-client`, `gfx::lighting`); this is
//! the part a pack tool or a test can check without a GPU.

use std::collections::BTreeMap;

use crate::pack::{Pack, is_pack_path, png_size};

/// The longest look file read, in bytes. A longer one is ignored whole.
pub const MAX_LOOK_BYTES: usize = 16 * 1024;

/// The kinds of thing that give light, named after the sheet they are drawn from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bullets,
    Shrapnel,
    Bombs,
    Mines,
    /// A bullet's hit.
    Explode0,
    /// A ship blowing up.
    Explode1,
    /// A bomb's blast.
    Explode2,
    Empburst,
    Warp,
    Exhaust,
    Rocket,
    Ships,
    /// Your portal.
    Warppnt,
    Repel,
    /// The powerball.
    Powerb,
}

/// How one [`Kind`] lights: its reach in game pixels and its strength, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KindLight {
    pub radius: f32,
    pub strength: f32,
}

impl Kind {
    pub const ALL: [Kind; 15] = [
        Kind::Bullets,
        Kind::Shrapnel,
        Kind::Bombs,
        Kind::Mines,
        Kind::Explode0,
        Kind::Explode1,
        Kind::Explode2,
        Kind::Empburst,
        Kind::Warp,
        Kind::Exhaust,
        Kind::Rocket,
        Kind::Ships,
        Kind::Warppnt,
        Kind::Repel,
        Kind::Powerb,
    ];

    /// The sheet's name, which is also the kind's name in a look file.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Bullets => "bullets",
            Kind::Shrapnel => "shrapnel",
            Kind::Bombs => "bombs",
            Kind::Mines => "mines",
            Kind::Explode0 => "explode0",
            Kind::Explode1 => "explode1",
            Kind::Explode2 => "explode2",
            Kind::Empburst => "empburst",
            Kind::Warp => "warp",
            Kind::Exhaust => "exhaust",
            Kind::Rocket => "rocket",
            Kind::Ships => "ships",
            Kind::Warppnt => "warppnt",
            Kind::Repel => "repel",
            Kind::Powerb => "powerb",
        }
    }

    pub fn from_name(name: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.name() == name)
    }

    /// The client's own look for this kind. Ships only glow faintly: the light is
    /// there to say "something is here", not to light the map round every ship.
    pub fn default_light(self) -> KindLight {
        let (radius, strength) = match self {
            Kind::Bullets => (26.0, 0.45),
            Kind::Shrapnel => (16.0, 0.3),
            Kind::Bombs => (68.0, 0.85),
            Kind::Mines => (50.0, 0.55),
            Kind::Explode0 => (40.0, 0.7),
            Kind::Explode1 => (112.0, 1.0),
            Kind::Explode2 => (98.0, 1.0),
            Kind::Empburst => (98.0, 0.8),
            Kind::Warp => (76.0, 0.8),
            Kind::Exhaust => (20.0, 0.22),
            Kind::Rocket => (30.0, 0.4),
            Kind::Ships => (30.0, 0.12),
            Kind::Warppnt => (20.0, 0.35),
            Kind::Repel => (62.0, 0.6),
            Kind::Powerb => (20.0, 0.35),
        };
        KindLight { radius, strength }
    }

    /// The kind's place in [`Kind::ALL`], and in [`Look::kinds`].
    pub fn index(self) -> usize {
        Kind::ALL.iter().position(|k| *k == self).unwrap_or(0)
    }
}

/// What a lighting pack's look file asks for. `None` everywhere is a zone that says
/// nothing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Look {
    pub intensity: Option<u32>,
    pub bloom: Option<u32>,
    pub background: Option<u32>,
    /// Per kind, by [`Kind::ALL`] order.
    pub kinds: [KindLook; 15],
    /// The numbers (from 1) of the lines skipped: no `=`, an unknown key or
    /// kind, or a bad value.
    pub skipped: Vec<usize>,
    /// Per kind, whether a kept line named it (`mines.color = sprite` names
    /// `mines` and changes nothing).
    pub named: [bool; 15],
}

/// A zone's changes to one kind's light.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct KindLook {
    /// Game pixels, 0 to [`MAX_RADIUS`].
    pub radius: Option<f32>,
    /// 0 to 1.
    pub strength: Option<f32>,
    /// A fixed colour instead of the sprite's own.
    pub color: Option<[f32; 3]>,
}

/// The longest reach a zone may give a light, in game pixels.
pub const MAX_RADIUS: f32 = 256.0;

impl Look {
    /// Whether a kept line of the file named `kind`.
    pub fn named(&self, kind: Kind) -> bool {
        self.named[kind.index()]
    }

    /// Reads a look file (spec page `lighting`, op `parse_look`). Lines are `key = value`; `;` and `#` start comments;
    /// a `[section]` line is allowed and ignored. Unknown keys and bad values are
    /// skipped and reported, never fatal: the file comes from a zone.
    ///
    /// - `intensity`, `bloom`, `background`: percent, 0 to 100.
    /// - `<kind>.radius`: game pixels, 0 to 256.
    /// - `<kind>.strength`: percent, 0 to 100.
    /// - `<kind>.color`: `RRGGBB` hex, or `sprite` for the sprite's own colour.
    ///
    /// `<kind>` is a sheet name from [`Kind::name`].
    pub fn parse(text: &str) -> (Look, Vec<String>) {
        let mut look = Look::default();
        let mut warnings = Vec::new();
        if text.len() > MAX_LOOK_BYTES {
            warnings.push(format!("over {MAX_LOOK_BYTES} bytes; ignored"));
            return (look, warnings);
        }
        for (n, raw) in text.lines().enumerate() {
            let line = raw.split([';', '#']).next().unwrap_or_default().trim();
            if line.is_empty() || line.starts_with('[') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                look.skipped.push(n + 1);
                warnings.push(format!("line {}: expected `key = value`", n + 1));
                continue;
            };
            let (key, value) = (key.trim().to_ascii_lowercase(), value.trim());
            let percent = || {
                value
                    .trim_end_matches('%')
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|v| *v <= 100)
            };
            let mut named = None;
            let ok = match key.split_once('.') {
                None => {
                    let slot = match key.as_str() {
                        "intensity" => &mut look.intensity,
                        "bloom" => &mut look.bloom,
                        "background" => &mut look.background,
                        _ => {
                            look.skipped.push(n + 1);
                            warnings.push(format!("line {}: unknown key `{key}`", n + 1));
                            continue;
                        }
                    };
                    percent().map(|v| *slot = Some(v)).is_some()
                }
                Some((kind, prop)) => {
                    let Some(kind) = Kind::from_name(kind) else {
                        look.skipped.push(n + 1);
                        warnings.push(format!("line {}: unknown kind `{kind}`", n + 1));
                        continue;
                    };
                    named = Some(kind.index());
                    let k = &mut look.kinds[kind.index()];
                    match prop {
                        "radius" => value
                            .parse::<f32>()
                            .ok()
                            .filter(|r| r.is_finite() && (0.0..=MAX_RADIUS).contains(r))
                            .map(|r| k.radius = Some(r))
                            .is_some(),
                        "strength" => percent()
                            .map(|v| k.strength = Some(v as f32 / 100.0))
                            .is_some(),
                        "color" | "colour" if value.eq_ignore_ascii_case("sprite") => {
                            k.color = None;
                            true
                        }
                        "color" | "colour" => hex_color(value).map(|c| k.color = Some(c)).is_some(),
                        _ => {
                            look.skipped.push(n + 1);
                            warnings.push(format!("line {}: unknown property `{prop}`", n + 1));
                            continue;
                        }
                    }
                }
            };
            if ok {
                if let Some(i) = named {
                    look.named[i] = true;
                }
            } else {
                look.skipped.push(n + 1);
                warnings.push(format!("line {}: bad value `{value}` for `{key}`", n + 1));
            }
        }
        (look, warnings)
    }

    /// One kind's light under this look: the client's own where the look says nothing.
    pub fn light(&self, kind: Kind) -> KindLight {
        let d = kind.default_light();
        let k = &self.kinds[kind.index()];
        KindLight {
            radius: k.radius.unwrap_or(d.radius),
            strength: k.strength.unwrap_or(d.strength),
        }
    }
}

fn hex_color(v: &str) -> Option<[f32; 3]> {
    let v = v.trim_start_matches('#');
    if v.len() != 6 || !v.is_ascii() {
        return None;
    }
    let n = u32::from_str_radix(v, 16).ok()?;
    Some([
        (n >> 16 & 0xff) as f32 / 255.0,
        (n >> 8 & 0xff) as f32 / 255.0,
        (n & 0xff) as f32 / 255.0,
    ])
}

// ---- the `[lighting]` table ----

/// The sheets a pack may give an emissive mask (the page's "Sheets"): the
/// world's surfaces and the light kinds' own sheets. Never a HUD sheet.
pub const MASK_SHEETS: [&str; 25] = [
    "tiles", "wall", "over1", "over2", "over3", "over4", "over5", "goal", "flag", "prizes",
    "ships", "bullets", "shrapnel", "bombs", "mines", "explode0", "explode1", "explode2",
    "empburst", "warp", "exhaust", "rocket", "warppnt", "repel", "powerb",
];

/// A pack's `[lighting]` table as written. A field of the wrong type is
/// `None` (for `look`) or left out (for an `emissive` entry), which the page
/// treats as a broken entry: ignored, never fatal.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LightingDecl {
    pub look: Option<String>,
    /// Sheet name to pack path, in the order written.
    pub emissive: Vec<(String, String)>,
}

impl LightingDecl {
    /// Reads the `[lighting]` table of a manifest, if there is one.
    pub fn from_manifest(doc: &toml_edit::Table) -> Option<LightingDecl> {
        let t = doc.get("lighting")?;
        let t = t.as_table_like()?;
        let look = t.get("look").and_then(|i| i.as_str()).map(str::to_string);
        let emissive = t
            .get("emissive")
            .and_then(|i| i.as_table_like())
            .map(|m| {
                m.iter()
                    .filter_map(|(k, v)| v.as_str().map(|p| (k.to_string(), p.to_string())))
                    .collect()
            })
            .unwrap_or_default();
        Some(LightingDecl { look, emissive })
    }
}

/// What a pack's `[lighting]` table gives the client (the page's
/// `load_lighting`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LightingUse {
    /// Whether the pack turns lighting on.
    pub on: bool,
    /// The look file's path, if it keeps the rules.
    pub look: Option<String>,
    /// Sheet name to the mask's path, for the masks that keep the rules.
    pub emissive: BTreeMap<String, String>,
}

/// A file a pack holds, as `load_lighting` sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackFile {
    /// A PNG, with its width and height.
    Png(u32, u32),
    Other,
}

/// The page's `load_lighting`. `file` says what the pack holds at a path,
/// and `sheet` the size of a sheet the client draws, by name.
pub fn load_lighting(
    decl: Option<&LightingDecl>,
    file: impl Fn(&str) -> Option<PackFile>,
    sheet: impl Fn(&str) -> Option<(u32, u32)>,
) -> LightingUse {
    let Some(decl) = decl else {
        return LightingUse::default();
    };
    let under_assets =
        |p: &str, ext: &str| is_pack_path(p) && p.starts_with("assets/") && p.ends_with(ext);
    let look = decl
        .look
        .as_deref()
        .filter(|p| under_assets(p, ".txt") && file(p).is_some())
        .map(str::to_string);
    let emissive = decl
        .emissive
        .iter()
        .filter(|(name, path)| {
            MASK_SHEETS.contains(&name.as_str())
                && under_assets(path, ".png")
                && matches!(
                    (file(path), sheet(name)),
                    (Some(PackFile::Png(w, h)), Some(size)) if (w, h) == size
                )
        })
        .map(|(n, p)| (n.clone(), p.clone()))
        .collect();
    LightingUse {
        on: true,
        look,
        emissive,
    }
}

impl Pack {
    /// What this pack's `[lighting]` table gives, against the sheets the
    /// client draws (`sheet`, by name).
    pub fn lighting(&self, sheet: impl Fn(&str) -> Option<(u32, u32)>) -> LightingUse {
        load_lighting(
            self.manifest.lighting.as_ref(),
            |p| {
                self.files.get(p).map(|d| match png_size(d) {
                    Some((w, h)) if p.ends_with(".png") => PackFile::Png(w, h),
                    _ => PackFile::Other,
                })
            },
            sheet,
        )
    }
}
