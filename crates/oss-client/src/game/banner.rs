//! Player banners: the 12×8 pictures the stat box draws after names.
//!
//! A banner is one index a pixel into the game's 256-colour palette, the
//! colour table Continuum's own graphics share (the bundled `tiles.bm2`
//! carries it), row by row from the top left. The session keeps the banners
//! the zone sends ([`oss_session::Session::banner`]); this module turns the
//! player's own picture into one and a banner into coloured runs to draw.

use oss_assets::Image;
use oss_session::{BANNER_BYTES, BANNER_HEIGHT, BANNER_WIDTH};

/// The game's colours, as RGB, by palette index.
pub type Palette = [[u8; 3]; 256];

/// Colour `index` as the renderer takes it.
pub fn colour(palette: &Palette, index: u8) -> [f32; 4] {
    let [r, g, b] = palette[index as usize];
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
}

/// A banner as runs of one colour along each row: (x, y, length, index),
/// so a row of one colour is one rectangle rather than twelve.
pub fn runs(pixels: &[u8; BANNER_BYTES]) -> Vec<(usize, usize, usize, u8)> {
    let mut out = Vec::new();
    for (y, row) in pixels.as_chunks::<BANNER_WIDTH>().0.iter().enumerate() {
        let mut x = 0;
        while x < BANNER_WIDTH {
            let index = row[x];
            let len = row[x..].iter().take_while(|&&i| i == index).count();
            out.push((x, y, len, index));
            x += len;
        }
    }
    out
}

/// The player's picture as a banner: it must be exactly 12×8, and each
/// pixel becomes the nearest palette colour (a see-through pixel, index 0).
pub fn from_image(img: &Image, palette: &Palette) -> Result<[u8; BANNER_BYTES], String> {
    if (img.width as usize, img.height as usize) != (BANNER_WIDTH, BANNER_HEIGHT) {
        return Err(format!(
            "a banner is {BANNER_WIDTH}x{BANNER_HEIGHT} pixels; this picture is {}x{}",
            img.width, img.height
        ));
    }
    let mut out = [0u8; BANNER_BYTES];
    for (i, px) in out.iter_mut().enumerate() {
        let [r, g, b, a] = img
            .pixel((i % BANNER_WIDTH) as u32, (i / BANNER_WIDTH) as u32)
            .unwrap_or([0; 4]);
        *px = if a < 128 {
            0
        } else {
            nearest(palette, [r, g, b])
        };
    }
    Ok(out)
}

/// The palette index closest to `rgb`, the lowest on a tie.
fn nearest(palette: &Palette, rgb: [u8; 3]) -> u8 {
    let distance = |c: &[u8; 3]| -> u32 {
        c.iter()
            .zip(rgb)
            .map(|(&a, b)| (a as i32 - b as i32).pow(2) as u32)
            .sum()
    };
    (0..=255u8)
        .min_by_key(|&i| distance(&palette[i as usize]))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn palette() -> Palette {
        let mut p = [[0u8; 3]; 256];
        for (i, c) in p.iter_mut().enumerate() {
            *c = [i as u8, (255 - i) as u8, (i * 7 % 256) as u8];
        }
        p
    }

    fn picture(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Image {
        let mut img = Image::filled(w, h, [0; 4]).unwrap();
        for y in 0..h {
            for x in 0..w {
                let at = ((y * w + x) * 4) as usize;
                img.rgba[at..at + 4].copy_from_slice(&f(x, y));
            }
        }
        img
    }

    /// The palette's own colours come back as their own indices; a
    /// see-through pixel is index 0; anything not 12x8 is refused.
    #[test]
    fn a_picture_becomes_palette_indices() {
        let p = palette();
        let img = picture(12, 8, |x, y| {
            let [r, g, b] = p[(y * 12 + x + 10) as usize];
            [r, g, b, if (x, y) == (0, 0) { 0 } else { 255 }]
        });
        let banner = from_image(&img, &p).unwrap();
        assert_eq!(banner[0], 0, "see-through");
        for (i, &px) in banner.iter().enumerate().skip(1) {
            assert_eq!(px as usize, i + 10, "pixel {i}");
        }
        assert!(from_image(&picture(16, 16, |_, _| [0; 4]), &p).is_err());
    }

    /// The bundled classic graphics carry the game's 256 colours, so a
    /// fresh checkout draws banners.
    #[test]
    fn the_bundled_tiles_give_the_palette() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/classic");
        let dirs = oss_assets::AssetDirs::from_roots(vec![root]);
        let data = dirs.graphic_bytes("tiles").expect("bundled tiles.bm2");
        let palette = oss_assets::bmp_palette(&data).expect("8-bit");
        assert_eq!(palette[0], [0, 0, 0]);
        let distinct: std::collections::HashSet<_> = palette.iter().collect();
        assert!(distinct.len() > 200, "{} colours", distinct.len());
    }

    /// Runs cover every pixel once, each row on its own.
    #[test]
    fn runs_cover_each_row() {
        let mut pixels = [3u8; BANNER_BYTES];
        pixels[5] = 9;
        let runs = runs(&pixels);
        assert_eq!(runs[..3], [(0, 0, 5, 3), (5, 0, 1, 9), (6, 0, 6, 3)]);
        assert_eq!(runs.len(), 3 + (BANNER_HEIGHT - 1));
        let covered: usize = runs.iter().map(|r| r.2).sum();
        assert_eq!(covered, BANNER_BYTES);
    }
}
