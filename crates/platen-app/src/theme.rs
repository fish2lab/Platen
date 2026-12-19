//! Platen chrome tokens.
//!
//! The shell stays out of the photograph's way: warm near-black surfaces,
//! hairline separators, a single sand accent, and paper as the only bright
//! element on screen. Product UI code reads these tokens instead of raw hex.

pub const SHELL: u32 = 0x121211;
pub const CANVAS: u32 = 0x0A0A09;
/// Canvas while files are dragged over it.
pub const CANVAS_DROP: u32 = 0x15140F;
pub const RAISED: u32 = 0x1A1917;
pub const RAISED_STRONG: u32 = 0x24221E;
pub const ROW_HOVER: u32 = 0x171614;
pub const TILE: u32 = 0x171614;
pub const LINE: u32 = 0x23221F;
pub const LINE_SOFT: u32 = 0x1C1B18;
pub const LINE_STRONG: u32 = 0x36332D;
pub const INK: u32 = 0xEDE9E0;
pub const INK_SOFT: u32 = 0xC7C1B4;
pub const MUTED: u32 = 0x928C80;
pub const FAINT: u32 = 0x666158;
pub const ACCENT: u32 = 0xD8C5A3;
pub const PAPER: u32 = 0xF2EDE3;
pub const PAPER_HOVER: u32 = 0xFBF7EF;
pub const PAPER_INK: u32 = 0x181714;
pub const PAPER_INK_SOFT: u32 = 0x79736A;
pub const PAPER_LINE: u32 = 0xDDD5C7;
pub const SWITCH_OFF: u32 = 0x3B3730;
pub const DANGER: u32 = 0xD98D7D;

pub const UI_FONT: &str = "Avenir Next";
pub const SERIF_FONT: &str = "Iowan Old Style";

/// Convert an RGB triple from a mat palette into a 24-bit hex token.
pub fn hex(rgb: [u8; 3]) -> u32 {
    ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | (rgb[2] as u32)
}

/// Small uppercase editorial label: thin-spaced capitals, since GPUI text has
/// no tracking token.
pub fn tracked(text: &str) -> String {
    let mut out = String::new();
    for ch in text.chars() {
        if ch == ' ' {
            out.push_str("  ");
        } else {
            out.push(ch);
            out.push('\u{2009}');
        }
    }
    while out.ends_with('\u{2009}') {
        out.pop();
    }
    out
}
