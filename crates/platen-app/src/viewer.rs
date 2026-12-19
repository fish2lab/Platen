//! Full-window original-image viewer: zoom presets, decoding target and pan geometry.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::RenderImage;
use platen_core::{build_layout, FrameOptions, PhotoMetadata, PREVIEW_SHEET_WIDTH};

pub const VIEWER_BAR_H: f32 = 48.0;
pub const VIEWER_HINT_H: f32 = 28.0;
/// Longest edge decoded for the viewer. Keeps GPU textures well below the
/// Metal 16k limit while covering 100 MP (11648 px) at 100%.
pub const VIEWER_MAX_LONG_EDGE: u32 = 12_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ViewerZoom {
    /// Match the photo's on-screen size in the framed preview.
    Framed,
    Pct25,
    Pct50,
    Pct100,
    Pct200,
}

impl ViewerZoom {
    pub const ALL: [ViewerZoom; 5] = [
        ViewerZoom::Framed,
        ViewerZoom::Pct25,
        ViewerZoom::Pct50,
        ViewerZoom::Pct100,
        ViewerZoom::Pct200,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ViewerZoom::Framed => "装裱大小",
            ViewerZoom::Pct25 => "25%",
            ViewerZoom::Pct50 => "50%",
            ViewerZoom::Pct100 => "100%",
            ViewerZoom::Pct200 => "200%",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            ViewerZoom::Framed => "framed",
            ViewerZoom::Pct25 => "25",
            ViewerZoom::Pct50 => "50",
            ViewerZoom::Pct100 => "100",
            ViewerZoom::Pct200 => "200",
        }
    }

    pub fn percent(self) -> Option<f32> {
        match self {
            ViewerZoom::Framed => None,
            ViewerZoom::Pct25 => Some(0.25),
            ViewerZoom::Pct50 => Some(0.5),
            ViewerZoom::Pct100 => Some(1.0),
            ViewerZoom::Pct200 => Some(2.0),
        }
    }
}

pub struct ViewerImage {
    pub image: Arc<RenderImage>,
    /// Long edge actually decoded, used to decide whether a zoom change needs
    /// a higher-resolution decode.
    pub long_edge: u32,
}

pub struct ViewerState {
    pub path: PathBuf,
    pub file_name: String,
    pub orig_w: u32,
    pub orig_h: u32,
    pub zoom: ViewerZoom,
    pub pan_x: f32,
    pub pan_y: f32,
    pub dragging: bool,
    pub drag_last: Option<(f32, f32)>,
    pub image: Option<ViewerImage>,
    pub loading: bool,
    pub error: Option<String>,
}

impl ViewerState {
    pub fn reset_pan(&mut self) {
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.dragging = false;
        self.drag_last = None;
    }
}

/// Stage (viewport area below the toolbar and above the hint strip).
pub fn stage_size(viewport_w: f32, viewport_h: f32) -> (f32, f32) {
    (viewport_w.max(1.0), (viewport_h - VIEWER_BAR_H - VIEWER_HINT_H).max(120.0))
}

/// Logical width the photo occupies inside the framed preview, using the same
/// layout and canvas fit math as the main canvas.
pub fn framed_photo_width(meta: &PhotoMetadata, opts: &FrameOptions, avail_w: f32, avail_h: f32) -> f32 {
    let full = build_layout(meta, opts);
    let scale = (PREVIEW_SHEET_WIDTH as f32 / full.canvas_w.max(1) as f32).min(1.0);
    let sheet = full.scaled(scale);
    let canvas_scale = (avail_w / sheet.canvas_w.max(1) as f32)
        .min(avail_h / sheet.canvas_h.max(1) as f32)
        .max(0.01);
    (sheet.photo.w * canvas_scale).max(1.0)
}

/// Logical on-screen size of the photo for a zoom preset. Percent presets
/// map one image pixel to `percent` device pixels (Retina aware), so 100% is
/// true 1:1 at the pixel level.
pub fn display_size(orig_w: u32, orig_h: u32, zoom: ViewerZoom, scale_factor: f32, framed_photo_w: f32) -> (f32, f32) {
    let ow = orig_w.max(1) as f32;
    let oh = orig_h.max(1) as f32;
    match zoom {
        ViewerZoom::Framed => {
            let w = framed_photo_w.max(1.0);
            (w, (w * oh / ow).max(1.0))
        }
        _ => {
            let logical_zoom = zoom.percent().unwrap_or(1.0) / scale_factor.max(0.1);
            ((ow * logical_zoom).max(1.0), (oh * logical_zoom).max(1.0))
        }
    }
}

/// Decode long edge needed to display the image crisply at this zoom.
pub fn needed_long_edge(orig_w: u32, orig_h: u32, zoom: ViewerZoom, scale_factor: f32, framed_photo_w: f32) -> u32 {
    let ow = orig_w.max(1) as f64;
    let long = orig_w.max(orig_h).max(1) as f64;
    let sf = scale_factor.max(0.1) as f64;
    // Percent zoom maps one image pixel to `percent` device pixels, so the
    // scale factor cancels out of the decode target.
    let needed_f = match zoom {
        ViewerZoom::Framed => framed_photo_w.max(1.0) as f64 * sf * (long / ow),
        _ => long * zoom.percent().unwrap_or(1.0) as f64,
    };
    let needed = needed_f.ceil() as u32;
    let max_edge = orig_w.max(orig_h).clamp(1, VIEWER_MAX_LONG_EDGE);
    needed.clamp(64.min(max_edge), max_edge)
}

/// Keep the photo from being dragged past its own edges; center it when it is
/// smaller than the stage.
pub fn clamp_pan(pan_x: f32, pan_y: f32, disp_w: f32, disp_h: f32, stage_w: f32, stage_h: f32) -> (f32, f32) {
    let max_x = ((disp_w - stage_w) * 0.5).max(0.0);
    let max_y = ((disp_h - stage_h) * 0.5).max(0.0);
    (pan_x.clamp(-max_x, max_x), pan_y.clamp(-max_y, max_y))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_presets_cover_framed_and_percent_steps() {
        assert_eq!(ViewerZoom::Framed.label(), "装裱大小");
        assert_eq!(ViewerZoom::Framed.percent(), None);
        let pct: Vec<f32> = ViewerZoom::ALL.iter().filter_map(|z| z.percent()).collect();
        assert_eq!(pct, vec![0.25, 0.5, 1.0, 2.0]);
    }

    #[test]
    fn percent_zoom_maps_image_pixels_to_device_pixels() {
        let (w, h) = display_size(4000, 3000, ViewerZoom::Pct100, 2.0, 800.0);
        assert_eq!((w, h), (2000.0, 1500.0));
        let (w, h) = display_size(4000, 3000, ViewerZoom::Pct50, 2.0, 800.0);
        assert_eq!((w, h), (1000.0, 750.0));
        let (w, h) = display_size(4000, 3000, ViewerZoom::Pct25, 2.0, 800.0);
        assert_eq!((w, h), (500.0, 375.0));
        let (w, h) = display_size(4000, 3000, ViewerZoom::Pct200, 2.0, 800.0);
        assert_eq!((w, h), (4000.0, 3000.0));
        // 1x displays: 100% is half the logical size of a 2x Retina screen.
        assert_eq!(display_size(4000, 3000, ViewerZoom::Pct100, 1.0, 800.0), (4000.0, 3000.0));
    }

    #[test]
    fn framed_zoom_uses_framed_photo_width() {
        let (w, h) = display_size(6000, 4000, ViewerZoom::Framed, 2.0, 750.0);
        assert_eq!((w, h), (750.0, 500.0));
    }

    #[test]
    fn decode_target_follows_zoom_and_caps_at_source() {
        assert_eq!(needed_long_edge(6000, 4000, ViewerZoom::Pct100, 2.0, 800.0), 6000);
        assert_eq!(needed_long_edge(6000, 4000, ViewerZoom::Pct50, 2.0, 800.0), 3000);
        assert_eq!(needed_long_edge(6000, 4000, ViewerZoom::Pct25, 2.0, 800.0), 1500);
        assert_eq!(needed_long_edge(6000, 4000, ViewerZoom::Pct200, 2.0, 800.0), 6000);
        // Framed at 800 logical px on a 2x screen needs 1600 physical px.
        assert_eq!(needed_long_edge(6000, 4000, ViewerZoom::Framed, 2.0, 800.0), 1600);
        assert_eq!(needed_long_edge(20_000, 4000, ViewerZoom::Pct100, 1.0, 800.0), VIEWER_MAX_LONG_EDGE);
        assert_eq!(needed_long_edge(32, 24, ViewerZoom::Pct200, 2.0, 800.0), 32);
    }

    #[test]
    fn pan_is_centered_when_small_and_clamped_when_large() {
        assert_eq!(clamp_pan(40.0, -25.0, 400.0, 300.0, 800.0, 600.0), (0.0, 0.0));
        assert_eq!(clamp_pan(900.0, 900.0, 1200.0, 900.0, 800.0, 600.0), (200.0, 150.0));
        assert_eq!(clamp_pan(-900.0, -900.0, 1200.0, 900.0, 800.0, 600.0), (-200.0, -150.0));
    }

    #[test]
    fn framed_photo_width_tracks_layout_scale() {
        let meta = PhotoMetadata { width: 6000, height: 4000, orientation: 1, ..Default::default() };
        let opts = FrameOptions::default();
        let wide = framed_photo_width(&meta, &opts, 900.0, 700.0);
        let narrow = framed_photo_width(&meta, &opts, 600.0, 700.0);
        assert!(wide > 0.0 && wide < 900.0);
        assert!(narrow < wide);
    }

    #[test]
    fn stage_reserves_toolbar_and_hint() {
        let (w, h) = stage_size(1200.0, 800.0);
        assert_eq!(w, 1200.0);
        assert_eq!(h, 800.0 - VIEWER_BAR_H - VIEWER_HINT_H);
    }
}
