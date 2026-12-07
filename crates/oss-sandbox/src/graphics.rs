//! What an API 2 pack adds to a drawing call (`lua-client-api` "Graphics
//! (API 2)"): its own colours, opacity, a glow, rotation and scale, sprite
//! frames, grid fonts, motion the client runs, and particle bursts.

use crate::{Color, Layer};

/// The script API whose graphics this module adds.
pub const API_GRAPHICS: u8 = 2;
/// Most shapes one hook call may give a `key`.
pub const MAX_KEYS: usize = 256;
/// Longest `key`, in bytes.
pub const MAX_KEY_BYTES: usize = 64;
/// Largest `scale`.
pub const MAX_SCALE: f64 = 16.0;
/// Bursts a pack may start in a second of host time.
pub const BURSTS_PER_SECOND: u32 = 8;
/// Most particles in one burst.
pub const MAX_BURST: u32 = 64;
/// Most particles a pack has alive; a burst past it removes the oldest.
pub const MAX_PARTICLES: usize = 512;
/// The area a pack may draw in a frame, in screens.
pub const AREA_SCREENS: f64 = 4.0;
/// Columns and rows of a grid font.
pub const FONT_GRID: (u32, u32) = (16, 6);

/// A colour in red, green, blue and alpha, 0 to 255.
pub type Rgba = [u8; 4];

/// A colour as a pack gave it: a name, drawn in the player's palette, or a
/// hex colour, drawn as given.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    /// One of the game's text colours.
    Name(Color),
    /// `"#rrggbb"` or `"#rrggbbaa"`.
    Hex(Rgba),
}

impl Paint {
    /// A colour option's text: a name, or hex digits after `#`.
    pub fn parse(s: &str) -> Option<Paint> {
        if let Some(c) = Color::NAMES.iter().find(|(n, _)| *n == s) {
            return Some(Paint::Name(c.1));
        }
        parse_hex(s).map(Paint::Hex)
    }

    /// The colour as the spec's vectors write it: a name, or lower case
    /// `#rrggbbaa`.
    pub fn text(self) -> String {
        match self {
            Paint::Name(c) => c.name().to_string(),
            Paint::Hex(c) => hex_text(c),
        }
    }
}

/// `"#rrggbb"` or `"#rrggbbaa"`, either case, as RGBA.
pub fn parse_hex(s: &str) -> Option<Rgba> {
    let h = s.strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    let a = if h.len() == 8 { byte(6)? } else { 255 };
    Some([byte(0)?, byte(2)?, byte(4)?, a])
}

/// A colour as lower case `#rrggbbaa`.
pub fn hex_text(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}{:02x}", c[0], c[1], c[2], c[3])
}

/// How a shape is put onto what is beneath it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Blend {
    /// Over it, by its opacity.
    #[default]
    Normal,
    /// Added to it: a glow.
    Add,
}

impl Blend {
    /// The blend's name in the API.
    pub fn name(self) -> &'static str {
        match self {
            Blend::Normal => "normal",
            Blend::Add => "add",
        }
    }
}

/// Values an element is drawn at; in `from`, the ones a new element starts
/// at.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub alpha: Option<f64>,
    pub scale: Option<f64>,
    pub rotate: Option<f64>,
}

/// `pulse`: the element swings between its own alpha or scale and these.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pulse {
    /// Cycles a second.
    pub rate: f64,
    pub alpha: Option<f64>,
    pub scale: Option<f64>,
}

/// The API 2 options of one drawing call, each `None` when not given. Only
/// the options that apply to the call's function are read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    /// A hex `color` (`text`, `rect`, `line`). A colour name stays in the
    /// draw's own `color`.
    pub color: Option<Rgba>,
    pub alpha: Option<f64>,
    pub blend: Option<Blend>,
    /// Radians, clockwise.
    pub rotate: Option<f64>,
    pub scale: Option<f64>,
    /// The point `rotate` and `scale` keep still, as fractions of the box.
    pub pivot: Option<(f64, f64)>,
    /// `image`: multiplied into its pixels.
    pub tint: Option<Rgba>,
    /// `image`: the part of it drawn, `x, y, w, h` in its pixels.
    pub src: Option<[f64; 4]>,
    /// `text`: a grid font, by pack path.
    pub font: Option<String>,
    pub font_advance: Option<f64>,
    /// `line`: its width.
    pub width: Option<f64>,
    pub key: Option<String>,
    pub ease: Option<f64>,
    pub from: Option<Motion>,
    pub spin: Option<f64>,
    pub pulse: Option<Pulse>,
    /// World and under layers: the shape's place is relative to this
    /// player's ship as the client draws it ("Following a ship").
    pub follow: Option<u16>,
}

/// Which options a drawing function takes besides `alpha`, `blend` and the
/// motion options, which all take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Takes {
    /// A hex `color`.
    pub color: bool,
    /// `rotate`, `scale` and `pivot`.
    pub transform: bool,
    /// `tint` and `src`.
    pub image: bool,
    /// `font` and `font_advance`.
    pub font: bool,
    /// `width`.
    pub width: bool,
}

impl Takes {
    /// The options `function` takes.
    pub fn of(function: &str) -> Takes {
        let none = Takes {
            color: false,
            transform: false,
            image: false,
            font: false,
            width: false,
        };
        match function {
            "panel" => Takes {
                transform: true,
                ..none
            },
            "text" => Takes {
                color: true,
                transform: true,
                font: true,
                ..none
            },
            "image" => Takes {
                transform: true,
                image: true,
                ..none
            },
            "rect" => Takes {
                color: true,
                transform: true,
                ..none
            },
            "line" => Takes {
                color: true,
                width: true,
                ..none
            },
            _ => none,
        }
    }
}

/// A grid font's cell, from its image's size: the image divided into
/// [`FONT_GRID`], rounded down.
pub fn font_cell(image: (u32, u32)) -> (u32, u32) {
    (image.0 / FONT_GRID.0, image.1 / FONT_GRID.1)
}

/// The cell a character is drawn from in a grid font: characters 32 to 126
/// are their own, anything else is `?`.
pub fn font_glyph(c: char) -> u32 {
    let n = c as u32;
    if (32..127).contains(&n) {
        n - 32
    } else {
        '?' as u32 - 32
    }
}

/// `oss.burst`: particles the client moves and draws on its own.
#[derive(Clone, Debug, PartialEq)]
pub struct Burst {
    pub layer: Layer,
    pub x: f64,
    pub y: f64,
    /// A pack image, or `None` for a 4 by 4 square.
    pub image: Option<String>,
    pub count: u32,
    /// Units a second, `(min, max)`.
    pub speed: (f64, f64),
    /// Radians, `(min, max)`.
    pub angle: (f64, f64),
    /// Seconds, `(min, max)`.
    pub life: (f64, f64),
    /// `(start, end)` over a particle's life.
    pub scale: (f64, f64),
    pub alpha: (f64, f64),
    pub color: Paint,
    pub blend: Blend,
    pub drag: f64,
    pub gravity: f64,
}

impl Burst {
    /// A burst at (`x`, `y`) with every other member at its default.
    pub fn at(layer: Layer, x: f64, y: f64) -> Burst {
        Burst {
            layer,
            x,
            y,
            image: None,
            count: 16,
            speed: (50.0, 150.0),
            angle: (0.0, std::f64::consts::TAU),
            life: (0.5, 1.0),
            scale: (1.0, 1.0),
            alpha: (1.0, 0.0),
            color: Paint::Name(Color::White),
            blend: Blend::Normal,
            drag: 0.0,
            gravity: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colours_parse_and_print() {
        assert_eq!(parse_hex("#FFaa00"), Some([255, 170, 0, 255]));
        assert_eq!(parse_hex("#12345678"), Some([0x12, 0x34, 0x56, 0x78]));
        for bad in ["#12345", "ff0000", "#gg0000", "#1234567", "", "#"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
        assert_eq!(hex_text([255, 170, 0, 255]), "#ffaa00ff");
        assert_eq!(Paint::parse("red"), Some(Paint::Name(Color::Red)));
        assert_eq!(Paint::parse("orange"), None);
    }

    #[test]
    fn grid_font_cells() {
        assert_eq!(font_cell((192, 96)), (12, 16));
        assert_eq!(font_cell((100, 50)), (6, 8));
        assert_eq!(font_glyph(' '), 0);
        assert_eq!(font_glyph('A'), 33);
        assert_eq!(font_glyph('~'), 94);
        assert_eq!(font_glyph('é'), 31);
        assert_eq!(font_glyph('\u{7f}'), 31);
    }
}
