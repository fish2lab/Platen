use fast_image_resize::FilterType;

use crate::error::Result;
use crate::exif_meta::PhotoMetadata;
use crate::icc::{IccProfile, ResolvedPalette};
use crate::image::{apply_orientation, decode_jpeg_scaled_rgb, resize_rgb, RgbImage};
use crate::layout::{build_layout, FrameOptions};
use crate::render::compose_plan;

/// Long edge of the photo pixel buffer used for live UI previews.
pub const DISPLAY_BASE_LONG_EDGE: u32 = 2400;
/// Width of a composed in-app preview sheet. At 2x Retina this is close to 1:1
/// with the on-screen canvas, keeping caption type legible.
pub const PREVIEW_SHEET_WIDTH: u32 = 2000;
/// Filmstrip thumbnail long edge.
pub const THUMB_LONG_EDGE: u32 = 256;

/// Decode a JPEG at reduced DCT scale, orient it, resize it to
/// `target_long_edge`, and color-convert its pixels into sRGB for display.
/// RGB and gray ICC profiles are honoured; untagged pixels are taken as sRGB.
pub fn display_image_from_bytes(data: &[u8], icc: Option<&IccProfile>, orientation: u16, target_long_edge: u32) -> Result<RgbImage> {
    let (decoded, _) = decode_jpeg_scaled_rgb(data, target_long_edge)?;
    let oriented = apply_orientation(decoded, orientation);
    let long = oriented.long_edge();
    let mut img = if target_long_edge > 0 && long > target_long_edge {
        let ratio = target_long_edge as f64 / long as f64;
        let w = ((oriented.width as f64 * ratio).round() as u32).max(1);
        let h = ((oriented.height as f64 * ratio).round() as u32).max(1);
        resize_rgb(&oriented, w, h, FilterType::Lanczos3)?
    } else {
        oriented
    };
    if let Some(profile) = icc {
        profile.convert_pixels_to_srgb(&mut img.pixels)?;
    }
    Ok(img)
}

/// Compose an sRGB preview sheet. The same layout engine as the full export is
/// used, scaled so the sheet is `sheet_width` pixels wide (never upscaled).
/// `meta` describes the source as stored (orientation applied by the layout).
pub fn render_preview(base_srgb: &RgbImage, meta: &PhotoMetadata, opts: &FrameOptions, sheet_width: u32) -> Result<RgbImage> {
    let sheet_width = sheet_width.max(2);
    let full = build_layout(meta, opts);
    let scale = (sheet_width as f32 / full.canvas_w as f32).min(1.0);
    let plan = full.scaled(scale);
    let pw = plan.photo.w.round().max(1.0) as u32;
    let ph = plan.photo.h.round().max(1.0) as u32;
    let photo = resize_rgb(base_srgb, pw, ph, FilterType::Lanczos3)?;
    let p = opts.surface.palette();
    let palette = ResolvedPalette { background: p.background, ink: p.ink, muted: p.muted, hairline: p.hairline };
    compose_plan(&plan, &photo, palette, 1)
}

/// Compose an empty framed sheet (mat, keyline, captions, signature) with a
/// neutral placeholder tile where the photo will appear. Used as the
/// zero-latency first paint while the thumbnail or preview decodes.
pub fn render_placeholder_preview(meta: &PhotoMetadata, opts: &FrameOptions, sheet_width: u32) -> Result<RgbImage> {
    let sheet_width = sheet_width.max(2);
    let full = build_layout(meta, opts);
    let scale = (sheet_width as f32 / full.canvas_w as f32).min(1.0);
    let plan = full.scaled(scale);
    let pw = plan.photo.w.round().max(1.0) as u32;
    let ph = plan.photo.h.round().max(1.0) as u32;
    let p = opts.surface.palette();
    let palette = ResolvedPalette { background: p.background, ink: p.ink, muted: p.muted, hairline: p.hairline };
    let mix = |a: u8, b: u8| ((a as u16 * 90 + b as u16 * 10 + 50) / 100) as u8;
    let tile = [mix(p.background[0], p.ink[0]), mix(p.background[1], p.ink[1]), mix(p.background[2], p.ink[2])];
    let mut photo = RgbImage::new(pw, ph);
    for px in photo.pixels.as_chunks_mut::<3>().0 {
        *px = tile;
    }
    compose_plan(&plan, &photo, palette, 1)
}

/// Fast filmstrip thumbnail in sRGB.
pub fn render_thumbnail(data: &[u8], icc: Option<&IccProfile>, orientation: u16) -> Result<RgbImage> {
    display_image_from_bytes(data, icc, orientation, THUMB_LONG_EDGE)
}
