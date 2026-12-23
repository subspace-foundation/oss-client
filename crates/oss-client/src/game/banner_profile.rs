//! Your own banner, kept on your machine so it goes with you to every zone
//! (spec page `banners`, "A player's own sequence in other zones").
//!
//! The banner editor saves it as an indexed PNG strip: its frames side by
//! side, 12·n × 8, each pixel the palette index itself, with index 0
//! see-through and the hold in a text chunk. Any paint program opens it.
//! Reading it back takes the indices as they are, so a frame comes back
//! exactly as drawn, even where two palette entries share a colour (a
//! picture matched by colour would turn an opaque black pixel into
//! see-through index 0). Any other picture, a PNG or BMP of 12x8 frames, is
//! matched to the nearest palette colour as [`banner::frames_from_image`]
//! does.

use std::path::Path;

use oss_session::{BANNER_BYTES, BANNER_HEIGHT, BANNER_WIDTH};

use super::banner::{self, Palette};
use super::banner_seq::{Frame, HOLD_RANGE, Sequence};

/// The text chunk's keyword for the hold, in 10 ms units.
const HOLD_KEY: &str = "hold";

/// Saves `seq` to `path` as an indexed PNG strip in `palette`'s colours,
/// making its folder if need be. It is written beside the file and moved
/// over it, so a failed save leaves the old banner as it was.
pub fn save(path: &Path, seq: &Sequence, palette: &Palette) -> Result<(), String> {
    let data = encode(seq, palette)?;
    let shown = path.display();
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("Couldn't make the folder for {shown}: {e}"))?;
    }
    let mut part = path.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    std::fs::write(&part, &data).map_err(|e| format!("Couldn't save the banner {shown}: {e}"))?;
    std::fs::rename(&part, path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("Couldn't save the banner {shown}: {e}")
    })
}

/// `seq` as the bytes of an indexed PNG strip.
pub fn encode(seq: &Sequence, palette: &Palette) -> Result<Vec<u8>, String> {
    let n = seq.frames.len();
    let w = (n * BANNER_WIDTH) as u32;
    let mut pixels = vec![0u8; n * BANNER_BYTES];
    for (f, frame) in seq.frames.iter().enumerate() {
        for (i, &index) in frame.iter().enumerate() {
            let (x, y) = (i % BANNER_WIDTH, i / BANNER_WIDTH);
            pixels[y * n * BANNER_WIDTH + f * BANNER_WIDTH + x] = index;
        }
    }
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, BANNER_HEIGHT as u32);
    enc.set_color(png::ColorType::Indexed);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_palette(palette.concat());
    enc.set_trns(vec![0u8]);
    enc.add_text_chunk(HOLD_KEY.into(), seq.hold.to_string())
        .map_err(|e| e.to_string())?;
    let mut writer = enc.write_header().map_err(|e| e.to_string())?;
    writer
        .write_image_data(&pixels)
        .map_err(|e| e.to_string())?;
    writer.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// Reads your banner from `path`: the frames, and the hold the file keeps
/// or else `hold`. An indexed PNG gives its indices exactly; any other
/// picture is matched to `palette` ([`banner::frames_from_image`]).
pub fn load(path: &Path, palette: &Palette, hold: u8) -> Result<Sequence, String> {
    let img = banner::read_file(path)?;
    let data = std::fs::read(path)
        .map_err(|e| format!("Couldn't read the banner {}: {e}", path.display()))?;
    let (frames, kept) = match decode_indexed(&data) {
        Some(found) => found,
        None => (banner::frames_from_image(&img, palette)?, None),
    };
    let hold = kept.filter(|h| HOLD_RANGE.contains(h)).unwrap_or(hold);
    Sequence::new(hold, frames).ok_or_else(|| {
        format!(
            "The banner {} isn't 1 to 16 frames with a hold of 10 to 255",
            path.display()
        )
    })
}

/// An 8-bit indexed PNG strip's frames, as indices, and the hold in its text
/// chunk if it has one; `None` for any other picture.
pub fn decode_indexed(data: &[u8]) -> Option<(Vec<Frame>, Option<u8>)> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(data));
    decoder.set_transformations(png::Transformations::IDENTITY);
    decoder.set_limits(png::Limits {
        bytes: banner::MAX_FILE_BYTES as usize * 4,
    });
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    if info.color_type != png::ColorType::Indexed || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let (w, h) = (info.width, info.height);
    let n = banner::frame_count(w, h)?;
    let hold = info
        .uncompressed_latin1_text
        .iter()
        .find(|t| t.keyword == HOLD_KEY)
        .and_then(|t| t.text.trim().parse::<u8>().ok());
    let mut buf = vec![0u8; reader.output_buffer_size()?];
    let out = reader.next_frame(&mut buf).ok()?;
    let line = out.line_size;
    let mut frames = vec![[0u8; BANNER_BYTES]; n];
    for (f, frame) in frames.iter_mut().enumerate() {
        for (i, px) in frame.iter_mut().enumerate() {
            let (x, y) = (i % BANNER_WIDTH, i / BANNER_WIDTH);
            *px = *buf.get(y * line + f * BANNER_WIDTH + x)?;
        }
    }
    Some((frames, hold))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An invented palette in which index 9 is black, as index 0 is.
    fn palette() -> Palette {
        let mut p = [[0u8; 3]; 256];
        for (i, c) in p.iter_mut().enumerate().skip(1) {
            *c = [i as u8, (i * 3 % 256) as u8, 200];
        }
        p[9] = [0, 0, 0];
        p
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("oss-banner-profile-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    /// Saved and read back, a sequence is the same frames and hold, a black
    /// pixel included, and the folder is made for it.
    #[test]
    fn a_saved_banner_comes_back_exactly() {
        let dir = scratch("round");
        let path = dir.join("profile").join("banner.png");
        let mut a = [0u8; BANNER_BYTES];
        a[1] = 9;
        a[95] = 200;
        let mut b = [7u8; BANNER_BYTES];
        b[0] = 0;
        let seq = Sequence::new(42, vec![a, b, a]).unwrap();
        save(&path, &seq, &palette()).unwrap();
        let back = load(&path, &palette(), 30).unwrap();
        assert_eq!(back, seq);
        assert_eq!(back.frames[0][1], 9, "black stays opaque");
        assert!(!dir.join("profile").join("banner.png.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The saved file is a picture any reader takes: 12·n × 8, index 0
    /// see-through, the rest the palette's colours.
    #[test]
    fn the_saved_file_is_a_plain_picture() {
        let mut f = [0u8; BANNER_BYTES];
        f[13] = 5;
        let seq = Sequence::new(30, vec![f, f]).unwrap();
        let data = encode(&seq, &palette()).unwrap();
        let img = oss_assets::decode_image(&data).unwrap();
        assert_eq!((img.width, img.height), (24, 8));
        assert_eq!(img.pixel(0, 0).unwrap()[3], 0, "see-through");
        let [r, g, b] = palette()[5];
        assert_eq!(img.pixel(1, 1).unwrap(), [r, g, b, 255]);
        assert_eq!(img.pixel(13, 1).unwrap(), [r, g, b, 255], "second frame");
    }

    /// A picture that isn't indexed is matched by colour, and takes the
    /// hold it is given; a hold out of range in the file is not used.
    #[test]
    fn other_pictures_are_matched_by_colour() {
        let dir = scratch("rgba");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("mine.png");
        let [r, g, b] = palette()[77];
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 12, 8);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[r, g, b, 255].repeat(96)).unwrap();
        w.finish().unwrap();
        std::fs::write(&path, &out).unwrap();
        let seq = load(&path, &palette(), 55).unwrap();
        assert_eq!(seq.hold, 55);
        assert_eq!(seq.frames, vec![[77u8; BANNER_BYTES]]);

        let indexed = dir.join("odd-hold.png");
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 12, 8);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(palette().concat());
        enc.add_text_chunk(HOLD_KEY.into(), "2".into()).unwrap();
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[3u8; 96]).unwrap();
        w.finish().unwrap();
        std::fs::write(&indexed, &out).unwrap();
        assert_eq!(load(&indexed, &palette(), 44).unwrap().hold, 44);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file that isn't a picture is refused with a reason.
    #[test]
    fn a_wrong_file_is_refused() {
        let dir = scratch("wrong");
        std::fs::create_dir_all(&dir).unwrap();
        let text = dir.join("notes.png");
        std::fs::write(&text, b"not a picture").unwrap();
        assert!(load(&text, &palette(), 30).is_err());
        assert!(decode_indexed(b"not a picture").is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
