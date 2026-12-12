//! Banner packs (spec page `banners`, "Banner packs"): the `[[banner]]`
//! tables of a cosmetic pack, each a strip of 12×8 frames in an indexed PNG.
//!
//! Readers use the PNG's pixel indices only, never its colour table: the
//! frames are drawn in the game's own palette, as classic banners are.

use std::collections::BTreeMap;
use std::io::Read;

use crate::{BANNER_BYTES, BANNER_HEIGHT, BANNER_WIDTH};

/// The most frames a banner has.
pub const MAX_FRAMES: usize = 16;

/// The most banners a pack holds; any after these are not used.
pub const MAX_BANNERS: usize = 256;

/// A `[[banner]]` table as written. A bad one doesn't make the pack
/// invalid; [`banners`] skips it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerDecl {
    pub id: Option<i64>,
    pub key: Option<String>,
    pub name: Option<String>,
    pub frames: Option<String>,
    pub hold: Option<i64>,
}

/// A usable banner: its key, name, hold and frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackBanner {
    pub key: String,
    pub name: String,
    /// 10–255, in 10 ms units.
    pub hold: u8,
    /// 1–16 frames of 96 palette indices.
    pub frames: Vec<[u8; BANNER_BYTES]>,
}

/// The `[[banner]]` tables of a manifest, as written.
pub fn decls(doc: &toml_edit::Table) -> Vec<BannerDecl> {
    let Some(tables) = doc.get("banner").and_then(|i| i.as_array_of_tables()) else {
        return Vec::new();
    };
    let int = |t: &toml_edit::Table, f: &str| t.get(f).and_then(|i| i.as_integer());
    let text =
        |t: &toml_edit::Table, f: &str| t.get(f).and_then(|i| i.as_str()).map(str::to_string);
    tables
        .iter()
        .map(|t| BannerDecl {
            id: int(t, "id"),
            key: text(t, "key"),
            name: text(t, "name"),
            frames: text(t, "frames"),
            hold: int(t, "hold"),
        })
        .collect()
}

fn key_ok(k: &str) -> bool {
    (1..=32).contains(&k.len())
        && k.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

/// A pack's usable banners by id. Only a cosmetic pack's banners are used.
/// A banner whose fields break a rule, whose id or key an earlier banner
/// took, or whose PNG isn't an 8-bit indexed strip of 1–16 frames, is
/// skipped. `file` gives a pack file's bytes by path.
pub fn banners<'a>(
    cosmetic: bool,
    decls: &[BannerDecl],
    file: impl Fn(&str) -> Option<&'a [u8]>,
) -> BTreeMap<u16, PackBanner> {
    let mut out = BTreeMap::new();
    if !cosmetic {
        return out;
    }
    let mut keys = std::collections::BTreeSet::new();
    let mut ids = std::collections::BTreeSet::new();
    for d in decls.iter().take(MAX_BANNERS) {
        let Some(id) = d.id.and_then(|i| u16::try_from(i).ok()).filter(|&i| i != 0) else {
            continue;
        };
        let Some(key) = d.key.as_deref().filter(|k| key_ok(k)) else {
            continue;
        };
        let Some(name) = d
            .name
            .as_deref()
            .filter(|n| (1..=32).contains(&n.chars().count()))
        else {
            continue;
        };
        let Some(hold) = d
            .hold
            .and_then(|h| u8::try_from(h).ok())
            .filter(|&h| h >= 10)
        else {
            continue;
        };
        let Some(path) = d.frames.as_deref().filter(|p| {
            p.starts_with("assets/") && p.ends_with(".png") && crate::pack::is_pack_path(p)
        }) else {
            continue;
        };
        if !ids.insert(id) || !keys.insert(key.to_string()) {
            continue;
        }
        let Some(frames) = file(path).and_then(|data| strip_frames(data).ok()) else {
            continue;
        };
        out.insert(
            id,
            PackBanner {
                key: key.to_string(),
                name: name.to_string(),
                hold,
                frames,
            },
        );
    }
    out
}

/// The frames of a banner strip: an 8-bit indexed PNG, 8 pixels tall and 12
/// × 1–16 wide, frames left to right.
pub fn strip_frames(png: &[u8]) -> Result<Vec<[u8; BANNER_BYTES]>, &'static str> {
    let (w, h, px) = read_indexed_png(png)?;
    let count = w / BANNER_WIDTH;
    if h != BANNER_HEIGHT || w % BANNER_WIDTH != 0 || !(1..=MAX_FRAMES).contains(&count) {
        return Err("not a strip of 1 to 16 12x8 frames");
    }
    Ok((0..count)
        .map(|f| {
            let mut frame = [0u8; BANNER_BYTES];
            for y in 0..BANNER_HEIGHT {
                let row = y * w + f * BANNER_WIDTH;
                frame[y * BANNER_WIDTH..(y + 1) * BANNER_WIDTH]
                    .copy_from_slice(&px[row..row + BANNER_WIDTH]);
            }
            frame
        })
        .collect())
}

/// The widest and tallest PNG [`read_indexed_png`] reads: a strip of 16
/// frames is 192 × 8.
const MAX_SIDE: usize = 1024;

/// Width, height and pixel indices of an 8-bit, non-interlaced indexed PNG.
/// The colour table is not read. The image data is inflated to at most the
/// image's own size, so a small file can't expand into memory.
pub fn read_indexed_png(data: &[u8]) -> Result<(usize, usize, Vec<u8>), &'static str> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    let mut rest = data.strip_prefix(SIG).ok_or("not a PNG")?;
    let mut header = None;
    let mut idat = Vec::new();
    loop {
        if rest.len() < 12 {
            return Err("truncated");
        }
        let len = u32::from_be_bytes(rest[0..4].try_into().unwrap()) as usize;
        let kind = &rest[4..8];
        // A chunk length near u32::MAX would overflow a 32-bit usize.
        let body_end = len.checked_add(8).ok_or("truncated")?;
        let chunk_end = len.checked_add(12).ok_or("truncated")?;
        let body = rest.get(8..body_end).ok_or("truncated")?;
        rest = rest.get(chunk_end..).ok_or("truncated")?;
        match kind {
            b"IHDR" => {
                if body.len() != 13 {
                    return Err("bad header");
                }
                let w = u32::from_be_bytes(body[0..4].try_into().unwrap()) as usize;
                let h = u32::from_be_bytes(body[4..8].try_into().unwrap()) as usize;
                if body[8] != 8 || body[9] != 3 || body[12] != 0 {
                    return Err("not an 8-bit, non-interlaced indexed PNG");
                }
                if !(1..=MAX_SIDE).contains(&w) || !(1..=MAX_SIDE).contains(&h) {
                    return Err("too large");
                }
                header = Some((w, h));
            }
            b"IDAT" => idat.extend_from_slice(body),
            b"IEND" => break,
            _ => {}
        }
    }
    let (w, h) = header.ok_or("no header")?;
    let expected = h * (w + 1);
    let mut raw = Vec::with_capacity(expected);
    let mut z = flate2::read::ZlibDecoder::new(idat.as_slice());
    z.by_ref()
        .take(expected as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|_| "bad image data")?;
    if raw.len() != expected {
        return Err("the image data doesn't match the PNG's size");
    }
    let mut out = vec![0u8; w * h];
    let mut prev = vec![0u8; w];
    for y in 0..h {
        let line = &raw[y * (w + 1)..(y + 1) * (w + 1)];
        let (filter, src) = (line[0], &line[1..]);
        let row = &mut out[y * w..(y + 1) * w];
        for x in 0..w {
            let a = if x > 0 { row[x - 1] } else { 0 };
            let b = prev[x];
            let c = if x > 0 { prev[x - 1] } else { 0 };
            let pred = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                4 => paeth(a, b, c),
                _ => return Err("bad filter"),
            };
            row[x] = src[x].wrapping_add(pred);
        }
        prev.copy_from_slice(row);
    }
    Ok((w, h, out))
}

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let p = i16::from(a) + i16::from(b) - i16::from(c);
    let (pa, pb, pc) = (
        (p - i16::from(a)).abs(),
        (p - i16::from(b)).abs(),
        (p - i16::from(c)).abs(),
    );
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn chunk(kind: &[u8], body: &[u8]) -> Vec<u8> {
        let mut c = (body.len() as u32).to_be_bytes().to_vec();
        c.extend_from_slice(kind);
        c.extend_from_slice(body);
        let mut h = crc32fast::Hasher::new();
        h.update(kind);
        h.update(body);
        c.extend_from_slice(&h.finalize().to_be_bytes());
        c
    }

    /// An indexed PNG of `px` (`w` × `h`), each row with `filter`.
    fn png(w: usize, h: usize, px: &[u8], filter: u8) -> Vec<u8> {
        let mut raw = Vec::new();
        for y in 0..h {
            raw.push(filter);
            for x in 0..w {
                let v = px[y * w + x];
                let a = if x > 0 { px[y * w + x - 1] } else { 0 };
                let b = if y > 0 { px[(y - 1) * w + x] } else { 0 };
                let pred = match filter {
                    1 => a,
                    2 => b,
                    3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                    _ => 0,
                };
                raw.push(v.wrapping_sub(pred));
            }
        }
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        z.write_all(&raw).unwrap();
        let mut ihdr = (w as u32).to_be_bytes().to_vec();
        ihdr.extend_from_slice(&(h as u32).to_be_bytes());
        ihdr.extend_from_slice(&[8, 3, 0, 0, 0]);
        let grey: Vec<u8> = (0..=255u8).flat_map(|i| [i, i, i]).collect();
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        out.extend(chunk(b"IHDR", &ihdr));
        out.extend(chunk(b"PLTE", &grey));
        out.extend(chunk(b"IDAT", &z.finish().unwrap()));
        out.extend(chunk(b"IEND", b""));
        out
    }

    fn strip(n: usize) -> Vec<u8> {
        let w = BANNER_WIDTH * n;
        let px: Vec<u8> = (0..w * BANNER_HEIGHT)
            .map(|i| ((i % w) / BANNER_WIDTH * 10 + i / w) as u8)
            .collect();
        px
    }

    #[test]
    fn a_strip_splits_into_frames_whatever_the_filter() {
        for filter in 0..=3 {
            let png = png(36, 8, &strip(3), filter);
            let frames = strip_frames(&png).unwrap();
            assert_eq!(frames.len(), 3, "filter {filter}");
            assert_eq!(frames[0][0], 0);
            assert_eq!(frames[1][0], 10);
            assert_eq!(frames[2][BANNER_BYTES - 1], 27, "frame 2, row 7");
        }
    }

    #[test]
    fn a_strip_must_be_8_tall_and_12_by_1_to_16_wide() {
        assert!(strip_frames(&png(12, 8, &[1; 96], 0)).is_ok());
        assert!(strip_frames(&png(13, 8, &[1; 104], 0)).is_err());
        assert!(strip_frames(&png(12, 9, &[1; 108], 0)).is_err());
        assert!(
            strip_frames(&png(204, 8, &[1; 204 * 8], 0)).is_err(),
            "17 frames"
        );
        assert!(strip_frames(b"GIF89a").is_err());
    }

    #[test]
    fn a_decompression_bomb_is_refused() {
        let mut ihdr = 12u32.to_be_bytes().to_vec();
        ihdr.extend_from_slice(&8u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 3, 0, 0, 0]);
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
        z.write_all(&vec![0u8; 16 << 20]).unwrap();
        let mut bomb = b"\x89PNG\r\n\x1a\n".to_vec();
        bomb.extend(chunk(b"IHDR", &ihdr));
        bomb.extend(chunk(b"IDAT", &z.finish().unwrap()));
        bomb.extend(chunk(b"IEND", b""));
        assert!(bomb.len() < 64 * 1024);
        assert_eq!(
            read_indexed_png(&bomb).unwrap_err(),
            "the image data doesn't match the PNG's size"
        );
    }

    #[test]
    fn rgb_and_truncated_pngs_are_refused() {
        let mut p = png(12, 8, &[1; 96], 0);
        p[8 + 8 + 9] = 2; // colour type RGB
        assert!(read_indexed_png(&p).is_err());
        let p = png(12, 8, &[1; 96], 0);
        for cut in 0..p.len() - 12 {
            assert!(read_indexed_png(&p[..cut]).is_err(), "cut at {cut}");
        }
    }

    /// A chunk claiming the largest length is refused as truncated, without
    /// the arithmetic overflowing where usize is 32 bits.
    #[test]
    fn a_huge_chunk_length_is_refused() {
        let p = png(12, 8, &[1; 96], 0);
        let mut bad = p[..8].to_vec();
        bad.extend(u32::MAX.to_be_bytes());
        bad.extend(b"IHDR");
        bad.extend([0; 16]);
        assert!(read_indexed_png(&bad).is_err());
    }

    fn decl(id: i64, key: &str, frames: &str, hold: i64) -> BannerDecl {
        BannerDecl {
            id: Some(id),
            key: Some(key.into()),
            name: Some("A banner".into()),
            frames: Some(frames.into()),
            hold: Some(hold),
        }
    }

    #[test]
    fn only_a_cosmetic_packs_good_banners_are_used() {
        let good = png(24, 8, &strip(2), 0);
        let files: BTreeMap<String, Vec<u8>> = [
            ("assets/b/good.png".to_string(), good),
            ("assets/b/bad.png".to_string(), b"nope".to_vec()),
        ]
        .into();
        let file = |p: &str| files.get(p).map(Vec::as_slice);
        let decls = vec![
            decl(1, "twinkle", "assets/b/good.png", 30),
            decl(1, "again", "assets/b/good.png", 30), // id taken
            decl(2, "twinkle", "assets/b/good.png", 30), // key taken
            decl(3, "Bad Key", "assets/b/good.png", 30),
            decl(4, "short", "assets/b/good.png", 9),
            decl(5, "broken", "assets/b/bad.png", 30),
            decl(6, "outside", "scripts/good.png", 30),
            decl(0, "zero", "assets/b/good.png", 30),
            decl(70000, "huge", "assets/b/good.png", 30),
            decl(7, "lantern", "assets/b/good.png", 255),
        ];
        let got = banners(true, &decls, file);
        assert_eq!(got.keys().copied().collect::<Vec<_>>(), vec![1, 7]);
        assert_eq!(got[&1].key, "twinkle");
        assert_eq!(got[&1].frames.len(), 2);
        assert_eq!(got[&7].hold, 255);
        assert!(banners(false, &decls, file).is_empty(), "not cosmetic");
    }

    #[test]
    fn manifest_tables_are_read_as_written() {
        let doc = toml_edit::Document::parse("cosmetic = true\n[[banner]]\nid = 1\nkey = \"twinkle\"\nname = \"Twinkle\"\nframes = \"assets/banners/star.png\"\nhold = 30\n[[banner]]\nid = \"x\"\n")
        .unwrap();
        let d = decls(doc.as_table());
        assert_eq!(d.len(), 2);
        assert_eq!(
            d[0],
            decl_named(1, "twinkle", "Twinkle", "assets/banners/star.png", 30)
        );
        assert_eq!(d[1].id, None);
    }

    fn decl_named(id: i64, key: &str, name: &str, frames: &str, hold: i64) -> BannerDecl {
        BannerDecl {
            name: Some(name.into()),
            ..decl(id, key, frames, hold)
        }
    }
}
