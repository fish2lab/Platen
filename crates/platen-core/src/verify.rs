use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::exif_meta::{exif_raw_dimensions, parse_metadata};
use crate::icc::IccProfile;
use crate::image::{decode_jpeg_full, decode_jpeg_scaled_rgb, RgbImage};
use crate::jpeg;
use crate::layout::{FrameOptions, LayoutPlan};
use crate::render::export_plan;
use crate::source::{read_jpeg_head, PhotoSource};

/// Minimum PSNR of the photo window against the source pixels.
pub const PSNR_THRESHOLD_DB: f64 = 36.0;
/// Max per-channel deviation of the sampled mat from the expected surface colour.
const MAT_TOLERANCE: u8 = 4;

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

fn check(checks: &mut Vec<VerifyCheck>, name: &str, ok: bool, detail: String) {
    checks.push(VerifyCheck { name: name.into(), ok, detail });
}

/// Verify that an exported JPEG matches what Platen promises for `opts`:
/// framed canvas size, the colour policy's ICC bytes, carried metadata
/// segments, EXIF capture fields and dimension tags, the mat colour, and
/// (optionally) photo pixels at high fidelity.
pub fn verify_export(input: &Path, output: &Path, opts: &FrameOptions, check_pixels: bool) -> Result<VerifyReport> {
    let t0 = Instant::now();
    let source = PhotoSource::from_bytes(input.to_path_buf(), &read_jpeg_head(input)?)?;
    let out_bytes = std::fs::read(output)?;
    let out_info = jpeg::parse(&out_bytes)?;
    let in_info = &source.jpeg;
    let in_meta = &source.metadata;
    let out_meta = parse_metadata(&out_info);
    let color = source.export_color()?;
    let plan = export_plan(&source, opts)?;
    let mut checks = Vec::new();

    check(
        &mut checks,
        "dimensions",
        out_info.width == plan.canvas_w && out_info.height == plan.canvas_h,
        format!("output {}x{}, expected {}x{}", out_info.width, out_info.height, plan.canvas_w, plan.canvas_h),
    );

    let expected_icc = color.output_icc();
    check(
        &mut checks,
        "icc_profile_bytes",
        out_info.icc.as_deref() == expected_icc,
        format!(
            "{}; output {} ({} bytes)",
            color.describe(),
            icc_desc(out_info.icc.as_deref()),
            out_info.icc.as_ref().map_or(0, |v| v.len())
        ),
    );

    // Both sides are parsed with the same carry policy, so codestream-bound
    // and Platen-owned segments are already excluded from either list.
    let extras_ok = in_info.extra_segments == out_info.extra_segments;
    check(
        &mut checks,
        "extra_metadata_segments",
        extras_ok,
        if extras_ok {
            let dropped = if in_info.dropped_segments.is_empty() { String::new() } else { format!("; dropped by policy: {}", in_info.dropped_segments.join(", ")) };
            format!("{} APPn/COM segment(s) carried verbatim{dropped}", in_info.extra_segments.len())
        } else {
            format!("source carries {} segment(s), output {} — XMP/IPTC/FlashPix/COM not preserved", in_info.extra_segments.len(), out_info.extra_segments.len())
        },
    );

    let mut mismatches: Vec<String> = Vec::new();
    compare_meta("Make", &in_meta.make, &out_meta.make, &mut mismatches);
    compare_meta("Model", &in_meta.model, &out_meta.model, &mut mismatches);
    compare_meta("LensModel", &in_meta.lens_model, &out_meta.lens_model, &mut mismatches);
    compare_meta("FocalLength", &in_meta.focal_length.map(|v| format!("{v:.3}")), &out_meta.focal_length.map(|v| format!("{v:.3}")), &mut mismatches);
    compare_meta("FNumber", &in_meta.f_number.map(|v| format!("{v:.3}")), &out_meta.f_number.map(|v| format!("{v:.3}")), &mut mismatches);
    compare_meta("ExposureTime", &in_meta.exposure_seconds.map(|v| format!("{v:.6}")), &out_meta.exposure_seconds.map(|v| format!("{v:.6}")), &mut mismatches);
    compare_meta("ISO", &in_meta.iso, &out_meta.iso, &mut mismatches);
    compare_meta("DateTimeOriginal", &in_meta.date_time_original, &out_meta.date_time_original, &mut mismatches);
    compare_meta("Artist", &in_meta.artist, &out_meta.artist, &mut mismatches);
    compare_meta("Copyright", &in_meta.copyright, &out_meta.copyright, &mut mismatches);
    compare_meta("SerialNumber", &in_meta.serial, &out_meta.serial, &mut mismatches);
    compare_meta("FilmSimulation", &in_meta.film_simulation, &out_meta.film_simulation, &mut mismatches);
    // Export normalizes Orientation to 1 (pixels are rotated upright and the
    // dimension tags are rewritten); anything else would double-rotate viewers.
    if out_info.exif_app1.is_some() && out_meta.orientation != 1 {
        mismatches.push(format!("Orientation: expected 1 (normalized), source {} -> output {}", in_meta.orientation, out_meta.orientation));
    }
    if in_info.exif_app1.is_some() != out_info.exif_app1.is_some() {
        mismatches.push(format!("EXIF block present: source {} -> output {}", in_info.exif_app1.is_some(), out_info.exif_app1.is_some()));
    }
    check(
        &mut checks,
        "exif_capture_fields",
        mismatches.is_empty(),
        if mismatches.is_empty() { "all capture fields preserved".into() } else { mismatches.join("; ") },
    );

    let expected = (plan.canvas_w, plan.canvas_h);
    let (dim_ok, dim_detail) = match (in_info.exif_app1.as_deref().and_then(exif_raw_dimensions), out_info.exif_app1.as_deref().and_then(exif_raw_dimensions)) {
        (_, Some(d)) => (d == expected, format!("exif dimension tags -> {}x{} (expected {}x{})", d.0, d.1, expected.0, expected.1)),
        (Some(_), None) => (false, format!("exif dimension tags missing in output (expected {}x{})", expected.0, expected.1)),
        (None, None) => (true, "source had no exif dimension tags; output has none".into()),
    };
    check(&mut checks, "exif_dimension_tags", dim_ok, dim_detail);

    check(
        &mut checks,
        "fujifilm_makernote",
        in_meta.film_simulation == out_meta.film_simulation,
        match &out_meta.film_simulation {
            Some(f) => format!("film simulation: {f}"),
            None => "no maker note film simulation in source".into(),
        },
    );

    check(&mut checks, "jfif_density_300dpi", matches!(out_info.jfif_density, Some((1, 300, 300))), format!("{:?}", out_info.jfif_density));

    // Mat colour: sample the empty band between the canvas top and the photo
    // (keyline excluded) on a cheap 1/8-scale decode.
    let expected_bg = color.palette(opts.surface)?.background;
    let (mat_ok, mat_detail) = match mat_sample(&out_bytes, &plan) {
        Some(got) => {
            let ok = got.iter().zip(expected_bg).all(|(g, e)| g.abs_diff(e) <= MAT_TOLERANCE);
            (ok, format!("{} mat sampled {got:?}, expected {expected_bg:?} ±{MAT_TOLERANCE}", opts.surface.slug()))
        }
        None => (false, "could not sample the mat".into()),
    };
    check(&mut checks, "mat_surface_color", mat_ok, mat_detail);

    let mut psnr = None;
    if check_pixels {
        let in_bytes = std::fs::read(input)?;
        let src_px = PhotoSource::from_bytes(input.to_path_buf(), &in_bytes)?.decode_export_pixels(&in_bytes)?;
        let out_px = decode_jpeg_full(&out_bytes)?;
        let px = plan.photo.x.round() as u32;
        let py = plan.photo.y.round() as u32;
        let pw = src_px.width.min(plan.photo.w.round() as u32).min(out_px.width.saturating_sub(px));
        let ph = src_px.height.min(plan.photo.h.round() as u32).min(out_px.height.saturating_sub(py));
        let value = photo_region_psnr(&src_px, &out_px, px as usize, py as usize, pw as usize, ph as usize);
        check(&mut checks, "photo_region_psnr", value >= PSNR_THRESHOLD_DB, format!("{value:.2} dB (threshold {PSNR_THRESHOLD_DB} dB)"));
        psnr = Some(value);
    }

    Ok(VerifyReport {
        ok: checks.iter().all(|c| c.ok),
        input: input.display().to_string(),
        output: output.display().to_string(),
        input_dimensions: [in_info.width, in_info.height],
        output_dimensions: [out_info.width, out_info.height],
        expected_dimensions: [plan.canvas_w, plan.canvas_h],
        input_icc: in_info.icc.as_deref().map(|v| icc_desc(Some(v))),
        output_icc: out_info.icc.as_deref().map(|v| icc_desc(Some(v))),
        icc_bytes: in_info.icc.as_ref().map_or(0, |v| v.len()),
        pixel_psnr_db: psnr,
        verify_ms: t0.elapsed().as_secs_f64() * 1000.0,
        checks,
    })
}

/// Mean colour of the top mat band (between canvas top and keyline/photo),
/// horizontally inset, on a DCT-scaled decode.
fn mat_sample(out_bytes: &[u8], plan: &LayoutPlan) -> Option<[u8; 3]> {
    let (img, _) = decode_jpeg_scaled_rgb(out_bytes, (plan.canvas_w.max(plan.canvas_h) / 8).max(64)).ok()?;
    let sx = img.width as f32 / plan.canvas_w as f32;
    let sy = img.height as f32 / plan.canvas_h as f32;
    let band_bottom = plan.keyline.map_or(plan.photo.y, |k| k.y);
    let y0 = (band_bottom * 0.25 * sy).floor() as u32;
    let y1 = (band_bottom * 0.75 * sy).ceil() as u32;
    let x0 = (plan.photo.x * sx).ceil() as u32;
    let x1 = ((plan.photo.x + plan.photo.w) * sx).floor() as u32;
    mean_rgb(&img, x0, y0, x1.min(img.width), y1.min(img.height))
}

fn mean_rgb(img: &RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) -> Option<[u8; 3]> {
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mut sum = [0u64; 3];
    for y in y0..y1 {
        let row = &img.pixels[(y as usize * img.width as usize + x0 as usize) * 3..(y as usize * img.width as usize + x1 as usize) * 3];
        for px in row.as_chunks::<3>().0 {
            for c in 0..3 {
                sum[c] += px[c] as u64;
            }
        }
    }
    let n = ((x1 - x0) as u64) * ((y1 - y0) as u64);
    Some(sum.map(|s| ((s + n / 2) / n) as u8))
}

fn icc_desc(icc: Option<&[u8]>) -> String {
    icc.map(|v| IccProfile::from_bytes(v.to_vec()).description().to_string()).unwrap_or_else(|| "none".into())
}

fn compare_meta<T: PartialEq + std::fmt::Debug>(name: &str, a: &Option<T>, b: &Option<T>, out: &mut Vec<String>) {
    if a != b {
        out.push(format!("{name}: {a:?} -> {b:?}"));
    }
}

/// PSNR between a source RGB image and a cropped region of an exported RGB
/// image. An empty region yields 0 dB (a failure), never NaN.
pub fn photo_region_psnr(src: &RgbImage, out: &RgbImage, region_x: usize, region_y: usize, region_w: usize, region_h: usize) -> f64 {
    if region_w == 0 || region_h == 0 {
        return 0.0;
    }
    let mut sse = 0f64;
    for y in 0..region_h {
        let s_row = y * src.width as usize * 3;
        let o_row = ((region_y + y) * out.width as usize + region_x) * 3;
        let n = region_w * 3;
        sse += src.pixels[s_row..s_row + n].iter().zip(&out.pixels[o_row..o_row + n]).map(|(a, b)| (*a as f64 - *b as f64).powi(2)).sum::<f64>();
    }
    let mse = sse / (region_w as f64 * region_h as f64 * 3.0);
    if mse <= 1e-12 { 99.0 } else { 10.0 * (255.0f64 * 255.0 / mse).log10() }
}
