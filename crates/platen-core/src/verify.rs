use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::exif_meta::{exif_raw_dimensions, parse_metadata};
use crate::image::decode_jpeg_full;
use crate::jpeg;
use crate::layout::{build_layout, FrameOptions};
use crate::source::{read_jpeg_head, PhotoSource};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerifyCheck {
    pub name: String,
    pub ok: bool,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VerifyReport {
    pub ok: bool,
    pub input: String,
    pub output: String,
    pub input_dimensions: [u32; 2],
    pub output_dimensions: [u32; 2],
    pub expected_dimensions: [u32; 2],
    pub input_icc: Option<String>,
    pub output_icc: Option<String>,
    pub icc_bytes: usize,
    pub pixel_psnr_db: Option<f64>,
    pub verify_ms: f64,
    pub checks: Vec<VerifyCheck>,
}

/// Verify that an exported JPEG preserves the source's ICC profile bytes and
/// EXIF capture metadata, carries the framed canvas dimensions, and (optionally)
/// that the embedded photo region matches the source pixels at high fidelity.
pub fn verify_export(input: &Path, output: &Path, opts: &FrameOptions, check_pixels: bool) -> Result<VerifyReport> {
    let t0 = Instant::now();
    let in_head = read_jpeg_head(input)?;
    let out_head = read_jpeg_head(output)?;
    let in_info = jpeg::parse(&in_head)?;
    let out_info = jpeg::parse(&out_head)?;
    let in_meta = parse_metadata(&in_info);
    let out_meta = parse_metadata(&out_info);
    let mut expected_meta = in_meta.clone();
    let (ow, oh) = expected_meta.oriented_dimensions();
    expected_meta.width = ow;
    expected_meta.height = oh;
    expected_meta.orientation = 1;
    let plan = build_layout(&expected_meta, opts);
    let mut checks = Vec::new();

    let dims_ok = out_info.width == plan.canvas_w && out_info.height == plan.canvas_h;
    checks.push(VerifyCheck {
        name: "dimensions".into(),
        ok: dims_ok,
        detail: format!("output {}x{}, expected {}x{}", out_info.width, out_info.height, plan.canvas_w, plan.canvas_h),
    });

    let icc_ok = match (in_info.icc.as_deref(), out_info.icc.as_deref()) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    };
    checks.push(VerifyCheck {
        name: "icc_profile_bytes".into(),
        ok: icc_ok,
        detail: format!(
            "source {} ({} bytes), output {} ({} bytes)",
            in_meta_icc_desc(&in_info.icc),
            in_info.icc.as_ref().map_or(0, |v| v.len()),
            in_meta_icc_desc(&out_info.icc),
            out_info.icc.as_ref().map_or(0, |v| v.len())
        ),
    });

    // Compare preserved APPn/COM segments against the source, ignoring the one
    // Platen-owned COM segment that export appends (unless the source itself
    // already carried an identical comment).
    let platen_comment = (0xFEu8, crate::render::PLATEN_COMMENT.as_bytes().to_vec());
    let mut out_extras = out_info.extra_segments.clone();
    let src_platen = in_info.extra_segments.iter().filter(|s| **s == platen_comment).count();
    let out_platen = out_extras.iter().filter(|s| **s == platen_comment).count();
    if out_platen > src_platen {
        if let Some(pos) = out_extras.iter().position(|s| *s == platen_comment) {
            out_extras.remove(pos);
        }
    }
    let extras_ok = in_info.extra_segments == out_extras;
    checks.push(VerifyCheck {
        name: "extra_metadata_segments".into(),
        ok: extras_ok,
        detail: if extras_ok {
            format!("{} preserved APPn/COM segment(s)", in_info.extra_segments.len())
        } else {
            format!(
                "source {} segment(s), output {} segment(s) — XMP/IPTC/FlashPix/COM not preserved",
                in_info.extra_segments.len(),
                out_extras.len()
            )
        },
    });

    let mut mismatches: Vec<String> = Vec::new();
    compare_meta("Make", &in_meta.make, &out_meta.make, &mut mismatches);
    compare_meta("Model", &in_meta.model, &out_meta.model, &mut mismatches);
    compare_meta("LensModel", &in_meta.lens_model, &out_meta.lens_model, &mut mismatches);
    compare_meta("FocalLength", &in_meta.focal_length.map(|v| format!("{v:.3}")), &out_meta.focal_length.map(|v| format!("{v:.3}")), &mut mismatches);
    compare_meta("FNumber", &in_meta.f_number.map(|v| format!("{v:.3}")), &out_meta.f_number.map(|v| format!("{v:.3}")), &mut mismatches);
    compare_meta("ExposureTime", &in_meta.exposure_seconds.map(|v| format!("{v:.6}")), &out_meta.exposure_seconds.map(|v| format!("{v:.6}")), &mut mismatches);
    compare_meta("ISO", &in_meta.iso.map(|v| v.to_string()), &out_meta.iso.map(|v| v.to_string()), &mut mismatches);
    compare_meta("DateTimeOriginal", &in_meta.date_time_original, &out_meta.date_time_original, &mut mismatches);
    compare_meta("Artist", &in_meta.artist, &out_meta.artist, &mut mismatches);
    compare_meta("Copyright", &in_meta.copyright, &out_meta.copyright, &mut mismatches);
    compare_meta("SerialNumber", &in_meta.serial, &out_meta.serial, &mut mismatches);
    compare_meta("FilmSimulation", &in_meta.film_simulation, &out_meta.film_simulation, &mut mismatches);
    // Export normalizes Orientation to 1 (pixels are rotated upright and the
    // dimension tags are rewritten); anything else would double-rotate viewers.
    if out_meta.orientation != 1 {
        mismatches.push(format!("Orientation: expected 1 (normalized), source {} -> output {}", in_meta.orientation, out_meta.orientation));
    }
    checks.push(VerifyCheck {
        name: "exif_capture_fields".into(),
        ok: mismatches.is_empty(),
        detail: if mismatches.is_empty() { "all capture fields preserved".into() } else { mismatches.join("; ") },
    });

    // `exif_raw_dimensions` reports (0, 0) when the EXIF block carries no
    // pixel-dimension tags; the in-place patcher only rewrites tags that exist.
    let in_dim_tags = in_info.exif_app1.as_deref().and_then(exif_raw_dimensions).filter(|&(w, h)| w != 0 && h != 0);
    let out_dim_tags = out_info.exif_app1.as_deref().and_then(exif_raw_dimensions).filter(|&(w, h)| w != 0 && h != 0);
    let (dim_tags_ok, dim_tags_detail) = match (in_dim_tags, out_dim_tags) {
        (Some(_), Some((w, h))) => (
            (w, h) == (plan.canvas_w, plan.canvas_h),
            format!("exif dimension tags -> {w}x{h} (expected {}x{})", plan.canvas_w, plan.canvas_h),
        ),
        (Some(_), None) => (false, format!("exif dimension tags missing in output (expected {}x{})", plan.canvas_w, plan.canvas_h)),
        (None, None) => (true, "source had no exif dimension tags; output has none".into()),
        (None, Some((w, h))) => (
            (w, h) == (plan.canvas_w, plan.canvas_h),
            format!("output exif dimension tags -> {w}x{h} (source had none)"),
        ),
    };
    checks.push(VerifyCheck {
        name: "exif_dimension_tags".into(),
        ok: dim_tags_ok,
        detail: dim_tags_detail,
    });

    let makernote_ok = match (&in_meta.film_simulation, &out_meta.film_simulation) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    };
    checks.push(VerifyCheck {
        name: "fujifilm_makernote".into(),
        ok: makernote_ok,
        detail: match &out_meta.film_simulation {
            Some(f) => format!("film simulation: {f}"),
            None => "no maker note film simulation in source".into(),
        },
    });

    let density_ok = matches!(out_info.jfif_density, Some((1, 300, 300)));
    checks.push(VerifyCheck { name: "jfif_density_300dpi".into(), ok: density_ok, detail: format!("{:?}", out_info.jfif_density) });

    let mut psnr = None;
    if check_pixels {
        let in_bytes = std::fs::read(input)?;
        let out_bytes = std::fs::read(output)?;
        let src = PhotoSource::from_bytes(input.to_path_buf(), &in_bytes)?;
        let src_px = src.decode_full_oriented(&in_bytes)?;
        let out_px = decode_jpeg_full(&out_bytes)?;
        let px = plan.photo.x.round() as u32;
        let py = plan.photo.y.round() as u32;
        let pw = src_px.width.min(plan.photo.w.round() as u32).min(out_px.width.saturating_sub(px));
        let ph = src_px.height.min(plan.photo.h.round() as u32).min(out_px.height.saturating_sub(py));
        let value = photo_region_psnr(&src_px, &out_px, px as usize, py as usize, pw as usize, ph as usize);
        let ok = value >= 36.0;
        checks.push(VerifyCheck { name: "photo_region_psnr".into(), ok, detail: format!("{value:.2} dB (threshold 36 dB)") });
        psnr = Some(value);
    }

    let ok = checks.iter().all(|c| c.ok);
    Ok(VerifyReport {
        ok,
        input: input.display().to_string(),
        output: output.display().to_string(),
        input_dimensions: [in_info.width, in_info.height],
        output_dimensions: [out_info.width, out_info.height],
        expected_dimensions: [plan.canvas_w, plan.canvas_h],
        input_icc: in_info.icc.as_ref().map(|v| crate::icc::IccProfile::from_bytes(v.clone()).description().to_string()),
        output_icc: out_info.icc.as_ref().map(|v| crate::icc::IccProfile::from_bytes(v.clone()).description().to_string()),
        icc_bytes: in_info.icc.as_ref().map_or(0, |v| v.len()),
        pixel_psnr_db: psnr,
        verify_ms: t0.elapsed().as_secs_f64() * 1000.0,
        checks,
    })
}

fn in_meta_icc_desc(icc: &Option<Vec<u8>>) -> String {
    icc.as_ref().map(|v| crate::icc::IccProfile::from_bytes(v.clone()).description().to_string()).unwrap_or_else(|| "none".into())
}

fn compare_meta<T: PartialEq + std::fmt::Debug>(name: &str, a: &Option<T>, b: &Option<T>, out: &mut Vec<String>) {
    if a != b {
        out.push(format!("{name}: {a:?} -> {b:?}"));
    }
}

/// PSNR between a source RGB image and a cropped region of an exported RGB image.
/// Use `region_x/region_y` = 0 for full-image comparison.
pub fn photo_region_psnr(src: &crate::image::RgbImage, out: &crate::image::RgbImage, region_x: usize, region_y: usize, region_w: usize, region_h: usize) -> f64 {
    let mut sse = 0f64;
    for y in 0..region_h {
        let s_row = y * src.width as usize * 3;
        let o_row = ((region_y + y) * out.width as usize + region_x) * 3;
        let n = region_w * 3;
        for i in 0..n {
            let d = src.pixels[s_row + i] as f64 - out.pixels[o_row + i] as f64;
            sse += d * d;
        }
    }
    let mse = sse / (region_w as f64 * region_h as f64 * 3.0);
    if mse <= 1e-12 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() }
}
