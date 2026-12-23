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
pub fn runs(pixels: &[u8; BANNER_BYTES]) -> impl Iterator<Item = (usize, usize, usize, u8)> + '_ {
    pixels
        .as_chunks::<BANNER_WIDTH>()
        .0
        .iter()
        .enumerate()
        .flat_map(|(y, row)| {
            let mut x = 0;
            std::iter::from_fn(move || {
                let index = *row.get(x)?;
                let len = row[x..].iter().take_while(|&&i| i == index).count();
                let run = (x, y, len, index);
                x += len;
                Some(run)
            })
        })
}

/// The most bytes a banner file may have. A 12x8 PNG or BMP is a few
/// hundred; this leaves room for a paint program's extras.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;

/// How a banner file is named to the player: its name alone, since a whole
/// path can run past the end of a line on screen.
pub fn shown_name(path: &std::path::Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Reads a banner file, at most [`MAX_FILE_BYTES`] of it, and checks it is
/// a PNG or BMP of 12x8 from its header before decoding it, or a strip of
/// up to 16 such frames side by side for an animated banner.
pub fn read_file(path: &std::path::Path) -> Result<Image, String> {
    use std::io::Read;
    let shown = shown_name(path);
    let file =
        std::fs::File::open(path).map_err(|e| format!("Couldn't read the banner {shown}: {e}"))?;
    let mut data = Vec::new();
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("Couldn't read the banner {shown}: {e}"))?;
    if data.len() as u64 > MAX_FILE_BYTES {
        return Err(format!(
            "The banner {shown} is over {} KiB; a 12x8 picture is far smaller",
            MAX_FILE_BYTES / 1024
        ));
    }
    let (w, h) = header_size(&data)
        .ok_or_else(|| format!("The banner {shown} isn't a PNG or BMP picture"))?;
    if frame_count(w, h).is_none() {
        return Err(format!(
            "a banner is {BANNER_WIDTH}x{BANNER_HEIGHT} pixels, or up to 16 of them side by side; this picture is {w}x{h}"
        ));
    }
    oss_assets::decode_image(&data).map_err(|e| format!("The banner {shown} isn't a picture: {e}"))
}

/// A PNG's or BMP's width and height from its header, without decoding it;
/// `None` for anything else.
fn header_size(data: &[u8]) -> Option<(u32, u32)> {
    let be = |at: usize| Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?));
    let le = |at: usize| Some(i32::from_le_bytes(data.get(at..at + 4)?.try_into().ok()?));
    if data.starts_with(b"\x89PNG\r\n\x1a\n") && data.get(12..16)? == b"IHDR" {
        Some((be(16)?, be(20)?))
    } else if data.starts_with(b"BM") {
        Some((le(18)?.unsigned_abs(), le(22)?.unsigned_abs()))
    } else {
        None
    }
}

/// How many frames a `w`×`h` picture holds: 1 to [`banner_seq::MAX_FRAMES`]
/// 12×8 frames side by side, or `None`.
///
/// [`banner_seq::MAX_FRAMES`]: super::banner_seq::MAX_FRAMES
pub fn frame_count(w: u32, h: u32) -> Option<usize> {
    let (w, h) = (w as usize, h as usize);
    let n = w / BANNER_WIDTH;
    (h == BANNER_HEIGHT
        && w % BANNER_WIDTH == 0
        && (1..=super::banner_seq::MAX_FRAMES).contains(&n))
    .then_some(n)
}

/// The player's picture as banner frames: a 12×8 picture is one frame, a
/// strip of them side by side is one frame each, left to right. Each pixel
/// becomes the nearest palette colour (a see-through pixel, index 0).
pub fn frames_from_image(
    img: &Image,
    palette: &Palette,
) -> Result<Vec<[u8; BANNER_BYTES]>, String> {
    let n = frame_count(img.width, img.height).ok_or_else(|| {
        format!(
            "a banner is {BANNER_WIDTH}x{BANNER_HEIGHT} pixels, or up to 16 of them side by side; this picture is {}x{}",
            img.width, img.height
        )
    })?;
    Ok((0..n)
        .map(|f| {
            let mut out = [0u8; BANNER_BYTES];
            for (i, px) in out.iter_mut().enumerate() {
                let x = (f * BANNER_WIDTH + i % BANNER_WIDTH) as u32;
                let [r, g, b, a] = img.pixel(x, (i / BANNER_WIDTH) as u32).unwrap_or([0; 4]);
                *px = if a < 128 {
                    0
                } else {
                    nearest(palette, [r, g, b])
                };
            }
            out
        })
        .collect())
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
        let banner = frames_from_image(&img, &p).unwrap()[0];
        assert_eq!(banner[0], 0, "see-through");
        for (i, &px) in banner.iter().enumerate().skip(1) {
            assert_eq!(px as usize, i + 10, "pixel {i}");
        }
        assert!(frames_from_image(&picture(16, 16, |_, _| [0; 4]), &p).is_err());
        assert!(
            frames_from_image(&picture(204, 8, |_, _| [0; 4]), &p).is_err(),
            "17 frames"
        );
        let strip = picture(36, 8, |x, _| [(x / 12) as u8 * 100, 0, 0, 255]);
        let frames = frames_from_image(&strip, &p).unwrap();
        assert_eq!(frames.len(), 3);
        assert_eq!(frames[1][0], nearest(&p, [100, 0, 0]));
        assert_eq!(frames[2][95], nearest(&p, [200, 0, 0]));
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

    /// Sizes come from the header alone; only PNG and BMP have one.
    #[test]
    fn a_header_gives_the_size() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend_from_slice(&12u32.to_be_bytes());
        png.extend_from_slice(&8u32.to_be_bytes());
        assert_eq!(header_size(&png), Some((12, 8)));
        let mut bmp = b"BM".to_vec();
        bmp.extend_from_slice(&[0; 16]);
        bmp.extend_from_slice(&12i32.to_le_bytes());
        bmp.extend_from_slice(&(-8i32).to_le_bytes());
        assert_eq!(header_size(&bmp), Some((12, 8)), "top-down");
        assert_eq!(header_size(b"GIF89a\x0c\0\x08\0"), None);
        assert_eq!(header_size(b"BM"), None);
    }

    /// Runs cover every pixel once, each row on its own.
    #[test]
    fn runs_cover_each_row() {
        let mut pixels = [3u8; BANNER_BYTES];
        pixels[5] = 9;
        let runs: Vec<_> = runs(&pixels).collect();
        assert_eq!(runs[..3], [(0, 0, 5, 3), (5, 0, 1, 9), (6, 0, 6, 3)]);
        assert_eq!(runs.len(), 3 + (BANNER_HEIGHT - 1));
        let covered: usize = runs.iter().map(|r| r.2).sum();
        assert_eq!(covered, BANNER_BYTES);
    }
}
