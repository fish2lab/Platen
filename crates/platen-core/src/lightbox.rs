//! Many photos on one light table. Each lies on a film format of its own and
//! all share one scale in millimetres: a 4×5 picture really is about thirteen
//! times the area of a 35 mm frame, never an equal-sized thumbnail.
//!
//! [`plan_lightbox`] is pure geometry, [`develop`] turns a file into the exact
//! pixels of its gate, [`compose_lightbox`] paints. Film is axis-aligned, so
//! gates stay pixel rectangles and [`verify_lightbox`] can compare them.

use std::path::{Path, PathBuf};
use std::time::Instant;

use fast_image_resize::images::{Image as FirImage, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::exif_meta::{format_number, PhotoMetadata};
use crate::icc::srgb_profile_bytes;
use crate::image::{apply_orientation, decode_jpeg_full, decode_jpeg_scaled_rgb, encode_jpeg, resize_rgb, RgbImage};
use crate::jpeg;
use crate::layout::{ColorRole, FontRole, TextAlign, TextRun, MAX_JPEG_DIMENSION};
use crate::render::{same_file, write_atomic, DEFAULT_DPI, PLATEN_COMMENT};
use crate::source::PhotoSource;
use crate::subject::{find_subject, Subject, ANALYSIS_LONG_EDGE};
use crate::typography::{draw_runs, TextColors};
use crate::verify::{photo_region_psnr, VerifyCheck, PSNR_THRESHOLD_DB};

/// Width / height of the finished picture unless asked otherwise.
pub const LIGHTBOX_ASPECT: f32 = 16.0 / 9.0;
pub const LIGHTBOX_EXPORT_WIDTH: u32 = 7680;

// Perforated 35 mm film (SMPTE ST 139, KS perforation); all in millimetres.
const PERF_PITCH: f32 = 4.75;
const PERF: (f32, f32) = (1.981, 2.794);
const PERF_RADIUS: f32 = 0.51;
const PERF_EDGE: f32 = 2.01;
/// Longest strip a 35 mm roll is cut into.
const STRIP_FRAMES: usize = 6;
/// From about 2:1 on, 35 mm frames run along the film like an XPan's.
const PANORAMA: f32 = 1.9;
const LONGEST_PANORAMA: f32 = 3.2;

/// Space between films, and from the outer films to the edge of the light.
const GAP: (f32, f32) = (12.0, 10.0);
const TABLE_PAD: f32 = 19.0;
const EDGE_TEXT_MM: f32 = 1.3;

const LAMP: [f32; 3] = [214.0, 226.0, 218.0];
const BEZEL: [f32; 3] = [34.0, 36.0, 38.0];
const REBATE: [u8; 3] = [17, 15, 14];
const EDGE_PRINT: [u8; 3] = [233, 160, 62];
const UNDEVELOPED: [u8; 3] = [44, 42, 39];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FilmFormat {
    #[serde(rename = "135")]
    F135,
    #[serde(rename = "645")]
    F645,
    #[serde(rename = "66")]
    F66,
    #[serde(rename = "67")]
    F67,
    #[serde(rename = "69")]
    F69,
    #[serde(rename = "4x5")]
    F4x5,
}

impl FilmFormat {
    pub const ALL: [FilmFormat; 6] = [FilmFormat::F135, FilmFormat::F645, FilmFormat::F66, FilmFormat::F67, FilmFormat::F69, FilmFormat::F4x5];

    pub fn slug(self) -> &'static str {
        match self {
            FilmFormat::F135 => "135",
            FilmFormat::F645 => "645",
            FilmFormat::F66 => "66",
            FilmFormat::F67 => "67",
            FilmFormat::F69 => "69",
            FilmFormat::F4x5 => "4x5",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FilmFormat::F135 => "135",
            FilmFormat::F645 => "6×4.5",
            FilmFormat::F66 => "6×6",
            FilmFormat::F67 => "6×7",
            FilmFormat::F69 => "6×9",
            FilmFormat::F4x5 => "4×5",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|f| f.slug().eq_ignore_ascii_case(s))
    }

    /// Gate in mm: across the film, along the film.
    pub fn gate(self) -> (f32, f32) {
        match self {
            FilmFormat::F135 => (24.0, 36.0),
            FilmFormat::F645 => (56.0, 42.0),
            FilmFormat::F66 => (56.0, 56.0),
            FilmFormat::F67 => (56.0, 69.0),
            FilmFormat::F69 => (56.0, 84.0),
            FilmFormat::F4x5 => (94.0, 119.0),
        }
    }

    /// Width of the film the gate sits on.
    fn film_width(self) -> f32 {
        match self {
            FilmFormat::F135 => 34.975,
            FilmFormat::F4x5 => 99.5,
            _ => 61.5,
        }
    }

    /// The format a photo of this shape would have been shot on.
    pub fn native(width: u32, height: u32) -> Self {
        match long_ratio(width as f32 / height as f32) {
            r if r >= 1.42 => FilmFormat::F135,
            r if r >= 1.28 => FilmFormat::F645,
            r if r >= 1.12 => FilmFormat::F67,
            _ => FilmFormat::F66,
        }
    }
}

fn long_ratio(aspect: f32) -> f32 {
    aspect.max(1.0 / aspect)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// Part of the upright photo inside the gate, as fractions.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Crop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One photo's place on the table.
#[derive(Clone, Debug)]
pub struct LightboxFrame {
    pub format: FilmFormat,
    /// Upright picture size.
    pub mm: (f32, f32),
    pub rect: PixelRect,
    /// Width and height of the photo the gate takes, as fractions.
    pub extent: (f32, f32),
    exposure: String,
    date: String,
}

impl LightboxFrame {
    pub fn is_cropped(&self) -> bool {
        self.extent != (1.0, 1.0)
    }

    /// Long edge the whole photo needs for the gate to be sharp.
    pub fn needed_long_edge(&self, photo_aspect: f32) -> u32 {
        let width = self.rect.w as f32 / self.extent.0;
        width.max(width / photo_aspect).ceil() as u32
    }
}

/// A cut piece of film. In its own coordinates film runs along x.
#[derive(Clone, Debug)]
struct Film {
    format: FilmFormat,
    along: f32,
    /// Photo index and centre along the film.
    frames: Vec<(usize, f32)>,
    /// Lies a quarter turn clockwise on the table.
    turned: bool,
    /// Centre on the table, mm from the table's centre.
    x: f32,
    y: f32,
}

impl Film {
    fn size(&self) -> (f32, f32) {
        let (a, b) = (self.along, self.format.film_width());
        if self.turned { (b, a) } else { (a, b) }
    }

    /// Film coordinates to table coordinates.
    fn to_table(&self, along: f32, across: f32) -> (f32, f32) {
        if self.turned { (self.x - across, self.y + along) } else { (self.x + along, self.y + across) }
    }

    /// Signed distance in mm from a point on the film to its outline, holes
    /// and notches included; negative is film.
    fn distance(&self, along: f32, across: f32) -> f32 {
        let half = (self.along / 2.0, self.format.film_width() / 2.0);
        let corner = if self.format == FilmFormat::F4x5 { 1.2 } else { 0.35 };
        let body = rounded_box(along, across, half, corner);
        match self.format {
            FilmFormat::F135 => {
                let u = (along + half.0).rem_euclid(PERF_PITCH) - PERF_PITCH / 2.0;
                let v = across.abs() - (half.1 - PERF_EDGE - PERF.1 / 2.0);
                body.max(-rounded_box(u, v, (PERF.0 / 2.0, PERF.1 / 2.0), PERF_RADIUS))
            }
            // Sheet film is notched so it can be told apart in the dark.
            FilmFormat::F4x5 => (0..3).fold(body, |d, i| {
                let notch = (along - (half.0 - 9.0 - i as f32 * 4.6)).hypot(across + half.1) - 1.25;
                d.max(-notch)
            }),
            _ => body,
        }
    }
}

fn rounded_box(x: f32, y: f32, half: (f32, f32), radius: f32) -> f32 {
    let (dx, dy) = (x.abs() - half.0 + radius, y.abs() - half.1 + radius);
    dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - radius
}

/// Everything about a light table except pixels. Frames keep the photo order.
#[derive(Clone, Debug)]
pub struct LightboxPlan {
    pub width: u32,
    pub height: u32,
    pub px_per_mm: f32,
    pub frames: Vec<LightboxFrame>,
    films: Vec<Film>,
    bezel: f32,
}

/// Width and height of the photo inside the gate. Left alone a photo stays
/// whole, except on 35 mm, whose single gate crops to 3:2; a format asked for
/// crops to its own proportions.
fn gate_extent(aspect: f32, format: FilmFormat, asked: bool) -> (f32, f32) {
    let long = long_ratio(aspect);
    let (across, along) = format.gate();
    let gate = long_ratio(along / across);
    let want = match format {
        FilmFormat::F135 if long >= PANORAMA => long.min(LONGEST_PANORAMA),
        FilmFormat::F135 => gate,
        _ if !asked || (gate / long - 1.0).abs() < 0.045 => long,
        _ => gate,
    };
    if (want / long - 1.0).abs() < 0.007 {
        return (1.0, 1.0);
    }
    let want = if aspect >= 1.0 { want } else { 1.0 / want };
    ((want / aspect).min(1.0), (aspect / want).min(1.0))
}

/// Centre the gate, then move it only as far as faces and focus need.
fn place_crop(extent: (f32, f32), subject: &Subject) -> Crop {
    let slide = |size: f32, focus: f32, faces: &mut dyn Iterator<Item = (f32, f32)>| {
        // Faces get room for hair above and shoulders below.
        let (lo, hi) = faces.fold((focus - 0.06, focus + 0.06), |(lo, hi), (at, len)| (lo.min(at - 0.3 * len), hi.max(at + 1.2 * len)));
        let at = if hi - lo > size { (lo + hi - size) / 2.0 } else { ((1.0 - size) / 2.0).max(hi - size).min(lo) };
        at.clamp(0.0, 1.0 - size)
    };
    let focus = subject.focus.unwrap_or((0.5, 0.5));
    Crop {
        x: slide(extent.0, focus.0, &mut subject.faces.iter().map(|f| (f.x, f.w))),
        y: slide(extent.1, focus.1, &mut subject.faces.iter().map(|f| (f.y, f.h))),
        w: extent.0,
        h: extent.1,
    }
}

/// A photo's gate on film: size along and across, and whether the film ran up
/// and down behind the picture. 6×4.5 stands across the roll, so its
/// landscapes come on upright film.
fn gate_on_film(shape: f32, format: FilmFormat) -> (f32, f32, bool) {
    let across = format.gate().0;
    match format {
        FilmFormat::F645 => (across / long_ratio(shape), across, shape > 1.0),
        _ => (across * long_ratio(shape), across, shape < 1.0),
    }
}

/// Lay `photos` (metadata plus an optional chosen format) on a table of
/// `aspect`, `width` pixels wide.
pub fn plan_lightbox(photos: &[(&PhotoMetadata, Option<FilmFormat>)], aspect: f32, width: u32) -> Result<LightboxPlan> {
    let height = (width as f32 / aspect).round() as u32;
    if photos.is_empty() {
        return Err(Error::InvalidInput("a lightbox needs at least one photo".into()));
    }
    if !(0.2..=5.0).contains(&aspect) || width == 0 || width.max(height) > MAX_JPEG_DIMENSION {
        return Err(Error::InvalidInput(format!("lightbox of {width}x{height} px is out of range")));
    }
    let mut frames = Vec::with_capacity(photos.len());
    let mut gates = Vec::with_capacity(photos.len());
    for (meta, asked) in photos {
        let (w, h) = meta.oriented_dimensions();
        if w == 0 || h == 0 {
            return Err(Error::InvalidInput("photo has no pixels".into()));
        }
        let format = asked.unwrap_or_else(|| FilmFormat::native(w, h));
        let photo_aspect = w as f32 / h as f32;
        let extent = gate_extent(photo_aspect, format, asked.is_some());
        let (along, across, turned) = gate_on_film(photo_aspect * extent.0 / extent.1, format);
        gates.push((format, along, turned));
        frames.push(LightboxFrame {
            format,
            mm: if turned { (across, along) } else { (along, across) },
            rect: PixelRect { x: 0, y: 0, w: 0, h: 0 },
            extent,
            exposure: exposure_print(meta),
            date: meta.date_parts().map(|(y, m, d, ..)| format!("{y}.{m:02}.{d:02}")).unwrap_or_default(),
        });
    }

    // Try every way to cut the 35 mm rolls and several row widths; keep the
    // outline closest to the table's, preferring dense tables and long strips.
    let longest_run = if gates.iter().any(|g| g.0 == FilmFormat::F135) { STRIP_FRAMES } else { 1 };
    let mut best: Option<(f32, Vec<Film>, f32, f32)> = None;
    for cut in 1..=longest_run {
        let films = cut_films(&gates, cut);
        let area: f32 = films.iter().map(|f| (f.size().0 + GAP.0) * (f.size().1 + GAP.1)).sum();
        let widest = films.iter().map(|f| f.size().0).fold(0.0, f32::max);
        for step in 0..24 {
            let row = widest.max((area * aspect).sqrt() * (0.6 + step as f32 * 0.05));
            let mut films = films.clone();
            let (w, h) = pack(&mut films, row);
            let fill = films.iter().map(|f| f.size().0 * f.size().1).sum::<f32>() / (w * h);
            let score = (w / h / aspect).ln().abs() + 0.8 * (1.0 - fill) + 0.16 * (longest_run - cut) as f32;
            if best.as_ref().is_none_or(|b| score < b.0) {
                best = Some((score, films, w, h));
            }
        }
    }
    let (_, films, w, h) = best.expect("at least one arrangement was tried");

    let (w, h) = (w + 2.0 * TABLE_PAD, h + 2.0 * TABLE_PAD);
    let bezel = 0.03 * h.max(w / aspect);
    let table_w = (w + 2.0 * bezel).max((h + 2.0 * bezel) * aspect);
    let px_per_mm = width as f32 / table_w;
    let mut plan = LightboxPlan { width, height, px_per_mm, frames, films, bezel };
    for film in &plan.films {
        for &(index, at) in &film.frames {
            let (cx, cy) = film.to_table(at, 0.0);
            let (fw, fh) = plan.frames[index].mm;
            plan.frames[index].rect = plan.pixel_rect(cx, cy, fw, fh);
        }
    }
    Ok(plan)
}

impl LightboxPlan {
    /// Pixel rectangle of a `w`×`h` mm box centred on a table point.
    fn pixel_rect(&self, cx: f32, cy: f32, w: f32, h: f32) -> PixelRect {
        let left = self.width as f32 / 2.0 + (cx - w / 2.0) * self.px_per_mm;
        let top = self.height as f32 / 2.0 + (cy - h / 2.0) * self.px_per_mm;
        // Sizes are rounded on their own, so equal formats get equal pixels.
        let size = |mm: f32| (mm * self.px_per_mm).round().max(1.0) as u32;
        PixelRect { x: left.round() as u32, y: top.round() as u32, w: size(w), h: size(h) }
    }
}

/// `GFX100S  45mm  f/4  1/110`, as far as the camera recorded it.
fn exposure_print(meta: &PhotoMetadata) -> String {
    let parts = [
        meta.model.as_deref().map(|m| m.trim().to_string()),
        meta.focal_length.map(|v| format!("{}mm", format_number(v))),
        meta.f_number.map(|v| format!("f/{}", format_number(v))),
        meta.exposure_time.clone(),
    ];
    parts.into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("  ")
}

/// 35 mm lies in strips of up to `cut` frames taken with the camera held one
/// way; roll and sheet film as single pictures.
fn cut_films(gates: &[(FilmFormat, f32, bool)], cut: usize) -> Vec<Film> {
    let film = |photos: &[usize]| {
        let (format, _, turned) = gates[photos[0]];
        let mut at = 0.0;
        let mut frames = Vec::with_capacity(photos.len());
        for &index in photos {
            let along = gates[index].1;
            let pitch = match format {
                FilmFormat::F135 => ((along + 1.2) / PERF_PITCH).ceil() * PERF_PITCH,
                _ => along + format.film_width() - format.gate().0,
            };
            frames.push((index, at + pitch / 2.0));
            at += pitch;
        }
        frames.iter_mut().for_each(|f| f.1 -= at / 2.0);
        Film { format, along: at, frames, turned, x: 0.0, y: 0.0 }
    };
    let on = |turned: bool| (0..gates.len()).filter(|&i| gates[i].0 == FilmFormat::F135 && gates[i].2 == turned).collect::<Vec<_>>();
    let strips = [on(false), on(true)];
    let singles = (0..gates.len()).filter(|&i| gates[i].0 != FilmFormat::F135).map(|i| film(&[i]));
    singles.chain(strips.iter().flat_map(|s| s.chunks(cut)).map(film)).collect()
}

/// Rows no wider than `width`, tallest films first; small ones stand on each
/// other beside a tall one. Centres the block on the origin, returns its size.
fn pack(films: &mut [Film], width: f32) -> (f32, f32) {
    struct Column {
        w: f32,
        h: f32,
        films: Vec<usize>,
    }
    struct Row {
        w: f32,
        h: f32,
        columns: Vec<Column>,
    }
    let mut order: Vec<usize> = (0..films.len()).collect();
    order.sort_by(|&a, &b| films[b].size().1.total_cmp(&films[a].size().1));
    let mut rows: Vec<Row> = Vec::new();
    'films: for i in order {
        let (w, h) = films[i].size();
        for row in &mut rows {
            if let Some(c) = row.columns.iter_mut().find(|c| c.h + GAP.1 + h <= row.h && w <= c.w + 1.0) {
                c.films.push(i);
                c.h += GAP.1 + h;
                continue 'films;
            }
            if row.w + GAP.0 + w <= width {
                row.columns.push(Column { w, h, films: vec![i] });
                row.w += GAP.0 + w;
                continue 'films;
            }
        }
        rows.push(Row { w, h, columns: vec![Column { w, h, films: vec![i] }] });
    }
    let wide = rows.iter().map(|r| r.w).fold(0.0, f32::max);
    let high = rows.iter().map(|r| r.h + GAP.1).sum::<f32>() - GAP.1;
    let mut y = -high / 2.0;
    for row in rows {
        let mut x = -row.w / 2.0;
        for c in row.columns {
            let mut top = y + (row.h - c.h) / 2.0;
            for i in c.films {
                let h = films[i].size().1;
                (films[i].x, films[i].y) = (x + c.w / 2.0, top + h / 2.0);
                top += h + GAP.1;
            }
            x += c.w + GAP.0;
        }
        y += row.h + GAP.1;
    }
    (wide, high)
}

/// Resize `crop` of an upright image to the gate's pixels.
fn print_crop(img: &RgbImage, crop: Crop, rect: PixelRect) -> Result<RgbImage> {
    let fail = |e: &dyn std::fmt::Display| Error::InvalidInput(format!("lightbox resize: {e}"));
    let src = ImageRef::new(img.width, img.height, &img.pixels, PixelType::U8x3).map_err(|e| fail(&e))?;
    let mut dst = FirImage::new(rect.w, rect.h, PixelType::U8x3);
    let (w, h) = (img.width as f64, img.height as f64);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3)).crop(
        crop.x as f64 * w,
        crop.y as f64 * h,
        (crop.w as f64 * w).min(w - crop.x as f64 * w),
        (crop.h as f64 * h).min(h - crop.y as f64 * h),
    );
    Resizer::new().resize(&src, &mut dst, Some(&options)).map_err(|e| fail(&e))?;
    RgbImage::from_pixels(rect.w, rect.h, dst.into_vec())
}

/// Print an already decoded upright sRGB image (a thumbnail) into the gate,
/// cropped round its centre.
pub fn print_centered(img: &RgbImage, frame: &LightboxFrame) -> Result<RgbImage> {
    print_crop(img, place_crop(frame.extent, &Subject::default()), frame.rect)
}

fn decode_upright_srgb(path: &Path, frame: &LightboxFrame, least_long_edge: u32) -> Result<RgbImage> {
    let bytes = std::fs::read(path)?;
    let source = PhotoSource::from_bytes(path, &bytes)?;
    source.export_color()?;
    let (w, h) = source.display_size();
    let long_edge = frame.needed_long_edge(w as f32 / h as f32).max(least_long_edge);
    let (decoded, _) = decode_jpeg_scaled_rgb(&bytes, long_edge)?;
    let mut img = apply_orientation(decoded, source.metadata.orientation);
    if let Some(icc) = &source.icc {
        icc.convert_pixels_to_srgb(&mut img.pixels)?;
    }
    Ok(img)
}

/// Decode a photo into its gate, cropped round faces and subject.
pub fn develop(path: &Path, frame: &LightboxFrame) -> Result<(RgbImage, Crop)> {
    let img = decode_upright_srgb(path, frame, if frame.is_cropped() { ANALYSIS_LONG_EDGE } else { 0 })?;
    let subject = if frame.is_cropped() {
        let scale = (ANALYSIS_LONG_EDGE as f32 / img.long_edge() as f32).min(1.0);
        let size = |v: u32| (v as f32 * scale).round().max(1.0) as u32;
        let small = resize_rgb(&img, size(img.width), size(img.height), FilterType::Bilinear)?;
        // Vision being unavailable is no reason to lose the picture: centre it.
        find_subject(&small).unwrap_or_default()
    } else {
        Subject::default()
    };
    let crop = place_crop(frame.extent, &subject);
    Ok((print_crop(&img, crop, frame.rect)?, crop))
}

/// Paint the table, the film and the prints (`None` = not developed yet).
pub fn compose_lightbox(plan: &LightboxPlan, prints: &[Option<RgbImage>]) -> Result<RgbImage> {
    let mut canvas = RgbImage::new(plan.width, plan.height);
    paint_table(&mut canvas, plan);
    for film in &plan.films {
        paint_film(&mut canvas, plan, film);
        for &(index, at) in &film.frames {
            let frame = &plan.frames[index];
            match prints.get(index).and_then(Option::as_ref) {
                Some(print) => blit(&mut canvas, print, frame.rect.x, frame.rect.y),
                None => {
                    let r = frame.rect;
                    crate::render::fill_rect(&mut canvas, r.x as i64, r.y as i64, r.w as i64, r.h as i64, UNDEVELOPED);
                }
            }
            print_edges(&mut canvas, plan, film, index, at)?;
        }
    }
    Ok(canvas)
}

/// Deterministic noise in -1..1.
fn noise(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
    ((h ^ (h >> 15)) & 0xFFFF) as f32 / 32767.5 - 1.0
}

/// [`noise`] on a unit grid, smoothly interpolated.
fn smooth_noise(x: f32, y: f32) -> f32 {
    let (ix, iy) = (x.floor(), y.floor());
    let ease = |t: f32| t * t * (3.0 - 2.0 * t);
    let (fx, fy) = (ease(x - ix), ease(y - iy));
    let at = |dx: i32, dy: i32| noise(ix as i32 + dx, iy as i32 + dy);
    let top = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
    let bottom = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
    top + (bottom - top) * fy
}

/// Opal glass over a lamp that falls off toward a dark metal bezel.
fn paint_table(canvas: &mut RgbImage, plan: &LightboxPlan) {
    let (cx, cy) = (plan.width as f32 / 2.0, plan.height as f32 / 2.0);
    let half = (cx / plan.px_per_mm - plan.bezel, cy / plan.px_per_mm - plan.bezel);
    let reach = half.0.hypot(half.1);
    let pitch = canvas.pitch();
    canvas.pixels.par_chunks_mut(pitch).enumerate().for_each(|(py, row)| {
        let y = (py as f32 + 0.5 - cy) / plan.px_per_mm;
        for (px, out) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            let x = (px as f32 + 0.5 - cx) / plan.px_per_mm;
            let edge = rounded_box(x, y, half, 0.0);
            let r = (x + 0.04 * half.0).hypot(y + 0.05 * half.1) / reach;
            let light = 1.012 - 0.1 * r * r;
            // Paper-like clouding of the diffuser, plus grain against banding.
            // The octaves are turned against each other to hide the noise grid.
            let cloud = smooth_noise(0.8 * x + 0.6 * y, 0.8 * y - 0.6 * x) + smooth_noise(0.35 * x - 0.22 * y, 0.35 * y + 0.22 * x);
            let grain = 0.9 * cloud + 1.1 * noise(px as i32, py as i32);
            let inside = (0.5 - edge * plan.px_per_mm).clamp(0.0, 1.0);
            // Lamplight spills onto the bezel; a thin seam separates the two.
            let spill = 0.42 * (-edge.max(0.0) / (0.32 * plan.bezel)).exp();
            let seam = 1.0 - 0.45 * (-(edge / (0.03 * plan.bezel)).powi(2)).exp();
            for c in 0..3 {
                let lit = LAMP[c] * light + grain;
                let metal = BEZEL[c] + (LAMP[c] - BEZEL[c]) * spill + 0.5 * grain;
                out[c] = ((metal + (lit - metal) * inside) * seam).round().clamp(0.0, 255.0) as u8;
            }
        }
    });
}

/// The film body with its holes punched through, over a soft contact shadow.
fn paint_film(canvas: &mut RgbImage, plan: &LightboxPlan, film: &Film) {
    const SHADOW_MM: f32 = 3.0;
    let (w, h) = film.size();
    let r = plan.pixel_rect(film.x, film.y, w + 2.0 * SHADOW_MM, h + 2.0 * SHADOW_MM);
    let pitch = canvas.pitch();
    let (cx, cy) = (plan.width as f32 / 2.0, plan.height as f32 / 2.0);
    let right = (r.x + r.w).min(plan.width) as usize;
    canvas.pixels.par_chunks_mut(pitch).enumerate().skip(r.y as usize).take(r.h as usize).for_each(|(py, row)| {
        let dy = (py as f32 + 0.5 - cy) / plan.px_per_mm - film.y;
        for (px, out) in row.as_chunks_mut::<3>().0.iter_mut().enumerate().take(right).skip(r.x as usize) {
            let dx = (px as f32 + 0.5 - cx) / plan.px_per_mm - film.x;
            let (along, across) = if film.turned { (dy, -dx) } else { (dx, dy) };
            let d = film.distance(along, across);
            let cover = (0.5 - d * plan.px_per_mm).clamp(0.0, 1.0);
            let shade = 1.0 - 0.3 * (-(d.max(0.0) / 1.2).powi(2)).exp();
            for c in 0..3 {
                let under = out[c] as f32 * shade;
                out[c] = (under + (REBATE[c] as f32 - under) * cover).round() as u8;
            }
        }
    });
}

/// Edge lettering in the rebate: exposure above, number and date below.
fn print_edges(canvas: &mut RgbImage, plan: &LightboxPlan, film: &Film, index: usize, at: f32) -> Result<()> {
    let size = EDGE_TEXT_MM * plan.px_per_mm;
    if size < 5.0 {
        return Ok(()); // illegible at this scale
    }
    let frame = &plan.frames[index];
    let across = film.format.film_width();
    let rebate = if film.format == FilmFormat::F135 { PERF_EDGE } else { (across - film.format.gate().0) / 2.0 };
    let along = if film.turned { frame.mm.1 } else { frame.mm.0 };
    let band = rebate - 0.3;
    let (w, h) = (((along - 1.0) * plan.px_per_mm).round() as u32, (band * plan.px_per_mm).round() as u32);
    let number = index + 1;
    let run = |text: String, align: TextAlign, font: FontRole| TextRun {
        text,
        font,
        size,
        tracking_em: 0.06,
        color: ColorRole::Ink,
        align,
        x: match align {
            TextAlign::Left => 0.0,
            TextAlign::Center => w as f32 / 2.0,
            TextAlign::Right => w as f32,
        },
        baseline: h as f32 / 2.0 + size * 0.36,
        fit_width: Some(w as f32),
    };
    let top = vec![run(frame.exposure.clone(), TextAlign::Left, FontRole::SansMedium)];
    let bottom = vec![
        run(number.to_string(), TextAlign::Left, FontRole::SansMedium),
        run(frame.date.clone(), TextAlign::Center, FontRole::Sans),
        run(format!("{number}A"), TextAlign::Right, FontRole::SansMedium),
    ];
    let colors = TextColors { ink: EDGE_PRINT, muted: EDGE_PRINT };
    for (runs, side) in [(top, -1.0), (bottom, 1.0)] {
        let mut strip = RgbImage::new(w, h);
        crate::render::fill_rect(&mut strip, 0, 0, w as i64, h as i64, REBATE);
        draw_runs(&mut strip.pixels, w, h, &runs, &colors)?;
        // Orientation 6 is the quarter turn clockwise that turned film makes.
        let strip = if film.turned { apply_orientation(strip, 6) } else { strip };
        let (x, y) = film.to_table(at, side * (across - rebate) / 2.0);
        let r = plan.pixel_rect(x, y, strip.width as f32 / plan.px_per_mm, strip.height as f32 / plan.px_per_mm);
        // Only the lettering: the strip's ground would fill in the notches.
        for (row, line) in strip.pixels.chunks_exact(strip.pitch()).enumerate() {
            let at = (r.y as usize + row) * canvas.pitch() + r.x as usize * 3;
            let out = canvas.pixels[at..at + line.len()].as_chunks_mut::<3>().0;
            for (out, ink) in out.iter_mut().zip(line.as_chunks::<3>().0).filter(|(_, ink)| **ink != REBATE) {
                *out = *ink;
            }
        }
    }
    Ok(())
}

fn blit(canvas: &mut RgbImage, img: &RgbImage, x: u32, y: u32) {
    let pitch = canvas.pitch();
    let n = img.pitch();
    for (row, src) in img.pixels.chunks_exact(n).enumerate() {
        let at = (y as usize + row) * pitch + x as usize * 3;
        canvas.pixels[at..at + n].copy_from_slice(src);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LightboxReport {
    pub output: String,
    pub width: u32,
    pub height: u32,
    pub px_per_mm: f32,
    pub frames: Vec<LightboxReportFrame>,
    pub output_bytes: u64,
    pub total_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LightboxReportFrame {
    pub input: PathBuf,
    pub format: FilmFormat,
    pub mm: (f32, f32),
    pub rect: PixelRect,
    pub crop: Crop,
}

/// Bounded like batch export: each worker holds a whole file and its decode.
fn develop_pool() -> Result<rayon::ThreadPool> {
    rayon::ThreadPoolBuilder::new().num_threads(6).build().map_err(|e| Error::InvalidInput(e.to_string()))
}

/// Lay out, develop and write one light table as an sRGB JPEG.
pub fn render_lightbox(photos: &[(PathBuf, Option<FilmFormat>)], output: &Path, aspect: f32, width: u32, quality: u8) -> Result<LightboxReport> {
    let t = Instant::now();
    if let Some((path, _)) = photos.iter().find(|(path, _)| same_file(path, output)) {
        return Err(Error::InvalidInput(format!("refusing to overwrite the source photo {}", path.display())));
    }
    let metas = photos.iter().map(|(path, _)| Ok(PhotoSource::from_path(path)?.metadata)).collect::<Result<Vec<_>>>()?;
    let specs: Vec<_> = metas.iter().zip(photos).map(|(meta, (_, format))| (meta, *format)).collect();
    let plan = plan_lightbox(&specs, aspect, width)?;
    let developed = develop_pool()?.install(|| {
        photos.par_iter().zip(&plan.frames).map(|((path, _), frame)| develop(path, frame)).collect::<Result<Vec<_>>>()
    })?;
    let (prints, crops): (Vec<_>, Vec<_>) = developed.into_iter().map(|(print, crop)| (Some(print), crop)).unzip();
    let canvas = compose_lightbox(&plan, &prints)?;
    let encoded = encode_jpeg(&canvas.pixels, canvas.width, canvas.height, quality, turbojpeg::Subsamp::None)?;
    let assembled = jpeg::assemble_with_extras(&encoded, None, Some(srgb_profile_bytes()), &[], DEFAULT_DPI, PLATEN_COMMENT)?;
    write_atomic(output, &assembled)?;
    let frames = plan.frames.iter().zip(photos).zip(crops);
    Ok(LightboxReport {
        output: output.display().to_string(),
        width: plan.width,
        height: plan.height,
        px_per_mm: plan.px_per_mm,
        frames: frames
            .map(|((f, (path, _)), crop)| LightboxReportFrame { input: path.clone(), format: f.format, mm: f.mm, rect: f.rect, crop })
            .collect(),
        output_bytes: assembled.len() as u64,
        total_ms: t.elapsed().as_secs_f64() * 1000.0,
    })
}

/// Read a written light table back and check it against the report and the
/// source photos: size, colour profile, the one scale, and every picture.
pub fn verify_lightbox(report: &LightboxReport) -> Result<Vec<VerifyCheck>> {
    let bytes = std::fs::read(&report.output)?;
    let info = jpeg::parse(&bytes)?;
    let out = decode_jpeg_full(&bytes)?;
    let mut checks = vec![
        VerifyCheck {
            name: "dimensions".into(),
            ok: (out.width, out.height) == (report.width, report.height),
            detail: format!("output {}x{}, expected {}x{}", out.width, out.height, report.width, report.height),
        },
        VerifyCheck {
            name: "srgb_profile".into(),
            ok: info.icc.as_deref() == Some(srgb_profile_bytes()),
            detail: format!("{} ICC bytes", info.icc.as_ref().map_or(0, Vec::len)),
        },
    ];
    let off = report.frames.iter().flat_map(|f| [(f.rect.w, f.mm.0), (f.rect.h, f.mm.1)]).map(|(px, mm)| (px as f32 - mm * report.px_per_mm).abs()).fold(0.0, f32::max);
    checks.push(VerifyCheck { name: "one_scale".into(), ok: off <= 0.51, detail: format!("{:.3} px/mm, worst edge off by {off:.2} px", report.px_per_mm) });
    let pictures = develop_pool()?.install(|| {
        report
            .frames
            .par_iter()
            .map(|f| {
                let frame = LightboxFrame { format: f.format, mm: f.mm, rect: f.rect, extent: (f.crop.w, f.crop.h), exposure: String::new(), date: String::new() };
                let least = if frame.is_cropped() { ANALYSIS_LONG_EDGE } else { 0 };
                let want = print_crop(&decode_upright_srgb(&f.input, &frame, least)?, f.crop, f.rect)?;
                let psnr = photo_region_psnr(&want, &out, f.rect.x as usize, f.rect.y as usize, f.rect.w as usize, f.rect.h as usize);
                Ok(VerifyCheck {
                    name: format!("picture {}", f.input.file_name().unwrap_or_default().to_string_lossy()),
                    ok: psnr >= PSNR_THRESHOLD_DB,
                    detail: format!("{} · {:.1}×{:.1} mm · {psnr:.1} dB", f.format.slug(), f.mm.0, f.mm.1),
                })
            })
            .collect::<Result<Vec<_>>>()
    })?;
    checks.extend(pictures);
    Ok(checks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::subject::Region;

    fn photo(width: u32, height: u32) -> PhotoMetadata {
        PhotoMetadata { width, height, ..Default::default() }
    }

    fn overlaps(a: PixelRect, b: PixelRect) -> bool {
        a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
    }

    #[test]
    fn every_format_lies_on_the_table_at_one_scale() {
        let shapes = [photo(6000, 4000), photo(4000, 6000), photo(4000, 3000), photo(3000, 3000), photo(5000, 4000), photo(11352, 4191)];
        let specs: Vec<_> = shapes.iter().flat_map(|m| std::iter::once(None).chain(FilmFormat::ALL.map(Some)).map(move |f| (m, f))).collect();
        for aspect in [16.0 / 9.0, 1.0, 0.8] {
            let plan = plan_lightbox(&specs, aspect, 6000).unwrap();
            for (i, a) in plan.frames.iter().enumerate() {
                let (w, h) = (a.mm.0 * plan.px_per_mm, a.mm.1 * plan.px_per_mm);
                assert!((a.rect.w as f32 - w).abs() <= 0.51 && (a.rect.h as f32 - h).abs() <= 0.51);
                assert!(a.rect.x + a.rect.w <= plan.width && a.rect.y + a.rect.h <= plan.height);
                assert!(plan.frames[..i].iter().all(|b| !overlaps(a.rect, b.rect)), "frames {i} overlap");
                // The picture is never stretched into its gate.
                let (pw, ph) = specs[i].0.oriented_dimensions();
                let taken = pw as f32 * a.extent.0 / (ph as f32 * a.extent.1);
                assert!((taken / (a.mm.0 / a.mm.1) - 1.0).abs() < 0.01, "frame {i} is distorted");
            }
        }
    }

    #[test]
    fn shape_picks_the_format_and_stays_whole() {
        for (w, h, format) in [(6000, 4000, "135"), (3000, 4000, "645"), (3000, 3000, "66"), (5000, 4000, "67"), (10087, 5044, "135"), (11352, 4191, "135")] {
            let plan = plan_lightbox(&[(&photo(w, h), None)], 1.5, 2000).unwrap();
            assert_eq!(plan.frames[0].format.slug(), format, "{w}x{h}");
            assert!(!plan.frames[0].is_cropped(), "{w}x{h}");
        }
    }

    #[test]
    fn a_crop_moves_only_as_far_as_the_faces_need() {
        let extent = (0.5, 1.0);
        assert_eq!(place_crop(extent, &Subject::default()).x, 0.25);
        let face = |x: f32| Subject { faces: vec![Region { x, y: 0.4, w: 0.1, h: 0.1 }], focus: Some((x + 0.05, 0.45)) };
        assert_eq!(place_crop(extent, &face(0.45)).x, 0.25);
        for x in [0.0, 0.1, 0.8, 0.9] {
            let crop = place_crop(extent, &face(x));
            assert!(crop.x <= x + 1e-6 && x + 0.1 <= crop.x + crop.w + 1e-6, "face at {x} is cut by {crop:?}");
            assert!(crop.x >= 0.0 && crop.x + crop.w <= 1.0);
        }
    }
}
