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

/// Decode a JPEG at reduced DCT scale, optionally orient it, resize it to
/// `target_long_edge`, and color-convert its pixels into sRGB for display.
pub fn display_image_from_bytes(data: &[u8], icc: Option<&IccProfile>, orientation: u16, target_long_edge: u32) -> Result<RgbImage> {
    let (decoded, _) = decode_jpeg_scaled_rgb(data, target_long_edge)?;
    let oriented = apply_orientation(decoded, orientation);
    let long = oriented.long_edge();
    let mut img = if target_long_edge > 0 && long != target_long_edge {
        let ratio = target_long_edge as f64 / long as f64;
        let w = ((oriented.width as f64 * ratio).round() as u32).max(1);
        let h = ((oriented.height as f64 * ratio).round() as u32).max(1);
        resize_rgb(&oriented, w, h, FilterType::Lanczos3)?
    } else {
        oriented
    };
    if let Some(profile) = icc {
        if !profile.is_srgb() {
            profile.convert_pixels_to_srgb(&mut img.pixels)?;
        }
    }
    Ok(img)
}

/// Compose an sRGB preview sheet. The same layout engine as the full export is
/// used, scaled so the sheet is `sheet_width` pixels wide (never upscaled).
pub fn render_preview(base_srgb: &RgbImage, meta: &PhotoMetadata, opts: &FrameOptions, sheet_width: u32) -> Result<RgbImage> {
    let sheet_width = sheet_width.max(2);
    let full = build_layout(meta, opts);
    let scale = (sheet_width as f32 / full.canvas_w as f32).min(1.0);
    let plan = full.scaled(scale);
    let pw = plan.photo.w.round().max(1.0) as u32;
    let ph = plan.photo.h.round().max(1.0) as u32;
    let photo = if base_srgb.width == pw && base_srgb.height == ph {
        base_srgb.clone()
    } else {
        resize_rgb(base_srgb, pw, ph, FilterType::Lanczos3)?
    };
    let p = opts.surface.palette();
    let palette = ResolvedPalette { background: p.background, ink: p.ink, muted: p.muted, hairline: p.hairline };
    compose_plan(&plan, &photo, palette, 1)
}

/// Fast filmstrip thumbnail in sRGB.
pub fn render_thumbnail(data: &[u8], icc: Option<&IccProfile>, orientation: u16) -> Result<RgbImage> {
    display_image_from_bytes(data, icc, orientation, THUMB_LONG_EDGE)
}
