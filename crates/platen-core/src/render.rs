use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use fast_image_resize::{FilterType, ResizeAlg};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::exif_meta::{exif_raw_dimensions, parse_metadata, patch_exif_app1, refresh_thumbnail, ThumbnailUpdate};
use crate::icc::ResolvedPalette;
use crate::image::{encode_jpeg, resize_rgb_with, RgbImage};
use crate::jpeg::{self, JpegInfo};
use crate::layout::{build_layout, FrameOptions, FrameStyle, LayoutPlan, MatSurface, Rect, MAX_JPEG_DIMENSION};
use crate::source::PhotoSource;
use crate::typography::{draw_runs, draw_signature, TextColors};

pub const PLATEN_SOFTWARE: &str = "Platen 1.0";
pub const PLATEN_COMMENT: &str = "Framed with Platen 1.0";
pub const DEFAULT_DPI: u16 = 300;
pub const DEFAULT_QUALITY: u8 = 96;
/// Long edge of the regenerated EXIF (IFD1) thumbnail, as cameras write it.
const EXIF_THUMB_LONG_EDGE: u32 = 160;

/// Process peak resident set size in bytes (macOS reports bytes in ru_maxrss).
pub fn peak_rss_bytes() -> u64 {
    // SAFETY: getrusage only writes into the zeroed struct we pass.
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 { usage.ru_maxrss as u64 } else { 0 }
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
    /// Output carries exactly the ICC bytes the colour policy expects: the
    /// source profile verbatim, or sRGB for gray-profile sources.
    pub icc_preserved: bool,
    /// How samples and mats are encoded, e.g. `Adobe RGB (1998) (verbatim)`.
    pub export_color: String,
    pub exif_present: bool,
    pub exif_preserved: bool,
    pub exif_thumbnail: Option<ThumbnailUpdate>,
    /// Source segments intentionally not carried over (see `jpeg::codestream_bound_segment`).
    pub dropped_segments: Vec<String>,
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
    let x0 = x.max(0);
    let y0 = y.max(0);
    let x1 = x.saturating_add(w).min(canvas.width as i64);
    let y1 = y.saturating_add(h).min(canvas.height as i64);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let row: Vec<u8> = color.iter().copied().cycle().take((x1 - x0) as usize * 3).collect();
    let stride = canvas.pitch();
    for yy in y0..y1 {
        let at = yy as usize * stride + x0 as usize * 3;
        canvas.pixels[at..at + row.len()].copy_from_slice(&row);
    }
}

/// Integer photo window of a plan: (x, y, w, h).
fn photo_window(plan: &LayoutPlan) -> (u32, u32, u32, u32) {
    (plan.photo.x.round() as u32, plan.photo.y.round() as u32, plan.photo.w.round().max(1.0) as u32, plan.photo.h.round().max(1.0) as u32)
}

/// Allocate the canvas and paint the mat everywhere except the photo window,
/// which the caller fills (decoder or resized preview photo).
fn new_canvas(plan: &LayoutPlan, background: [u8; 3]) -> Result<RgbImage> {
    let (cw, ch) = (plan.canvas_w.max(1), plan.canvas_h.max(1));
    let (px, py, pw, ph) = photo_window(plan);
    if px + pw > cw || py + ph > ch {
        return Err(Error::InvalidInput(format!("photo window {pw}x{ph}+{px}+{py} exceeds canvas {cw}x{ch}")));
    }
    let mut canvas = RgbImage::new(cw, ch);
    let bg = |c: &mut RgbImage, x: u32, y: u32, w: u32, h: u32| fill_rect(c, x as i64, y as i64, w as i64, h as i64, background);
    bg(&mut canvas, 0, 0, cw, py);
    bg(&mut canvas, 0, py + ph, cw, ch - py - ph);
    bg(&mut canvas, 0, py, px, ph);
    bg(&mut canvas, px + pw, py, cw - px - pw, ph);
    Ok(canvas)
}

/// Byte offset of the photo window's first pixel inside the canvas buffer.
fn window_offset(canvas: &RgbImage, plan: &LayoutPlan) -> usize {
    let (px, py, _, _) = photo_window(plan);
    py as usize * canvas.pitch() + px as usize * 3
}

fn draw_keyline(canvas: &mut RgbImage, rect: &Rect, thickness: u32, color: [u8; 3]) {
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

/// Draw keyline / rule and caption text over a canvas whose photo window is filled.
fn decorate(canvas: &mut RgbImage, plan: &LayoutPlan, palette: ResolvedPalette, min_hairline: u32) -> Result<()> {
    let hairline_px = plan.hairline_width.round().max(min_hairline as f32) as u32;
    if let Some(k) = &plan.keyline {
        draw_keyline(canvas, k, hairline_px, palette.hairline);
    }
    if let Some(r) = &plan.rule {
        fill_rect(canvas, r.x.round() as i64, r.y.round() as i64, r.w.round() as i64, hairline_px as i64, palette.hairline);
    }
    let colors = TextColors { ink: palette.ink, muted: palette.muted };
    let (w, h) = (canvas.width, canvas.height);
    draw_runs(&mut canvas.pixels, w, h, &plan.runs, &colors)?;
    if let Some(sig) = &plan.signature {
        draw_signature(&mut canvas.pixels, w, h, sig, &colors)?;
    }
    Ok(())
}

/// Compose a complete framed image from a layout plan, a photo image that
/// matches the plan's rounded photo rect, and a resolved palette (previews).
pub fn compose_plan(plan: &LayoutPlan, photo: &RgbImage, palette: ResolvedPalette, min_hairline: u32) -> Result<RgbImage> {
    let (_, _, pw, ph) = photo_window(plan);
    if photo.width != pw || photo.height != ph {
        return Err(Error::InvalidInput(format!("photo pixels {}x{} do not match layout rect {pw}x{ph}", photo.width, photo.height)));
    }
    let mut canvas = new_canvas(plan, palette.background)?;
    let at = window_offset(&canvas, plan);
    let pitch = canvas.pitch();
    for (y, src) in photo.pixels.chunks_exact(photo.pitch()).enumerate() {
        let d = at + y * pitch;
        canvas.pixels[d..d + src.len()].copy_from_slice(src);
    }
    decorate(&mut canvas, plan, palette, min_hairline)?;
    Ok(canvas)
}

/// Default output file name for a photo: `<stem>__<surface>__<style>[-plain].jpg`.
pub fn output_file_name(input: &Path, opts: &FrameOptions) -> String {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
    let suffix = if opts.hairline { "" } else { "-plain" };
    format!("{stem}__{}__{}{suffix}.jpg", opts.surface.slug(), opts.style.slug())
}

/// Resolve the output path for a photo inside an output directory.
pub fn default_output_path(out_dir: &Path, input: &Path, opts: &FrameOptions) -> PathBuf {
    out_dir.join(output_file_name(input, opts))
}

/// Layout for a photo in display orientation; errors before any pixel work if
/// the framed canvas cannot be encoded as JPEG.
pub fn export_plan(source: &PhotoSource, opts: &FrameOptions) -> Result<LayoutPlan> {
    let (w, h) = source.display_size();
    let mut meta = source.metadata.clone();
    meta.width = w;
    meta.height = h;
    meta.orientation = 1;
    let plan = build_layout(&meta, opts);
    if plan.canvas_w > MAX_JPEG_DIMENSION || plan.canvas_h > MAX_JPEG_DIMENSION {
        return Err(Error::Unsupported {
            path: source.path.clone(),
            reason: format!("framed canvas would be {}x{}, beyond JPEG's {MAX_JPEG_DIMENSION} px limit", plan.canvas_w, plan.canvas_h),
        });
    }
    Ok(plan)
}

/// Render an in-memory JPEG (already read from disk) to a framed full-resolution file.
pub fn render_bytes(source: &PhotoSource, jpeg_bytes: &[u8], output: &Path, opts: &FrameOptions, quality: u8) -> Result<RenderReport> {
    let opts = opts.clone().sanitized();
    let t_total = Instant::now();
    if same_file(&source.path, output) {
        return Err(Error::InvalidInput(format!("refusing to overwrite the source photo {}", output.display())));
    }
    let color = source.export_color()?;
    let plan = export_plan(source, &opts)?;
    let palette = color.palette(opts.surface)?;

    // Decode straight into the canvas' photo window: no separate full-size
    // photo buffer, no copy (≈ −300 MB peak for a 100 MP source).
    let t = Instant::now();
    let mut canvas = new_canvas(&plan, palette.background)?;
    let at = window_offset(&canvas, &plan);
    let pitch = canvas.pitch();
    source.decode_export_into(jpeg_bytes, &color, &mut canvas.pixels[at..], pitch)?;
    let decode_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    decorate(&mut canvas, &plan, palette, 2)?;
    let compose_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    let encoded = encode_jpeg(&canvas.pixels, plan.canvas_w, plan.canvas_h, quality, turbojpeg::Subsamp::None)?;
    let encode_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    let mut exif_thumbnail = None;
    let patched_exif = source.exif_app1.as_ref().map(|app1| {
        let mut patched = patch_exif_app1(app1, plan.canvas_w, plan.canvas_h, PLATEN_SOFTWARE);
        exif_thumbnail = Some(refresh_thumbnail(&mut patched, |cap| exif_thumbnail_jpeg(&canvas, cap)));
        patched
    });
    drop(canvas);
    let output_icc = color.output_icc();
    let assembled = jpeg::assemble_with_extras(&encoded, patched_exif.as_deref(), output_icc, &source.jpeg.extra_segments, DEFAULT_DPI, PLATEN_COMMENT)?;
    drop(encoded);

    // Verify container-level metadata on the assembled stream.
    let out_info = jpeg::parse(&assembled)?;
    let icc_preserved = out_info.icc.as_deref() == output_icc;
    let exif_preserved = match (source.exif_app1.as_ref(), out_info.exif_app1.as_deref()) {
        (Some(src), Some(out)) => exif_equivalent(src, out, plan.canvas_w, plan.canvas_h),
        (None, None) => true,
        _ => false,
    };
    let assemble_ms = t.elapsed().as_secs_f64() * 1000.0;

    let t = Instant::now();
    write_atomic(output, &assembled)?;
    let write_ms = t.elapsed().as_secs_f64() * 1000.0;

    let (sw, sh) = source.display_size();
    Ok(RenderReport {
        input: source.path.display().to_string(),
        output: output.display().to_string(),
        source_width: sw,
        source_height: sh,
        output_width: plan.canvas_w,
        output_height: plan.canvas_h,
        source_megapixels: sw as f64 * sh as f64 / 1_000_000.0,
        output_megapixels: plan.canvas_w as f64 * plan.canvas_h as f64 / 1_000_000.0,
        surface: opts.surface,
        style: opts.style,
        hairline: opts.hairline,
        caption: opts.caption,
        plate: opts.plate,
        quality,
        icc_present: source.icc.is_some(),
        icc_description: source.icc.as_ref().map(|p| p.description().to_string()),
        icc_bytes: source.icc.as_ref().map_or(0, |p| p.raw().len()),
        icc_preserved,
        export_color: color.describe(),
        exif_present: source.exif_app1.is_some(),
        exif_preserved,
        exif_thumbnail,
        dropped_segments: source.jpeg.dropped_segments.clone(),
        output_bytes: assembled.len() as u64,
        decode_ms,
        compose_ms,
        encode_ms,
        assemble_ms,
        write_ms,
        total_ms: t_total.elapsed().as_secs_f64() * 1000.0,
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

/// Downscale the framed canvas into a baseline JPEG that fits `capacity`
/// bytes (APP segments stripped, as EXIF thumbnails carry none).
fn exif_thumbnail_jpeg(canvas: &RgbImage, capacity: usize) -> Option<Vec<u8>> {
    let scale = EXIF_THUMB_LONG_EDGE as f64 / canvas.long_edge().max(1) as f64;
    let tw = ((canvas.width as f64 * scale).round() as u32).clamp(1, canvas.width);
    let th = ((canvas.height as f64 * scale).round() as u32).clamp(1, canvas.height);
    // Supersampling reads a few hundred thousand canvas pixels instead of all
    // 150 M; at 160 px the result is indistinguishable from a full convolution.
    let small = resize_rgb_with(canvas, tw, th, ResizeAlg::SuperSampling(FilterType::Lanczos3, 4)).ok()?;
    let mut compressor = turbojpeg::Compressor::new().ok()?;
    compressor.set_subsamp(turbojpeg::Subsamp::Sub2x2).ok()?;
    // Optimized Huffman tables save ~300 B of DHT, which matters for the
    // ~1 KB in-place slots some exporters reserve.
    compressor.set_optimize(true).ok()?;
    for q in [85, 72, 60, 45, 30, 15] {
        compressor.set_quality(q).ok()?;
        let img = turbojpeg::Image { pixels: small.pixels.as_slice(), width: tw as usize, height: th as usize, pitch: tw as usize * 3, format: turbojpeg::PixelFormat::RGB };
        let enc = compressor.compress_to_vec(img).ok()?;
        let body = jpeg::scan_body(&enc).ok()?;
        if body.len() + 2 <= capacity {
            let mut out = Vec::with_capacity(body.len() + 2);
            out.extend_from_slice(&[0xFF, 0xD8]);
            out.extend_from_slice(body);
            return Some(out);
        }
    }
    None
}

/// Write via a sibling temp file + rename, so an interrupted export never
/// leaves a truncated JPEG under the final name (and readers see old or new).
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().ok_or_else(|| Error::InvalidInput(format!("output path {} has no file name", path.display())))?;
    let tmp = dir.join(format!(".{}.{}-{}.platen-tmp", name.to_string_lossy(), std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let result = std::fs::File::create(&tmp).and_then(|mut f| f.write_all(bytes)).and_then(|_| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(result?)
}

/// True when both paths name the same existing file (hard links, case
/// variants on case-insensitive volumes and `./x` vs `x` included).
pub fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(x), Ok(y)) = (std::fs::metadata(a), std::fs::metadata(b)) {
            return x.dev() == y.dev() && x.ino() == y.ino();
        }
        false
    }
    #[cfg(not(unix))]
    {
        matches!((a.canonicalize(), b.canonicalize()), (Ok(x), Ok(y)) if x == y)
    }
}

/// Compare the essential EXIF fields between the source and the patched output,
/// while confirming that output dimension tags reflect the new canvas.
fn exif_equivalent(src_app1: &[u8], out_app1: &[u8], new_w: u32, new_h: u32) -> bool {
    let read = |app1: &[u8]| parse_metadata(&JpegInfo { exif_app1: Some(app1.to_vec()), ..Default::default() });
    let (src, out) = (read(src_app1), read(out_app1));
    let same = src.make == out.make
        && src.model == out.model
        && src.lens_model == out.lens_model
        && src.focal_length == out.focal_length
        && src.f_number == out.f_number
        && src.exposure_seconds == out.exposure_seconds
        && src.iso == out.iso
        && src.date_time_original == out.date_time_original
        && src.artist == out.artist
        && src.copyright == out.copyright
        && src.film_simulation == out.film_simulation;
    // Dimension tags are patched in place when the source carried them.
    same && (exif_raw_dimensions(src_app1).is_none() || exif_raw_dimensions(out_app1) == Some((new_w, new_h)))
}
