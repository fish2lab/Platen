use std::path::{Path, PathBuf};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::exif_meta::patch_exif_app1;
use crate::icc::{resolve_palette, IccProfile, ResolvedPalette};
use crate::image::{apply_orientation, decode_jpeg_full, encode_jpeg, RgbImage};
use crate::jpeg;
use crate::layout::{build_layout, FrameOptions, FrameStyle, LayoutPlan, MatSurface};
use crate::source::PhotoSource;
use crate::typography::{draw_runs, TextColors};

pub const PLATEN_SOFTWARE: &str = "Platen 1.0";
pub const PLATEN_COMMENT: &str = "Framed with Platen 1.0";
pub const DEFAULT_DPI: u16 = 300;
pub const DEFAULT_QUALITY: u8 = 96;

/// Process peak resident set size in bytes (macOS reports bytes in ru_maxrss).
pub fn peak_rss_bytes() -> u64 {
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            usage.ru_maxrss as u64
        } else {
            0
        }
    }
}

pub fn peak_rss_mb() -> f64 {
    peak_rss_bytes() as f64 / (1024.0 * 1024.0)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderReport {
    pub input: String,
    pub output: String,
    pub source_width: u32,
    pub source_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub source_megapixels: f64,
    pub output_megapixels: f64,
    pub surface: MatSurface,
    pub style: FrameStyle,
    pub hairline: bool,
    pub caption: bool,
    pub plate: u32,
    pub quality: u8,
    pub icc_present: bool,
    pub icc_description: Option<String>,
    pub icc_bytes: usize,
    pub icc_preserved: bool,
    pub exif_present: bool,
    pub exif_preserved: bool,
    pub output_bytes: u64,
    pub decode_ms: f64,
    pub compose_ms: f64,
    pub encode_ms: f64,
    pub assemble_ms: f64,
    pub write_ms: f64,
    pub total_ms: f64,
    pub peak_rss_mb: f64,
}

/// Fill a rectangle of the RGB canvas, clipping to bounds.
pub fn fill_rect(canvas: &mut RgbImage, x: i64, y: i64, w: i64, h: i64, color: [u8; 3]) {
    if w <= 0 || h <= 0 {
        return;
    }
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = (x + w).min(canvas.width as i64);
    let y1 = (y + h).min(canvas.height as i64);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let span = (x1 - x0) as usize * 3;
    let mut row = vec![0u8; span];
    for px in row.chunks_exact_mut(3) {
        px.copy_from_slice(&color);
    }
    let stride = canvas.width as usize * 3;
    for yy in y0..y1 {
        let at = yy as usize * stride + x0 as usize * 3;
        canvas.pixels[at..at + span].copy_from_slice(&row);
    }
}

fn fill_background(canvas: &mut RgbImage, color: [u8; 3]) {
    let stride = canvas.width as usize * 3;
    let mut row = vec![0u8; stride];
    for px in row.chunks_exact_mut(3) {
        px.copy_from_slice(&color);
    }
    for chunk in canvas.pixels.chunks_exact_mut(stride) {
        chunk.copy_from_slice(&row);
    }
}

fn paste_photo(canvas: &mut RgbImage, photo: &RgbImage, x: i64, y: i64) {
    let cw = canvas.width as i64;
    let ch = canvas.height as i64;
    let src_row = photo.width as usize * 3;
    let dst_row = canvas.width as usize * 3;
    let visible_h = photo.height as i64;
    for row in 0..visible_h {
        let dy = y + row;
        if dy < 0 || dy >= ch {
            continue;
        }
        let src_start = row as usize * src_row;
        let dst_start = dy as usize * dst_row;
        // Photo is expected to fit fully inside the canvas; clip defensively.
        if x >= 0 && x + photo.width as i64 <= cw {
            let at = dst_start + x as usize * 3;
            canvas.pixels[at..at + src_row].copy_from_slice(&photo.pixels[src_start..src_start + src_row]);
        } else {
            for col in 0..photo.width as i64 {
                let dx = x + col;
                if dx < 0 || dx >= cw {
                    continue;
                }
                let si = src_start + col as usize * 3;
                let di = dst_start + dx as usize * 3;
                canvas.pixels[di..di + 3].copy_from_slice(&photo.pixels[si..si + 3]);
            }
        }
    }
}

fn draw_keyline(canvas: &mut RgbImage, rect: &crate::layout::Rect, thickness: u32, color: [u8; 3]) {
    let t = thickness.max(1) as i64;
    let left = rect.x.round() as i64;
    let top = rect.y.round() as i64;
    let right = (rect.x + rect.w).round() as i64;
    let bottom = (rect.y + rect.h).round() as i64;
    if right - left <= 2 * t || bottom - top <= 2 * t {
        return;
    }
    fill_rect(canvas, left, top, right - left, t, color);
    fill_rect(canvas, left, bottom - t, right - left, t, color);
    fill_rect(canvas, left, top + t, t, bottom - top - 2 * t, color);
    fill_rect(canvas, right - t, top + t, t, bottom - top - 2 * t, color);
}

/// Compose a complete framed image from a layout plan, a photo image that
/// matches the plan's rounded photo rect, and a resolved palette. Used for
/// both full-resolution export (source ICC space) and sRGB previews.
pub fn compose_plan(plan: &LayoutPlan, photo: &RgbImage, palette: ResolvedPalette, min_hairline: u32) -> Result<RgbImage> {
    let cw = plan.canvas_w.max(1);
    let ch = plan.canvas_h.max(1);
    let px = plan.photo.x.round() as i64;
    let py = plan.photo.y.round() as i64;
    let pw = plan.photo.w.round().max(1.0) as u32;
    let ph = plan.photo.h.round().max(1.0) as u32;
    if photo.width != pw || photo.height != ph {
        return Err(Error::InvalidInput(format!(
            "photo pixels {}x{} do not match layout rect {pw}x{ph}",
            photo.width, photo.height
        )));
    }
    let mut canvas = RgbImage::new(cw, ch);
    fill_background(&mut canvas, palette.background);
    paste_photo(&mut canvas, photo, px, py);
    let hairline_px = plan.hairline_width.round().max(min_hairline as f32) as u32;
    if let Some(k) = &plan.keyline {
        draw_keyline(&mut canvas, k, hairline_px, palette.hairline);
    }
    if let Some(r) = &plan.rule {
        fill_rect(&mut canvas, r.x.round() as i64, r.y.round() as i64, r.w.round() as i64, hairline_px as i64, palette.hairline);
    }
    let colors = TextColors { ink: palette.ink, muted: palette.muted };
    draw_runs(&mut canvas.pixels, cw, ch, &plan.runs, &colors)?;
    Ok(canvas)
}

/// Default output file name for a photo: `<stem>__<surface>__<style>[-plain].jpg`.
pub fn output_file_name(input: &Path, opts: &FrameOptions) -> String {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
    let suffix = if opts.hairline { "" } else { "-plain" };
    format!("{stem}__{}__{}{suffix}.jpg", opts.surface.slug(), opts.style.slug())
}

/// Render an in-memory JPEG (already read from disk) to a framed full-resolution file.
pub fn render_bytes(source: &PhotoSource, jpeg_bytes: &[u8], output: &Path, opts: &FrameOptions, quality: u8) -> Result<RenderReport> {
    let opts = opts.clone().sanitized();
    let t_total = Instant::now();

    let t = Instant::now();
    let decoded = decode_jpeg_full(jpeg_bytes)?;
    let oriented = apply_orientation(decoded, source.metadata.orientation);
    let decode_ms = t.elapsed().as_secs_f64() * 1000.0;

    // Pixels are already rotated upright: express the metadata in display
    // orientation so build_layout does not swap the dimensions a second time.
    let mut meta = source.metadata.clone();
    meta.width = oriented.width;
    meta.height = oriented.height;
    meta.orientation = 1;
    let plan = build_layout(&meta, &opts);

    let t = Instant::now();
    let srgb_palette = opts.surface.palette();
    let resolved = resolve_palette(source.icc.as_ref(), [srgb_palette.background, srgb_palette.ink, srgb_palette.muted, srgb_palette.hairline])?;
    let canvas = compose_plan(&plan, &oriented, resolved, 2)?;
    drop(oriented);
    let compose_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    let encoded = encode_jpeg(&canvas.pixels, plan.canvas_w, plan.canvas_h, quality, turbojpeg::Subsamp::None)?;
    let encode_ms = t.elapsed().as_secs_f64() * 1000.0;
    drop(canvas);

    let t = Instant::now();
    let patched_exif = source.exif_app1.as_ref().map(|app1| patch_exif_app1(app1, plan.canvas_w, plan.canvas_h, PLATEN_SOFTWARE));
    let icc_raw = source.icc.as_ref().map(|p| p.raw());
    let assembled = jpeg::assemble_with_extras(
        &encoded,
        patched_exif.as_deref(),
        icc_raw,
        &source.jpeg.extra_segments,
        DEFAULT_DPI,
        PLATEN_COMMENT,
    )?;

    // Verify container-level metadata on the assembled stream.
    let out_info = jpeg::parse(&assembled)?;
    let icc_preserved = match (source.icc.as_ref(), out_info.icc.as_deref()) {
        (Some(src), Some(out)) => src.raw() == out,
        (None, None) => true,
        _ => false,
    };
    let exif_preserved = match (source.exif_app1.as_ref(), out_info.exif_app1.as_deref()) {
        (Some(src), Some(out)) => exif_equivalent(src, out, plan.canvas_w, plan.canvas_h),
        (None, None) => true,
        _ => false,
    };
    let assemble_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    if let Some(parent) = output.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    std::fs::write(output, &assembled)?;
    let write_ms = t.elapsed().as_secs_f64() * 1000.0;

    let total_ms = t_total.elapsed().as_secs_f64() * 1000.0;
    Ok(RenderReport {
        input: source.path.display().to_string(),
        output: output.display().to_string(),
        source_width: meta.width,
        source_height: meta.height,
        output_width: plan.canvas_w,
        output_height: plan.canvas_h,
        source_megapixels: meta.width as f64 * meta.height as f64 / 1_000_000.0,
        output_megapixels: plan.canvas_w as f64 * plan.canvas_h as f64 / 1_000_000.0,
        surface: opts.surface,
        style: opts.style,
        hairline: opts.hairline,
        caption: opts.caption,
        plate: opts.plate,
        quality,
        icc_present: source.icc.is_some(),
        icc_description: source.icc.as_ref().map(|p: &IccProfile| p.description().to_string()),
        icc_bytes: source.icc.as_ref().map_or(0, |p| p.raw().len()),
        icc_preserved,
        exif_present: source.exif_app1.is_some(),
        exif_preserved,
        output_bytes: assembled.len() as u64,
        decode_ms,
        compose_ms,
        encode_ms,
        assemble_ms,
        write_ms,
        total_ms,
        peak_rss_mb: peak_rss_mb(),
    })
}

/// Read, render, encode and write one full-resolution framed JPEG.
pub fn render_file(input: &Path, output: &Path, opts: &FrameOptions, quality: u8) -> Result<RenderReport> {
    let t = Instant::now();
    let bytes = std::fs::read(input)?;
    let source = PhotoSource::from_bytes(input.to_path_buf(), &bytes)?;
    let mut report = render_bytes(&source, &bytes, output, opts, quality)?;
    report.total_ms = t.elapsed().as_secs_f64() * 1000.0;
    Ok(report)
}

/// Compare the essential EXIF fields between the source and the patched output,
/// while confirming that output dimension tags reflect the new canvas.
fn exif_equivalent(src_app1: &[u8], out_app1: &[u8], new_w: u32, new_h: u32) -> bool {
    let src = crate::exif_meta::parse_metadata(&crate::jpeg::JpegInfo { width: 0, height: 0, exif_app1: Some(src_app1.to_vec()), ..Default::default() });
    let out = crate::exif_meta::parse_metadata(&crate::jpeg::JpegInfo { width: new_w, height: new_h, exif_app1: Some(out_app1.to_vec()), ..Default::default() });
    if src.make != out.make
        || src.model != out.model
        || src.lens_model != out.lens_model
        || src.focal_length != out.focal_length
        || src.f_number != out.f_number
        || src.exposure_seconds != out.exposure_seconds
        || src.iso != out.iso
        || src.date_time_original != out.date_time_original
        || src.artist != out.artist
        || src.copyright != out.copyright
        || src.film_simulation != out.film_simulation
    {
        return false;
    }
    // Dimensions are patched in place when the source carried them; when the
    // source had no dimension tags there is nothing to keep in sync.
    if crate::exif_meta::exif_raw_dimensions(src_app1).is_some_and(|(w, h)| w != 0 && h != 0) {
        match crate::exif_meta::exif_raw_dimensions(out_app1).filter(|&(w, h)| w != 0 && h != 0) {
            Some((w, h)) if (w, h) == (new_w, new_h) => {}
            _ => return false,
        }
    }
    true
}

/// Resolve the output path for a photo inside an output directory.
pub fn default_output_path(out_dir: &Path, input: &Path, opts: &FrameOptions) -> PathBuf {
    out_dir.join(output_file_name(input, opts))
}
