//! Your own banner, kept on your machine so it goes with you to every zone
//! (spec page `banners`, "A player's own sequence in other zones").
//!
//! The banner editor saves it as an indexed PNG strip: its frames side by
//! side, 12·n × 8, each pixel the palette index itself, with index 0
//! see-through and the hold in a text chunk. Any paint program opens it.
//! Reading back one of the editor's own files (the text chunk there, and
//! the game's palette) takes the indices as they are, so a frame comes back
//! exactly as drawn, even where two palette entries share a colour (a
//! picture matched by colour would turn an opaque black pixel into
//! see-through index 0). Any other picture, an indexed PNG from a paint
//! program among them, a PNG or BMP of 12x8 frames, is matched to the
//! nearest palette colour as [`banner::frames_from_image`] does.
//!
//! The hold is `[profile] banner_hold`'s: the one in the file is written so
//! other tools can see it, and marks the file as the editor's.

use std::path::Path;

use oss_session::{BANNER_BYTES, BANNER_HEIGHT, BANNER_WIDTH};

use super::banner::{self, Palette};
use super::banner_seq::{Frame, HOLD_RANGE, Sequence};

/// The text chunk's keyword for the hold, in 10 ms units.
const HOLD_KEY: &str = "hold";

/// Saves `seq` to `path` as an indexed PNG strip in `palette`'s colours,
/// making its folder if need be. It is written beside the file and moved
/// over it, so a failed save leaves the old banner as it was. A file there
/// that the editor didn't write ([`is_own_file`]) is left alone, and the
/// save refused.
pub fn save(path: &Path, seq: &Sequence, palette: &Palette) -> Result<(), String> {
    let data = encode(seq, palette)?;
    let shown = banner::shown_name(path);
    if path.exists() && !is_own_file(path) {
        return Err(format!(
            "Couldn't save the banner: {shown} is a picture the banner editor didn't make, \
             so it was left as it is. Move it, and save again"
        ));
    }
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

/// Reads your banner from `path`, each frame shown for `hold`. One of the
/// editor's own files in `palette` gives its indices exactly; any other
/// picture is matched to `palette` ([`banner::frames_from_image`]).
pub fn load(path: &Path, palette: &Palette, hold: u8) -> Result<Sequence, String> {
    let img = banner::read_file(path)?;
    let data = std::fs::read(path)
        .map_err(|e| format!("Couldn't read the banner {}: {e}", banner::shown_name(path)))?;
    let frames = match decode_own(&data, palette) {
        Some(frames) => frames,
        None => banner::frames_from_image(&img, palette)?,
    };
    Sequence::new(hold, frames).ok_or_else(|| {
        format!(
            "The banner {} isn't 1 to 16 frames with a hold of 10 to 255",
            banner::shown_name(path)
        )
    })
}

/// Whether the file at `path` is one the editor wrote: an 8-bit indexed
/// PNG strip with the hold's text chunk.
pub fn is_own_file(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|data| decode_indexed(&data).is_some_and(|(_, _, hold)| hold))
}

/// The frames of one of the editor's own files saved in `palette`, as
/// indices; `None` for any other picture, which is then matched by colour.
pub fn decode_own(data: &[u8], palette: &Palette) -> Option<Vec<Frame>> {
    let (frames, plte, hold) = decode_indexed(data)?;
    (hold && plte == palette.concat()).then_some(frames)
}

/// An 8-bit indexed PNG strip's frames, as indices, its palette, and whether
/// it has the hold's text chunk; `None` for any other picture.
fn decode_indexed(data: &[u8]) -> Option<(Vec<Frame>, Vec<u8>, bool)> {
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
    let hold = info.uncompressed_latin1_text.iter().any(|t| {
        t.keyword == HOLD_KEY
            && t.text
                .trim()
                .parse::<u8>()
                .is_ok_and(|h| HOLD_RANGE.contains(&h))
    });
    let plte = info.palette.as_deref()?.to_vec();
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
    Some((frames, plte, hold))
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

    /// Saved and read back, a sequence is the same frames, a black pixel
    /// included, with the hold it is read with, and the folder is made for
    /// it. A second save replaces the editor's own file.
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
        assert!(is_own_file(&path));
        let back = load(&path, &palette(), 42).unwrap();
        assert_eq!(back, seq);
        assert_eq!(back.frames[0][1], 9, "black stays opaque");
        let hold = load(&path, &palette(), 30).unwrap().hold;
        assert_eq!(hold, 30, "the setting's hold");
        assert!(!dir.join("profile").join("banner.png.part").exists());
        let seq = Sequence::new(42, vec![b]).unwrap();
        save(&path, &seq, &palette()).unwrap();
        assert_eq!(load(&path, &palette(), 42).unwrap(), seq);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A save never replaces a picture the editor didn't make.
    #[test]
    fn a_save_leaves_other_pictures_alone() {
        let dir = scratch("theirs");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("banner.png");
        let theirs = indexed_png(&palette(), None, 3);
        std::fs::write(&path, &theirs).unwrap();
        let seq = Sequence::new(30, vec![[4; BANNER_BYTES]]).unwrap();
        let e = save(&path, &seq, &palette()).unwrap_err();
        assert!(e.contains("didn't make"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), theirs, "left as it was");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What the player reads names a banner file by its name alone, not
    /// its folder, so a deep path doesn't run off the editor's lines.
    #[test]
    fn refusals_name_the_file_not_its_folder() {
        let deep = "a-folder-with-a-rather-long-name-to-run-past-the-line";
        let dir = scratch("deep").join(deep).join(deep);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("banner.png");
        std::fs::write(&path, indexed_png(&palette(), None, 3)).unwrap();
        let seq = Sequence::new(30, vec![[4; BANNER_BYTES]]).unwrap();
        let refused = save(&path, &seq, &palette()).unwrap_err();
        let missing = load(&dir.join("gone.png"), &palette(), 30).unwrap_err();
        for e in [&refused, &missing] {
            assert!(!e.contains(deep), "{e}");
        }
        assert!(refused.contains("banner.png"), "{refused}");
        assert!(missing.contains("gone.png"), "{missing}");
        let _ = std::fs::remove_dir_all(scratch("deep"));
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

    /// A 12x8 indexed PNG in `plte`, every pixel index `index`, with the
    /// hold's text chunk if `hold` is given.
    fn indexed_png(plte: &Palette, hold: Option<&str>, index: u8) -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 12, 8);
        enc.set_color(png::ColorType::Indexed);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_palette(plte.concat());
        if let Some(h) = hold {
            enc.add_text_chunk(HOLD_KEY.into(), h.into()).unwrap();
        }
        let mut w = enc.write_header().unwrap();
        w.write_image_data(&[index; 96]).unwrap();
        w.finish().unwrap();
        out
    }

    /// Pictures that aren't the editor's are matched by colour, an indexed
    /// PNG from a paint program among them: its index 3 is the game's
    /// colour 77, so it comes in as 77, not 3. So is an indexed PNG with
    /// the editor's chunk but another palette.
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

        let mut theirs = [[0u8; 3]; 256];
        theirs[3] = palette()[77];
        for (hold, name) in [(None, "paint.png"), (Some("30"), "other-palette.png")] {
            let file = dir.join(name);
            std::fs::write(&file, indexed_png(&theirs, hold, 3)).unwrap();
            assert_eq!(
                load(&file, &palette(), 44).unwrap().frames,
                vec![[77u8; BANNER_BYTES]],
                "{name}"
            );
            assert_eq!(is_own_file(&file), hold.is_some(), "{name}");
        }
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
        assert!(decode_own(b"not a picture", &palette()).is_none());
        assert!(!is_own_file(&text));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
