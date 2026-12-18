use exif::{Exif, Field, In, Tag, Value};
use serde::{Deserialize, Serialize};

use crate::jpeg::JpegInfo;

/// Structured capture metadata parsed from EXIF and Fujifilm MakerNotes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PhotoMetadata {
    pub width: u32,
    pub height: u32,
    pub orientation: u16,
    pub make: Option<String>,
    pub model: Option<String>,
    pub lens_make: Option<String>,
    pub lens_model: Option<String>,
    pub focal_length: Option<f64>,
    pub focal_length_35mm: Option<u32>,
    pub f_number: Option<f64>,
    /// Shutter speed as a clean fraction, e.g. `1/60` or `2`.
    pub exposure_time: Option<String>,
    pub exposure_seconds: Option<f64>,
    pub iso: Option<u32>,
    pub exposure_bias: Option<f64>,
    pub exposure_program: Option<String>,
    pub metering_mode: Option<String>,
    pub flash: Option<String>,
    pub white_balance: Option<String>,
    pub date_time_original: Option<String>,
    pub offset_time: Option<String>,
    pub artist: Option<String>,
    pub copyright: Option<String>,
    pub software: Option<String>,
    pub serial: Option<String>,
    pub lens_serial: Option<String>,
    pub color_space: Option<String>,
    pub film_simulation: Option<String>,
    pub grain: Option<String>,
    pub color_chrome: Option<String>,
    pub color_chrome_fx_blue: Option<String>,
}

impl PhotoMetadata {
    /// Dimensions after applying EXIF orientation.
    pub fn oriented_dimensions(&self) -> (u32, u32) {
        if matches!(self.orientation, 5..=8) {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }

    pub fn megapixels(&self) -> f64 {
        (self.width as f64 * self.height as f64) / 1_000_000.0
    }

    /// Camera line without a leading brand repetition, e.g. `FUJIFILM GFX 100S`.
    pub fn camera_line(&self) -> Option<String> {
        let make = self.make.as_deref().map(str::trim).filter(|s| !s.is_empty());
        let model = self.model.as_deref().map(str::trim).filter(|s| !s.is_empty());
        match (make, model) {
            (Some(make), Some(model)) => {
                let make_u = make.to_uppercase();
                let model_u = model.to_uppercase();
                if model_u.starts_with(&make_u) {
                    Some(pretty_camera_model(&make_u, &model_u))
                } else {
                    Some(format!("{make_u} {}", pretty_camera_model(&make_u, &model_u)))
                }
            }
            (None, Some(model)) => Some(pretty_camera_model("", &model.to_uppercase())),
            (Some(make), None) => Some(make.to_uppercase()),
            _ => None,
        }
    }

    /// Normalized lens name, e.g. `FUJINON GF 45MM F2.8 R WR`.
    pub fn lens_line(&self) -> Option<String> {
        let lens = self.lens_model.as_deref().map(str::trim).filter(|s| !s.is_empty())?;
        let mut text = lens.to_uppercase();
        if let Some(make) = self.lens_make.as_deref().or(self.make.as_deref()) {
            let prefix = format!("{} ", make.trim().to_uppercase());
            if !prefix.trim().is_empty() && text.starts_with(&prefix) {
                text = text[prefix.len()..].to_string();
            }
        }
        Some(pretty_lens_name(&text))
    }

    pub fn camera_and_lens_line(&self) -> Option<String> {
        match (self.camera_line(), self.lens_line()) {
            (Some(c), Some(l)) => Some(format!("{c}  ·  {l}")),
            (Some(c), None) => Some(c),
            (None, Some(l)) => Some(l),
            (None, None) => None,
        }
    }

    /// Technical exposure line, e.g. `45 MM  ·  ƒ/2.8  ·  1/85 S  ·  ISO 500  ·  CLASSIC CHROME`.
    pub fn exposure_line(&self) -> Option<String> {
        let mut parts: Vec<String> = Vec::new();
        if let Some(fl) = self.focal_length {
            parts.push(format!("{} MM", format_number(fl)));
        }
        if let Some(f) = self.f_number {
            parts.push(format!("ƒ/{}", format_number(f)));
        }
        if let Some(t) = self.exposure_time.as_deref() {
            let t = t.trim();
            if !t.is_empty() {
                parts.push(if t.ends_with('S') || t.ends_with('″') { t.to_string() } else { format!("{t} S") });
            }
        }
        if let Some(iso) = self.iso {
            parts.push(format!("ISO {iso}"));
        }
        if let Some(film) = self.film_simulation.as_deref() {
            let film = film.trim();
            if !film.is_empty() {
                parts.push(film.to_uppercase());
            }
        }
        if parts.is_empty() {
            None
        } else {
            Some(parts.join("  ·  "))
        }
    }

    /// A long-form date line for the colophon, e.g. `NOVEMBER 2026  ·  16:25`.
    pub fn date_line(&self) -> Option<String> {
        let (year, month, _day, hour, minute) = self.date_parts()?;
        Some(format!("{} {}  ·  {:02}:{:02}", month_name(month), year, hour, minute))
    }

    /// A compact date for single-line captions, e.g. `NOV 2026`.
    pub fn date_short(&self) -> Option<String> {
        let (year, month, _day, _hour, _minute) = self.date_parts()?;
        Some(format!("{} {}", &month_name(month)[..3], year))
    }

    /// Full date for museum labels, e.g. `1 NOVEMBER 2026  ·  16:25`.
    pub fn date_long_with_day(&self) -> Option<String> {
        let (year, month, day, hour, minute) = self.date_parts()?;
        Some(format!("{day} {} {}  ·  {:02}:{:02}", month_name(month), year, hour, minute))
    }

    pub fn date_parts(&self) -> Option<(u32, u32, u32, u32, u32)> {
        let raw = self.date_time_original.as_deref()?;
        let bytes = raw.as_bytes();
        if bytes.len() < 16 {
            return None;
        }
        let num = |a: usize, b: usize| raw.get(a..b)?.parse::<u32>().ok();
        let (y, m, d) = (num(0, 4)?, num(5, 7)?, num(8, 10)?);
        let (hh, mm) = (num(11, 13)?, num(14, 16)?);
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        Some((y, m, d, hh, mm))
    }

    pub fn aspect_label(&self) -> String {
        let (w, h) = self.oriented_dimensions();
        aspect_label(w, h)
    }
}

pub fn month_name(month: u32) -> &'static str {
    const NAMES: [&str; 12] = [
        "JANUARY", "FEBRUARY", "MARCH", "APRIL", "MAY", "JUNE", "JULY", "AUGUST", "SEPTEMBER", "OCTOBER", "NOVEMBER", "DECEMBER",
    ];
    NAMES.get(month.saturating_sub(1) as usize).copied().unwrap_or("")
}

pub fn format_number(v: f64) -> String {
    if (v - v.round()).abs() < 0.005 {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.1}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

fn pretty_camera_model(make: &str, model: &str) -> String {
    if make == "FUJIFILM"
        && let Some(rest) = model.strip_prefix("GFX")
            && rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                return format!("GFX {rest}");
            }
    model.to_string()
}

/// Normalize common lens spellings without locking the pipeline to one brand.
fn pretty_lens_name(input: &str) -> String {
    let mut out = input.to_string();
    // "GF45MM" / "GF45MMF2.8" -> "GF 45MM" / "GF 45MM F2.8"
    if let Some(pos) = out.find("GF") {
        let after = pos + 2;
        let rest = &out[after..];
        let digits = rest.chars().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 && rest[digits..].starts_with("MM") {
            let mm_end = digits + 2;
            let mut rebuilt = String::with_capacity(out.len() + 4);
            rebuilt.push_str(&out[..after]);
            rebuilt.push(' ');
            rebuilt.push_str(&rest[..mm_end]);
            let tail = &rest[mm_end..];
            if tail.starts_with('F') && tail[1..].chars().next().is_some_and(|c| c.is_ascii_digit()) {
                rebuilt.push(' ');
            }
            rebuilt.push_str(tail);
            out = rebuilt;
        }
    }
    // Collapse accidental double spaces.
    let mut cleaned = String::with_capacity(out.len());
    let mut prev_space = false;
    for ch in out.chars() {
        if ch == ' ' {
            if !prev_space {
                cleaned.push(ch);
            }
            prev_space = true;
        } else {
            cleaned.push(ch);
            prev_space = false;
        }
    }
    // Normalize generic lens strings such as "45.0 MM F/2.8" to "45 MM F2.8".
    let tokens: Vec<String> = cleaned
        .split_whitespace()
        .map(|tok| {
            let mut t = tok.to_string();
            if let Some(rest) = t.strip_prefix("F/")
                && rest.chars().next().is_some_and(|c| c.is_ascii_digit()) {
                    t = format!("F{rest}");
                }
            if let Some(head) = t.strip_suffix(".0")
                && !head.is_empty() && head.chars().all(|c| c.is_ascii_digit()) {
                    t = head.to_string();
                }
            t
        })
        .collect();
    tokens.join(" ")
}

pub fn aspect_label(w: u32, h: u32) -> String {
    if w == 0 || h == 0 {
        return String::new();
    }
    let (long, short) = if w >= h { (w, h) } else { (h, w) };
    let ratio = long as f64 / short as f64;
    const CLASSICS: &[(f64, &str)] = &[
        (1.0, "1:1"),
        (1.2, "6:5"),
        (1.25, "5:4"),
        (4.0 / 3.0, "4:3"),
        (1.5, "3:2"),
        (16.0 / 9.0, "16:9"),
        (2.0, "2:1"),
        (65.0 / 24.0, "65:24"),
        (7.0 / 3.0, "7:3"),
        (3.0, "3:1"),
    ];
    for (r, name) in CLASSICS {
        if (ratio - r).abs() < 0.012 {
            return (*name).to_string();
        }
    }
    fn gcd(a: u64, b: u64) -> u64 {
        if b == 0 { a } else { gcd(b, a % b) }
    }
    let g = gcd(long as u64, short as u64);
    let (a, b) = (long as u64 / g, short as u64 / g);
    if a <= 99 && b <= 99 {
        format!("{a}:{b}")
    } else {
        format!("{ratio:.2}:1")
    }
}

fn field(exif: &Exif, tag: Tag) -> Option<&Field> {
    exif.get_field(tag, In::PRIMARY)
}

fn field_string(f: &Field) -> Option<String> {
    let s = match &f.value {
        Value::Ascii(v) => v.first().map(|b| String::from_utf8_lossy(b).trim_matches('\0').trim().to_string())?,
        _ => f.display_value().to_string(),
    };
    if s.is_empty() { None } else { Some(s) }
}

fn ascii_exif(exif: &Exif, tag: Tag) -> Option<String> {
    field(exif, tag).and_then(field_string)
}

fn display_exif(exif: &Exif, tag: Tag) -> Option<String> {
    let f = field(exif, tag)?;
    let s = f.display_value().to_string();
    let s = s.trim().trim_matches('"').to_string();
    if s.is_empty() { None } else { Some(s) }
}

fn f64_exif(exif: &Exif, tag: Tag) -> Option<f64> {
    let f = field(exif, tag)?;
    match &f.value {
        Value::Rational(v) => v.first().and_then(|r| if r.denom != 0 { Some(r.num as f64 / r.denom as f64) } else { None }),
        Value::SRational(v) => v.first().and_then(|r| if r.denom != 0 { Some(r.num as f64 / r.denom as f64) } else { None }),
        Value::Short(v) => v.first().map(|x| *x as f64),
        Value::Long(v) => v.first().map(|x| *x as f64),
        _ => None,
    }
}

fn u32_exif(exif: &Exif, tag: Tag) -> Option<u32> {
    let f = field(exif, tag)?;
    match &f.value {
        Value::Short(v) => v.first().map(|x| *x as u32),
        Value::Long(v) => v.first().copied(),
        Value::Rational(v) => v.first().map(|r| if r.denom != 0 { (r.num as f64 / r.denom as f64).round() as u32 } else { 0 }),
        _ => None,
    }
}

fn format_exposure_time(secs: f64) -> Option<String> {
    if !(secs.is_finite() && secs > 0.0) {
        return None;
    }
    if secs >= 1.0 {
        let rounded = secs.round();
        if (secs - rounded).abs() < 0.05 {
            Some(format!("{}", rounded as u64))
        } else {
            Some(format!("{secs:.1}"))
        }
    } else {
        let denom = (1.0 / secs).round() as u64;
        if denom >= 1 { Some(format!("1/{denom}")) } else { None }
    }
}

/// Parse metadata from a JPEG file's already-parsed container info.
pub fn parse_metadata(info: &JpegInfo) -> PhotoMetadata {
    let mut meta = PhotoMetadata {
        width: info.width,
        height: info.height,
        orientation: 1,
        ..Default::default()
    };
    let Some(app1) = info.exif_app1.as_deref() else {
        return meta;
    };
    let tiff = app1.strip_prefix(crate::jpeg::EXIF_PREFIX).unwrap_or(app1);
    let Ok(exif) = exif::Reader::new().read_raw(tiff.to_vec()) else {
        return meta;
    };
    if let Some(o) = u32_exif(&exif, Tag::Orientation) {
        meta.orientation = o as u16;
    }
    meta.make = ascii_exif(&exif, Tag::Make);
    meta.model = ascii_exif(&exif, Tag::Model);
    meta.lens_make = ascii_exif(&exif, Tag::LensMake);
    meta.lens_model = ascii_exif(&exif, Tag::LensModel);
    meta.focal_length = f64_exif(&exif, Tag::FocalLength);
    meta.focal_length_35mm = u32_exif(&exif, Tag::FocalLengthIn35mmFilm);
    meta.f_number = f64_exif(&exif, Tag::FNumber);
    meta.exposure_seconds = f64_exif(&exif, Tag::ExposureTime);
    meta.exposure_time = meta.exposure_seconds.and_then(format_exposure_time);
    meta.iso = u32_exif(&exif, Tag::PhotographicSensitivity).or_else(|| u32_exif(&exif, Tag::ISOSpeed));
    meta.exposure_bias = f64_exif(&exif, Tag::ExposureBiasValue);
    meta.exposure_program = display_exif(&exif, Tag::ExposureProgram);
    meta.metering_mode = display_exif(&exif, Tag::MeteringMode);
    meta.flash = display_exif(&exif, Tag::Flash);
    meta.white_balance = display_exif(&exif, Tag::WhiteBalance);
    meta.date_time_original = ascii_exif(&exif, Tag::DateTimeOriginal).or_else(|| ascii_exif(&exif, Tag::DateTime));
    meta.offset_time = ascii_exif(&exif, Tag::OffsetTimeOriginal);
    meta.artist = ascii_exif(&exif, Tag::Artist);
    meta.copyright = ascii_exif(&exif, Tag::Copyright);
    meta.software = ascii_exif(&exif, Tag::Software);
    meta.serial = ascii_exif(&exif, Tag::BodySerialNumber);
    meta.lens_serial = ascii_exif(&exif, Tag::LensSerialNumber);
    meta.color_space = display_exif(&exif, Tag::ColorSpace);

    if let Some(look) = parse_fujifilm_look(&exif) {
        meta.film_simulation = look.film_simulation;
        meta.grain = look.grain;
        meta.color_chrome = look.color_chrome;
        meta.color_chrome_fx_blue = look.color_chrome_fx_blue;
    }
    meta
}

#[derive(Default)]
struct FujiLook {
    film_simulation: Option<String>,
    grain: Option<String>,
    color_chrome: Option<String>,
    color_chrome_fx_blue: Option<String>,
}

fn parse_fujifilm_look(exif: &Exif) -> Option<FujiLook> {
    let f = field(exif, Tag::MakerNote)?;
    let Value::Undefined(bytes, _) = &f.value else {
        return None;
    };
    if bytes.len() < 20 || &bytes[..8] != b"FUJIFILM" {
        return None;
    }
    let ifd = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    if ifd + 2 > bytes.len() {
        return None;
    }
    let count = u16::from_le_bytes(bytes[ifd..ifd + 2].try_into().ok()?) as usize;
    let mut look = FujiLook::default();
    for i in 0..count {
        let e = ifd + 2 + i * 12;
        if e + 12 > bytes.len() {
            break;
        }
        let tag = u16::from_le_bytes([bytes[e], bytes[e + 1]]);
        let typ = u16::from_le_bytes([bytes[e + 2], bytes[e + 3]]);
        let cnt = u32::from_le_bytes(bytes[e + 4..e + 8].try_into().ok()?);
        let raw = if cnt == 1 && typ == 3 {
            u16::from_le_bytes([bytes[e + 8], bytes[e + 9]]) as u32
        } else if cnt == 1 && typ == 4 {
            u32::from_le_bytes(bytes[e + 8..e + 12].try_into().ok()?)
        } else {
            continue;
        };
        match tag {
            0x1401 => look.film_simulation = film_mode_name(raw).map(str::to_string),
            0x1443 => look.grain = level_name(raw, "WEAK", "STRONG"),
            0x1444 => {
                if look.grain.is_some() && raw > 0 {
                    look.grain = Some(format!("{} · {}", look.grain.take().unwrap_or_default(), if raw == 16 { "SMALL" } else { "LARGE" }));
                }
            }
            0x1445 => look.color_chrome = level_name(raw, "WEAK", "STRONG"),
            0x1446 => look.color_chrome_fx_blue = level_name(raw, "WEAK", "STRONG"),
            _ => {}
        }
    }
    Some(look)
}

fn level_name(raw: u32, weak: &str, strong: &str) -> Option<String> {
    match raw {
        0 => None,
        32 => Some(weak.to_string()),
        64 => Some(strong.to_string()),
        other => Some(format!("LEVEL {other}")),
    }
}

fn film_mode_name(raw: u32) -> Option<&'static str> {
    Some(match raw {
        0 => "PROVIA",
        256 => "PORTRAIT",
        272 => "PORTRAIT ENHANCED",
        288 => "ASTIA",
        304 => "PORTRAIT SHARP",
        512 | 1024 => "VELVIA",
        768 => "PORTRAIT EX",
        1280 => "PRO NEG. STD",
        1281 => "PRO NEG. HI",
        1536 => "CLASSIC CHROME",
        1792 => "ETERNA",
        2048 => "CLASSIC NEGATIVE",
        2304 => "BLEACH BYPASS",
        2560 => "NOSTALGIC NEG",
        2816 => "REALA ACE",
        _ => return None,
    })
}

// ---------------------------------------------------------------------------
// In-place EXIF dimension/orientation/software patch (preserves MakerNotes and
// every other field byte-for-byte, including their offsets).
// ---------------------------------------------------------------------------

/// Patch TIFF tags in place: IFD0 ImageWidth/ImageLength, ExifIFD
/// PixelXDimension/PixelYDimension, Orientation -> 1, and Software when the
/// new string fits in the original storage. Never changes buffer length.
pub fn patch_exif_app1(app1: &[u8], new_width: u32, new_height: u32, new_software: &str) -> Vec<u8> {
    let mut out = app1.to_vec();
    let base = if out.starts_with(crate::jpeg::EXIF_PREFIX) { 6 } else { 0 };
    if out.len() < base + 8 {
        return out;
    }
    let tiff = &mut out[base..];
    let little = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return out,
    };
    if read_u16(tiff, 2, little) != Some(42) {
        return out;
    }
    let Some(ifd0) = read_u32(tiff, 4, little).map(|v| v as usize) else {
        return out;
    };
    let sw = new_software.as_bytes();
    let _ = patch_ifd(tiff, little, ifd0, new_width, new_height, Some(sw), 0);
    out
}

fn patch_ifd(
    tiff: &mut [u8],
    little: bool,
    off: usize,
    new_w: u32,
    new_h: u32,
    software: Option<&[u8]>,
    depth: u8,
) -> Option<()> {
    let n = read_u16(tiff, off, little)? as usize;
    if off + 2 + n * 12 > tiff.len() {
        return None;
    }
    let mut exif_ifd: Option<usize> = None;
    for i in 0..n {
        let e = off + 2 + i * 12;
        let tag = read_u16(tiff, e, little)?;
        let typ = read_u16(tiff, e + 2, little)?;
        let count = read_u32(tiff, e + 4, little)? as usize;
        let val_at = e + 8;
        match tag {
            0x0112 if count == 1 && typ == 3 => {
                write_u16(tiff, val_at, 1, little);
            }
            0x0100 | 0x0101 if depth <= 1 && count == 1 => {
                // Dimensions are patched only if the tag already exists.
                let v = if tag == 0x0100 { new_w } else { new_h };
                if typ == 3 && v <= u16::MAX as u32 {
                    write_u16(tiff, val_at, v as u16, little);
                } else if typ == 4 {
                    write_u32(tiff, val_at, v, little);
                }
            }
            0xa002 | 0xa003 if depth <= 1 && count == 1 => {
                let v = if tag == 0xa002 { new_w } else { new_h };
                if typ == 3 && v <= u16::MAX as u32 {
                    write_u16(tiff, val_at, v as u16, little);
                } else if typ == 4 {
                    write_u32(tiff, val_at, v, little);
                }
            }
            0x0131 if depth <= 1 => {
                if let Some(sw) = software
                    && sw.len() < count {
                        let data_at = if count <= 4 { val_at } else { read_u32(tiff, val_at, little)? as usize };
                        if data_at + count <= tiff.len() {
                            for b in &mut tiff[data_at..data_at + count] {
                                *b = 0;
                            }
                            tiff[data_at..data_at + sw.len()].copy_from_slice(sw);
                        }
                    }
            }
            0x8769 if depth == 0 && count == 1 && typ == 4 => {
                exif_ifd = read_u32(tiff, val_at, little).map(|v| v as usize);
            }
            _ => {}
        }
    }
    if let Some(sub) = exif_ifd {
        let _ = patch_ifd(tiff, little, sub, new_w, new_h, None, 1);
    }
    // Follow the next-IFD chain (IFD1 = thumbnail) to normalize its orientation.
    if depth == 0 {
        let next_at = off + 2 + n * 12;
        if let Some(next) = read_u32(tiff, next_at, little)
            && next != 0 && (next as usize) < tiff.len() {
                let _ = patch_ifd(tiff, little, next as usize, new_w, new_h, None, 2);
            }
    }
    Some(())
}

fn read_u16(d: &[u8], at: usize, le: bool) -> Option<u16> {
    let b = [*d.get(at)?, *d.get(at + 1)?];
    Some(if le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
}

fn read_u32(d: &[u8], at: usize, le: bool) -> Option<u32> {
    let b: [u8; 4] = d.get(at..at + 4)?.try_into().ok()?;
    Some(if le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
}

fn write_u16(d: &mut [u8], at: usize, v: u16, le: bool) {
    let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
    if at + 2 <= d.len() {
        d[at..at + 2].copy_from_slice(&b);
    }
}

fn write_u32(d: &mut [u8], at: usize, v: u32, le: bool) {
    let b = if le { v.to_le_bytes() } else { v.to_be_bytes() };
    if at + 4 <= d.len() {
        d[at..at + 4].copy_from_slice(&b);
    }
}

/// Read EXIF fields from an already-patched APP1 payload (for verification).
pub fn read_metadata_from_parts(width: u32, height: u32, exif_app1: Option<&[u8]>) -> PhotoMetadata {
    let info = JpegInfo { width, height, exif_app1: exif_app1.map(|v| v.to_vec()), ..Default::default() };
    parse_metadata(&info)
}

/// What [`refresh_thumbnail`] did to the IFD1 thumbnail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThumbnailUpdate {
    /// The source carried no IFD1.
    Absent,
    /// The thumbnail bytes were replaced in their original slot.
    Replaced,
    /// IFD1 was unlinked because a fresh thumbnail could not fit the slot (or
    /// the thumbnail was not a JPEG), so no stale preview survives.
    Removed,
}

/// Largest APP1 payload a JPEG segment can carry (65535 minus the length field).
pub const MAX_APP1_PAYLOAD: usize = 65_533;

/// Replace the IFD1 JPEG thumbnail with `encode(capacity)`.
///
/// The thumbnail shows the *source* photo; after framing it would be served
/// by thumbnail APIs (ImageIO's `CreateThumbnailFromImageIfAbsent`) as an
/// unframed, differently-proportioned preview. Only the thumbnail bytes and
/// `JPEGInterchangeFormatLength` change, so every other offset in the TIFF
/// stays valid:
/// - thumbnail is the last blob of the TIFF (the common layout): the APP1 is
///   resized to fit the new JPEG, up to the 64 KB segment limit;
/// - otherwise it is written into the old slot and the tail is zeroed.
///
/// If nothing fits, IFD0's next-IFD link is cleared.
pub fn refresh_thumbnail(app1: &mut Vec<u8>, encode: impl FnOnce(usize) -> Option<Vec<u8>>) -> ThumbnailUpdate {
    let base = if app1.starts_with(crate::jpeg::EXIF_PREFIX) { 6 } else { 0 };
    let max_tiff = MAX_APP1_PAYLOAD.saturating_sub(base);
    let Some(tiff) = app1.get_mut(base..) else { return ThumbnailUpdate::Absent };
    let little = match tiff.get(0..2) {
        Some(b"II") => true,
        Some(b"MM") => false,
        _ => return ThumbnailUpdate::Absent,
    };
    let Some(ifd0) = read_u32(tiff, 4, little).map(|v| v as usize) else { return ThumbnailUpdate::Absent };
    let Some(n0) = read_u16(tiff, ifd0, little).map(|v| v as usize) else { return ThumbnailUpdate::Absent };
    let link_at = ifd0 + 2 + n0 * 12;
    let ifd1 = match read_u32(tiff, link_at, little) {
        Some(0) | None => return ThumbnailUpdate::Absent,
        Some(v) => v as usize,
    };
    let unlink = |tiff: &mut [u8]| {
        write_u32(tiff, link_at, 0, little);
        ThumbnailUpdate::Removed
    };
    let Some(n1) = read_u16(tiff, ifd1, little).map(|v| v as usize) else { return unlink(tiff) };
    let (mut offset, mut length_entry) = (None, None);
    for i in 0..n1 {
        let e = ifd1 + 2 + i * 12;
        match (read_u16(tiff, e, little), read_u16(tiff, e + 2, little)) {
            (Some(0x0201), Some(4)) => offset = read_u32(tiff, e + 8, little).map(|v| v as usize),
            (Some(0x0202), Some(4)) => length_entry = Some(e),
            (None, _) => break,
            _ => {}
        }
    }
    let (Some(off), Some(len_e)) = (offset, length_entry) else { return unlink(tiff) };
    let Some(cap) = read_u32(tiff, len_e + 8, little).map(|v| v as usize) else { return unlink(tiff) };
    if off.checked_add(cap).is_none_or(|end| end > tiff.len()) || cap < 4 {
        return unlink(tiff);
    }
    let trailing = off + cap == tiff.len();
    let capacity = if trailing { max_tiff.saturating_sub(off).max(cap) } else { cap };
    match encode(capacity) {
        Some(thumb) if thumb.len() <= capacity => {
            write_u32(tiff, len_e + 8, thumb.len() as u32, little);
            if trailing {
                app1.truncate(base + off);
                app1.extend_from_slice(&thumb);
            } else {
                tiff[off..off + thumb.len()].copy_from_slice(&thumb);
                tiff[off + thumb.len()..off + cap].fill(0);
            }
            ThumbnailUpdate::Replaced
        }
        _ => unlink(tiff),
    }
}

/// Pixel-dimension tags of an EXIF block: IFD0 ImageWidth/ImageLength, with
/// ExifIFD PixelX/YDimension taking precedence. `None` when neither is present.
pub fn exif_raw_dimensions(app1: &[u8]) -> Option<(u32, u32)> {
    let base = if app1.starts_with(crate::jpeg::EXIF_PREFIX) { 6 } else { 0 };
    let tiff = app1.get(base..)?;
    let little = match tiff.get(0..2)? { b"II" => true, b"MM" => false, _ => return None };
    let ifd0 = read_u32(tiff, 4, little)? as usize;
    let (mut w, mut h) = (None, None);
    let mut exif_ifd = None;
    scan_ifd(tiff, ifd0, little, |tag, v| match tag {
        0x0100 => w = Some(v),
        0x0101 => h = Some(v),
        0x8769 => exif_ifd = Some(v as usize),
        _ => {}
    });
    if let Some(sub) = exif_ifd {
        scan_ifd(tiff, sub, little, |tag, v| match tag {
            0xa002 => w = Some(v),
            0xa003 => h = Some(v),
            _ => {}
        });
    }
    Some((w?, h?))
}

/// Visit SHORT/LONG single-value entries of one IFD.
fn scan_ifd(tiff: &[u8], off: usize, little: bool, mut visit: impl FnMut(u16, u32)) {
    let Some(n) = read_u16(tiff, off, little) else { return };
    for i in 0..n as usize {
        let e = off + 2 + i * 12;
        let (Some(tag), Some(typ)) = (read_u16(tiff, e, little), read_u16(tiff, e + 2, little)) else { return };
        let v = match typ {
            3 => read_u16(tiff, e + 8, little).map(u32::from),
            4 => read_u32(tiff, e + 8, little),
            _ => None,
        };
        if let Some(v) = v {
            visit(tag, v);
        }
    }
}
