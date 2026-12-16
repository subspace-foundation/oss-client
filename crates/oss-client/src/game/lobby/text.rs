//! Text on the front-end screens, in the typefaces the project ships for them:
//! Archivo (a variable face, set to the weight and width each style asks for)
//! and Michroma. Every in-game screen keeps Continuum's own font; these are for
//! the lobby only.
//!
//! The printable ASCII range of every style is rasterised once, at the size the
//! window shows it, into one texture of white glyphs with their coverage as
//! alpha, and drawn as quads tinted to the colour asked for. A window that
//! changes size gets a new texture; nothing is scaled, so the letters stay sharp
//! with the renderer's nearest-pixel sampling.

use std::collections::HashMap;

use ab_glyph::{Font, FontRef, PxScale, ScaleFont, VariableFont, point};

use crate::gfx::{Region, Renderer, TextureId};

/// Archivo, by the Archivo Project Authors, under the SIL Open Font License 1.1
/// (`fonts/archivo/OFL.txt`).
const ARCHIVO: &[u8] = include_bytes!("../../../fonts/archivo/Archivo-Variable.ttf");

/// The characters each style carries: printable ASCII and the few others the
/// lobby writes. Anything else is drawn as `?`.
const EXTRA: &[char] = &[
    '\u{b7}', '\u{2026}', '\u{2022}', '\u{2013}', '\u{2191}', '\u{2193}',
];

/// A way text is set. Sizes are in pixels of the 1280 x 720 layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Style {
    /// The screen's title.
    Title,
    /// A zone's name on its cover, in capitals.
    Cover,
    /// A section heading.
    Heading,
    /// The zone in the play bar.
    Zone,
    /// Ordinary text.
    Body,
    /// Ordinary text, a little heavier.
    Strong,
    /// A zone's description on its cover.
    Tag,
    /// Labels, notes and figures.
    Small,
    /// Key caps and other tiny labels.
    Tiny,
    /// The Fly button.
    Fly,
    /// The arena's name over the connecting screen's warp, in spaced capitals.
    Arena,
    /// The connecting screen's small spaced capitals: "ENTERING" and the
    /// ship's preparations.
    Spaced,
}

impl Style {
    pub const ALL: [Style; 12] = [
        Style::Title,
        Style::Cover,
        Style::Heading,
        Style::Zone,
        Style::Body,
        Style::Strong,
        Style::Tag,
        Style::Small,
        Style::Tiny,
        Style::Fly,
        Style::Arena,
        Style::Spaced,
    ];

    /// Size in layout pixels, Archivo's weight and width (`None` for Michroma),
    /// and the extra space between letters as a fraction of the size.
    fn spec(self) -> (f32, Option<(f32, f32)>, f32) {
        match self {
            Style::Title => (34.0, Some((800.0, 78.0)), 0.0),
            Style::Cover => (28.0, Some((900.0, 66.0)), 0.0),
            Style::Heading => (20.0, Some((800.0, 84.0)), 0.0),
            Style::Zone => (19.0, Some((800.0, 80.0)), 0.0),
            Style::Body => (14.5, Some((400.0, 100.0)), 0.0),
            Style::Strong => (14.5, Some((600.0, 100.0)), 0.0),
            Style::Tag => (13.0, Some((600.0, 90.0)), 0.0),
            Style::Small => (12.5, Some((450.0, 100.0)), 0.0),
            Style::Tiny => (11.0, Some((700.0, 100.0)), 0.0),
            Style::Fly => (19.0, None, 0.14),
            Style::Arena => (40.0, Some((800.0, 100.0)), 0.1),
            Style::Spaced => (12.0, Some((600.0, 100.0)), 0.22),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct Glyph {
    /// Where it is in the texture; empty for a space.
    region: Region,
    /// From the pen and the top of the line to the glyph's top-left.
    dx: f32,
    dy: f32,
    advance: f32,
}

struct Set {
    glyphs: HashMap<char, Glyph>,
    /// Pairs that sit closer (or further) than their advances say.
    kerning: HashMap<(char, char), f32>,
    line: f32,
    spacing: f32,
}

/// The front end's text, rasterised for one window scale.
pub struct Text {
    texture: TextureId,
    sets: HashMap<Style, Set>,
}

/// A face set to a style's weight and width.
fn face(style: Style) -> FontRef<'static> {
    let (_, axes, _) = style.spec();
    match axes {
        Some((weight, width)) => {
            let mut f = FontRef::try_from_slice(ARCHIVO).expect("the built-in typeface parses");
            f.set_variation(b"wght", weight);
            f.set_variation(b"wdth", width);
            f
        }
        None => FontRef::try_from_slice(super::super::wordmark::MICHROMA)
            .expect("the built-in typeface parses"),
    }
}

/// Every character a style carries.
fn charset() -> impl Iterator<Item = char> {
    (' '..='~').chain(EXTRA.iter().copied())
}

/// One glyph's coverage, waiting to be packed.
struct Bitmap {
    c: char,
    dx: f32,
    dy: f32,
    advance: f32,
    w: u32,
    h: u32,
    coverage: Vec<u8>,
}

/// One style's glyphs, waiting to be packed.
struct Raster {
    style: Style,
    line: f32,
    spacing: f32,
    glyphs: Vec<Bitmap>,
    kerning: HashMap<(char, char), f32>,
}

fn rasterise(style: Style, scale: f32) -> Raster {
    let (size, _, spacing) = style.spec();
    let px = (size * scale).max(4.0);
    let font = face(style);
    let scaled = font.as_scaled(PxScale::from(px));
    let ascent = scaled.ascent();
    let mut glyphs = Vec::new();
    let mut kerning = HashMap::new();
    let chars: Vec<char> = charset().collect();
    for &c in &chars {
        let id = font.glyph_id(c);
        let advance = scaled.h_advance(id);
        let g = id.with_scale_and_position(PxScale::from(px), point(0.0, ascent));
        match font.outline_glyph(g) {
            Some(o) => {
                let b = o.px_bounds();
                let (w, h) = (b.width().ceil() as u32, b.height().ceil() as u32);
                let mut cov = vec![0u8; (w * h) as usize];
                o.draw(|x, y, v| {
                    if x < w && y < h {
                        cov[(y * w + x) as usize] = (v.clamp(0.0, 1.0) * 255.0) as u8;
                    }
                });
                glyphs.push(Bitmap {
                    c,
                    dx: b.min.x,
                    dy: b.min.y,
                    advance,
                    w,
                    h,
                    coverage: cov,
                });
            }
            None => glyphs.push(Bitmap {
                c,
                dx: 0.0,
                dy: 0.0,
                advance,
                w: 0,
                h: 0,
                coverage: Vec::new(),
            }),
        }
    }
    // Kerning between the letters that are likely to meet.
    for &a in chars.iter().filter(|c| c.is_ascii_alphanumeric()) {
        for &b in chars
            .iter()
            .filter(|c| c.is_ascii_alphanumeric() || **c == '.')
        {
            let k = scaled.kern(font.glyph_id(a), font.glyph_id(b));
            if k.abs() > 0.01 {
                kerning.insert((a, b), k);
            }
        }
    }
    Raster {
        style,
        line: (scaled.ascent() - scaled.descent()).ceil(),
        spacing: spacing * px,
        glyphs,
        kerning,
    }
}

/// Packs every style's glyphs into one texture, `width` wide.
fn pack(rasters: &[Raster], width: u32) -> (u32, Vec<u8>, HashMap<Style, Set>) {
    // Shelves, tallest glyphs first so they share rows well.
    let mut order: Vec<(usize, usize)> = rasters
        .iter()
        .enumerate()
        .flat_map(|(s, r)| (0..r.glyphs.len()).map(move |g| (s, g)))
        .collect();
    order.sort_by_key(|&(s, g)| std::cmp::Reverse(rasters[s].glyphs[g].h));
    let (mut x, mut y, mut shelf) = (0u32, 0u32, 0u32);
    let mut at: Vec<Vec<Option<(u32, u32)>>> =
        rasters.iter().map(|r| vec![None; r.glyphs.len()]).collect();
    for &(s, g) in &order {
        let (w, h) = (rasters[s].glyphs[g].w, rasters[s].glyphs[g].h);
        if w == 0 || h == 0 {
            continue;
        }
        if x + w + 1 > width {
            x = 0;
            y += shelf;
            shelf = 0;
        }
        at[s][g] = Some((x, y));
        x += w + 1;
        shelf = shelf.max(h + 1);
    }
    let height = (y + shelf).max(1).next_power_of_two();
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    let mut sets = HashMap::new();
    for (s, r) in rasters.iter().enumerate() {
        let mut glyphs = HashMap::new();
        for (g, b) in r.glyphs.iter().enumerate() {
            let (w, h) = (b.w, b.h);
            let region = match at[s][g] {
                Some((gx, gy)) => {
                    for row in 0..h {
                        for col in 0..w {
                            let i = (((gy + row) * width + gx + col) * 4) as usize;
                            rgba[i..i + 3].copy_from_slice(&[255, 255, 255]);
                            rgba[i + 3] = b.coverage[(row * w + col) as usize];
                        }
                    }
                    Region { x: gx, y: gy, w, h }
                }
                None => Region {
                    x: 0,
                    y: 0,
                    w: 0,
                    h: 0,
                },
            };
            glyphs.insert(
                b.c,
                Glyph {
                    region,
                    dx: b.dx,
                    dy: b.dy,
                    advance: b.advance,
                },
            );
        }
        sets.insert(
            r.style,
            Set {
                glyphs,
                kerning: r.kerning.clone(),
                line: r.line,
                spacing: r.spacing,
            },
        );
    }
    (height, rgba, sets)
}

/// Laid-out glyphs of one string: each glyph and where its pen stands.
fn layout<'a>(set: &'a Set, s: &str) -> impl Iterator<Item = (f32, &'a Glyph)> + 'a {
    let chars: Vec<char> = s
        .chars()
        .map(|c| if set.glyphs.contains_key(&c) { c } else { '?' })
        .collect();
    let mut pen = 0.0;
    let mut prev: Option<char> = None;
    let mut out = Vec::with_capacity(chars.len());
    for c in chars {
        if let Some(p) = prev {
            pen += set.kerning.get(&(p, c)).copied().unwrap_or(0.0);
        }
        let g = &set.glyphs[&c];
        out.push((pen, g));
        pen += g.advance + set.spacing;
        prev = Some(c);
    }
    out.into_iter()
}

impl Text {
    /// Rasterises every style at `scale` physical pixels per layout pixel.
    pub fn new(r: &mut Renderer, scale: f32) -> Self {
        let rasters: Vec<Raster> = Style::ALL.iter().map(|&s| rasterise(s, scale)).collect();
        let width = 1024u32
            .max((scale * 512.0).ceil() as u32)
            .next_power_of_two();
        let (height, rgba, sets) = pack(&rasters, width);
        let texture = r.create_texture(width, height, &rgba);
        Self { texture, sets }
    }

    /// Frees the texture.
    pub fn release(self, r: &mut Renderer) {
        r.free_texture(self.texture);
    }

    /// The height of a line of `style`, in physical pixels.
    pub fn line(&self, style: Style) -> f32 {
        self.sets[&style].line
    }

    /// How wide `s` is set in `style`, in physical pixels.
    pub fn width(&self, style: Style, s: &str) -> f32 {
        let set = &self.sets[&style];
        layout(set, s)
            .last()
            .map_or(0.0, |(pen, g)| pen + g.advance)
    }

    /// Draws `s` with the top of its line at (x, y), in physical pixels, and
    /// returns how wide it was.
    pub fn draw(
        &self,
        r: &mut Renderer,
        style: Style,
        x: f32,
        y: f32,
        colour: [f32; 4],
        s: &str,
    ) -> f32 {
        let set = &self.sets[&style];
        let (x, y) = (x.round(), y.round());
        let mut end = 0.0;
        for (pen, g) in layout(set, s) {
            if g.region.w > 0 {
                r.quad(
                    self.texture,
                    g.region,
                    (x + pen + g.dx).round(),
                    (y + g.dy).round(),
                    g.region.w as f32,
                    g.region.h as f32,
                    colour,
                );
            }
            end = pen + g.advance;
        }
        end
    }

    /// Draws `s` ending at `right`.
    pub fn draw_right(
        &self,
        r: &mut Renderer,
        style: Style,
        right: f32,
        y: f32,
        colour: [f32; 4],
        s: &str,
    ) {
        let w = self.width(style, s);
        self.draw(r, style, right - w, y, colour, s);
    }

    /// `s` cut to fit `max` physical pixels, with an ellipsis if it was cut.
    pub fn fit(&self, style: Style, s: &str, max: f32) -> String {
        if self.width(style, s) <= max {
            return s.to_string();
        }
        let mut out: String = s.to_string();
        while !out.is_empty() {
            out.pop();
            let trimmed = format!("{}\u{2026}", out.trim_end());
            if self.width(style, &trimmed) <= max {
                return trimmed;
            }
        }
        String::new()
    }

    /// `s` broken into lines no wider than `max`, at most `lines` of them (the
    /// last cut with an ellipsis if there is more).
    pub fn wrap(&self, style: Style, s: &str, max: f32, lines: usize) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut current = String::new();
        for word in s.split_whitespace() {
            let candidate = if current.is_empty() {
                word.to_string()
            } else {
                format!("{current} {word}")
            };
            if self.width(style, &candidate) <= max || current.is_empty() {
                current = candidate;
            } else {
                out.push(std::mem::take(&mut current));
                current = word.to_string();
            }
        }
        if !current.is_empty() {
            out.push(current);
        }
        if out.len() > lines {
            let rest = out[lines - 1..].join(" ");
            out.truncate(lines - 1);
            out.push(self.fit(style, &format!("{rest} \u{2026}"), max));
        }
        out.into_iter().map(|l| self.fit(style, &l, max)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sets(scale: f32) -> HashMap<Style, Set> {
        let rasters: Vec<Raster> = Style::ALL.iter().map(|&s| rasterise(s, scale)).collect();
        pack(&rasters, 1024).2
    }

    #[test]
    fn every_style_carries_every_character_and_letters_have_ink() {
        let s = sets(1.0);
        for style in Style::ALL {
            let set = &s[&style];
            for c in charset() {
                assert!(set.glyphs.contains_key(&c), "{style:?} {c:?}");
            }
            assert!(set.glyphs[&'A'].region.w > 0, "{style:?} A has ink");
            assert_eq!(set.glyphs[&' '].region.w, 0, "a space has none");
            assert!(set.glyphs[&' '].advance > 0.0);
        }
    }

    #[test]
    fn the_pilot_panels_kept_line_fits_the_panel() {
        let s = sets(1.0);
        for (kept, remember) in [(true, true), (true, false), (false, true), (false, false)] {
            let line = super::super::kept_line(kept, remember);
            let w = layout(&s[&Style::Small], line)
                .last()
                .map_or(0.0, |(p, g)| p + g.advance);
            // The panel's inside: 304 wide, less 18 either side.
            assert!(w <= 268.0, "{line:?} is {w} wide");
        }
    }

    #[test]
    fn heavier_wider_and_bigger_styles_set_wider() {
        let s = sets(1.0);
        let w = |style: Style, t: &str| {
            layout(&s[&style], t)
                .last()
                .map_or(0.0, |(p, g)| p + g.advance)
        };
        assert!(w(Style::Strong, "Halcyon Drift") > w(Style::Body, "Halcyon Drift"));
        assert!(w(Style::Title, "Zones") > w(Style::Heading, "Zones"));
        // Twice the scale, about twice the width.
        let s2 = sets(2.0);
        let w2 = layout(&s2[&Style::Body], "Open Field")
            .last()
            .map_or(0.0, |(p, g)| p + g.advance);
        let w1 = w(Style::Body, "Open Field");
        assert!((w2 / w1 - 2.0).abs() < 0.1, "{w1} {w2}");
    }

    #[test]
    fn the_glyphs_in_the_texture_do_not_overlap() {
        let rasters: Vec<Raster> = Style::ALL.iter().map(|&s| rasterise(s, 1.5)).collect();
        let (height, rgba, sets) = pack(&rasters, 1024);
        assert_eq!(rgba.len(), (1024 * height * 4) as usize);
        let regions: Vec<Region> = sets
            .values()
            .flat_map(|s| s.glyphs.values().map(|g| g.region))
            .filter(|r| r.w > 0)
            .collect();
        for (i, a) in regions.iter().enumerate() {
            assert!(a.x + a.w <= 1024 && a.y + a.h <= height);
            for b in &regions[i + 1..] {
                let overlap =
                    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                assert!(!overlap, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn an_unknown_character_is_drawn_as_a_question_mark() {
        let s = sets(1.0);
        let set = &s[&Style::Body];
        let odd: Vec<f32> = layout(set, "\u{4e2d}").map(|(_, g)| g.advance).collect();
        assert_eq!(odd, vec![set.glyphs[&'?'].advance]);
    }
}
