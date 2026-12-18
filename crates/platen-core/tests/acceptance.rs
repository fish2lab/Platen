//! Regressions for defects found in the 2026-12 acceptance pass. Each test
//! pins the mechanism that broke, not just the symptom.

mod common;

use std::path::Path;

use lcms2::{CIExyY, CIExyYTRIPLE, Locale, Profile, Tag, TagSignature, ToneCurve, MLU};
use platen_core::exif_meta::{refresh_thumbnail, ThumbnailUpdate};
use platen_core::icc::{srgb_profile_bytes, IccProfile};
use platen_core::image::{apply_orientation, decode_jpeg_full, encode_jpeg, orient_into, RgbImage};
use platen_core::jpeg;
use platen_core::layout::{build_layout, FrameOptions, FrameStyle, MatSurface, MAX_JPEG_DIMENSION};
use platen_core::render::{export_plan, render_file, PLATEN_COMMENT};
use platen_core::source::{read_jpeg_head, PhotoSource};
use platen_core::verify::verify_export;
use platen_core::{ExportColor, PhotoMetadata};
use turbojpeg::Subsamp;

use common::{build_exif_app1, TempDir};

fn gradient(w: u32, h: u32) -> RgbImage {
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            px.extend_from_slice(&[(x * 255 / w.max(1)) as u8, (y * 255 / h.max(1)) as u8, ((x + y) % 256) as u8]);
        }
    }
    RgbImage::from_pixels(w, h, px).unwrap()
}

fn write_jpeg(path: &Path, img: &RgbImage, exif: Option<&[u8]>, icc: Option<&[u8]>, extras: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let encoded = encode_jpeg(&img.pixels, img.width, img.height, 95, Subsamp::None).unwrap();
    let bytes = jpeg::assemble_with_extras(&encoded, exif, icc, extras, 300, "").unwrap();
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn failed_checks(report: &platen_core::VerifyReport) -> Vec<String> {
    report.checks.iter().filter(|c| !c.ok).map(|c| format!("{}: {}", c.name, c.detail)).collect()
}

fn d65() -> CIExyY {
    CIExyY { x: 0.3127, y: 0.3290, Y: 1.0 }
}

fn srgb_primaries() -> CIExyYTRIPLE {
    CIExyYTRIPLE {
        Red: CIExyY { x: 0.64, y: 0.33, Y: 1.0 },
        Green: CIExyY { x: 0.30, y: 0.60, Y: 1.0 },
        Blue: CIExyY { x: 0.15, y: 0.06, Y: 1.0 },
    }
}

fn with_description(mut p: Profile, text: &str) -> Vec<u8> {
    let mut mlu = MLU::new(1);
    assert!(mlu.set_text(text, Locale::none()));
    assert!(p.write_tag(TagSignature::ProfileDescriptionTag, Tag::MLU(&mlu)));
    p.icc().unwrap()
}

/// APP14 "Adobe" declares the stored colour transform of the *source*
/// codestream; MPF indexes images by byte offset. Both must be dropped, and
/// verify must agree with the drop policy.
#[test]
fn codestream_bound_segments_are_dropped_not_copied() {
    let tmp = TempDir::new("platen-accept-app14");
    let input = tmp.path.join("in.jpg");
    let output = tmp.path.join("out.jpg");
    let adobe_rgb_transform = b"Adobe\x00\x64\x00\x00\x00\x00\x00".to_vec(); // transform 0 = RGB
    let mpf = b"MPF\0MM\0\x2a\0\0\0\x08\0\0\0\0\0\0".to_vec();
    let xmp = b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta/>".to_vec();
    let extras = vec![(0xEE, adobe_rgb_transform), (0xE2, mpf), (0xE1, xmp.clone())];
    write_jpeg(&input, &gradient(80, 60), None, None, &extras);

    let src = PhotoSource::from_path(&input).unwrap();
    assert_eq!(src.jpeg.extra_segments, vec![(0xE1, xmp.clone())]);
    assert_eq!(src.jpeg.dropped_segments.len(), 2);

    let report = render_file(&input, &output, &FrameOptions::default(), 92).unwrap();
    assert_eq!(report.dropped_segments.len(), 2);
    let out = std::fs::read(&output).unwrap();
    assert!(common::find_subslice(&out, b"\xFF\xEE\x00\x0EAdobe").is_none(), "APP14 Adobe leaked into the export");
    assert!(common::find_subslice(&out, b"MPF\0").is_none(), "MPF index leaked into the export");
    assert_eq!(jpeg::parse(&out).unwrap().extra_segments, vec![(0xE1, xmp)]);

    let v = verify_export(&input, &output, &FrameOptions::default(), true).unwrap();
    assert!(v.ok, "{:?}", failed_checks(&v));
}

/// Re-framing a Platen export must not stack "Framed with Platen" comments.
#[test]
fn platen_comment_is_not_duplicated_on_reframe() {
    let tmp = TempDir::new("platen-accept-reframe");
    let input = tmp.path.join("in.jpg");
    write_jpeg(&input, &gradient(64, 48), None, None, &[(0xFE, b"keep".to_vec())]);
    let once = tmp.path.join("once.jpg");
    let twice = tmp.path.join("twice.jpg");
    render_file(&input, &once, &FrameOptions::default(), 90).unwrap();
    render_file(&once, &twice, &FrameOptions::default(), 90).unwrap();
    let out = std::fs::read(&twice).unwrap();
    let mut n = 0;
    let mut rest = &out[..];
    while let Some(i) = common::find_subslice(rest, PLATEN_COMMENT.as_bytes()) {
        n += 1;
        rest = &rest[i + 1..];
    }
    assert_eq!(n, 1);
    assert_eq!(jpeg::parse(&out).unwrap().extra_segments, vec![(0xFE, b"keep".to_vec())]);
}

/// Gray JPEG + gray ICC used to fail with an lcms error in both preview and
/// export (sRGB mat colours cannot be encoded through a GRAY profile).
#[test]
fn gray_profile_sources_export_as_srgb() {
    let tmp = TempDir::new("platen-accept-gray");
    let gray_icc = Profile::new_gray(&d65(), &ToneCurve::new(2.2)).unwrap().icc().unwrap();
    assert_eq!(IccProfile::from_bytes(gray_icc.clone()).color_space(), platen_core::icc::IccColorSpace::Gray);

    let (w, h) = (90u32, 60u32);
    let gray: Vec<u8> = (0..w * h).map(|i| (i % w * 255 / w) as u8).collect();
    let mut c = turbojpeg::Compressor::new().unwrap();
    c.set_quality(95).unwrap();
    c.set_subsamp(Subsamp::Gray).unwrap();
    let enc = c
        .compress_to_vec(turbojpeg::Image { pixels: &gray[..], width: w as usize, pitch: w as usize, height: h as usize, format: turbojpeg::PixelFormat::GRAY })
        .unwrap();
    let input = tmp.path.join("gray.jpg");
    std::fs::write(&input, jpeg::assemble(&enc, None, Some(&gray_icc), 300, "").unwrap()).unwrap();

    let src = PhotoSource::from_path(&input).unwrap();
    assert_eq!(src.jpeg.components, 1);
    assert!(matches!(src.export_color().unwrap(), ExportColor::GrayToSrgb(_)));

    let bytes = std::fs::read(&input).unwrap();
    platen_core::display_image_from_bytes(&bytes, src.icc.as_ref(), 1, 64).expect("preview of a gray-ICC photo");

    let output = tmp.path.join("out.jpg");
    let report = render_file(&input, &output, &FrameOptions::default(), 95).expect("export of a gray-ICC photo");
    assert!(report.icc_preserved);
    let out_info = jpeg::parse(&std::fs::read(&output).unwrap()).unwrap();
    assert_eq!(out_info.icc.as_deref(), Some(srgb_profile_bytes()));
    assert!(IccProfile::from_bytes(out_info.icc.unwrap()).is_srgb());
    let v = verify_export(&input, &output, &FrameOptions::default(), true).unwrap();
    assert!(v.ok, "{:?}", failed_checks(&v));
}

#[test]
fn cmyk_sources_are_rejected_with_a_clear_reason() {
    let tmp = TempDir::new("platen-accept-cmyk");
    let (w, h) = (32usize, 24usize);
    let cmyk = vec![40u8; w * h * 4];
    let mut c = turbojpeg::Compressor::new().unwrap();
    c.set_subsamp(Subsamp::None).unwrap();
    let enc = c.compress_to_vec(turbojpeg::Image { pixels: &cmyk[..], width: w, pitch: w * 4, height: h, format: turbojpeg::PixelFormat::CMYK }).unwrap();
    let input = tmp.path.join("cmyk.jpg");
    std::fs::write(&input, &enc).unwrap();
    let src = PhotoSource::from_path(&input).unwrap(); // inspect still works
    assert_eq!(src.jpeg.components, 4);
    let err = render_file(&input, &tmp.path.join("o.jpg"), &FrameOptions::default(), 90).unwrap_err().to_string();
    assert!(err.contains("CMYK"), "{err}");
    let err = platen_core::display_image_from_bytes(&enc, None, 1, 64).unwrap_err().to_string();
    assert!(err.contains("CMYK"), "{err}");
}

/// A profile *named* sRGB but with a linear tone curve must not take the
/// pass-through shortcut; real sRGB / Display P3 must be classified correctly.
/// Also exercises the v4 `mluc` description parser (record layout lang,
/// country, length, offset).
#[test]
fn srgb_detection_is_colorimetric_not_by_name() {
    let linear = Profile::new_rgb(&d65(), &srgb_primaries(), &[&ToneCurve::new(1.0), &ToneCurve::new(1.0), &ToneCurve::new(1.0)]).unwrap();
    let fake = IccProfile::from_bytes(with_description(linear, "sRGB IEC61966-2.1"));
    assert_eq!(fake.description(), "sRGB IEC61966-2.1");
    assert!(!fake.is_srgb(), "a linear profile named sRGB must be converted, not passed through");
    let mid = fake.convert_srgb_to_self(&[[128, 128, 128]]).unwrap()[0];
    assert!(mid[0] < 70, "sRGB 128 should encode to ~55 in linear light, got {mid:?}");

    let real = IccProfile::from_bytes(with_description(Profile::new_srgb(), "Some vendor RGB"));
    assert!(real.is_srgb(), "colorimetric sRGB must be detected regardless of its name");

    let p3_path = Path::new("/System/Library/ColorSync/Profiles/Display P3.icc");
    if let Ok(raw) = std::fs::read(p3_path) {
        let p3 = IccProfile::from_bytes(raw);
        assert_eq!(p3.description(), "Display P3");
        assert!(!p3.is_srgb());
    }
}

/// `render x.jpg -o x.jpg` used to replace the original with the framed copy.
#[test]
fn export_refuses_to_overwrite_its_source() {
    let tmp = TempDir::new("platen-accept-self");
    let input = tmp.path.join("self.jpg");
    let original = write_jpeg(&input, &gradient(40, 30), None, None, &[]);
    let hard_link = tmp.path.join("linked.jpg");
    std::fs::hard_link(&input, &hard_link).unwrap();
    let mut aliases = vec![tmp.path.join(".").join("self.jpg"), hard_link];
    // Case variant: only an alias on a case-insensitive volume (APFS default).
    let upper = tmp.path.join("SELF.jpg");
    if upper.exists() {
        aliases.push(upper);
    }
    for alias in aliases {
        let err = render_file(&input, &alias, &FrameOptions::default(), 90).unwrap_err().to_string();
        assert!(err.contains("refusing to overwrite"), "{}: {err}", alias.display());
        assert_eq!(std::fs::read(&input).unwrap(), original);
    }
}

/// Writes go through a temp file + rename: no partial file under the final
/// name, no temp litter afterwards.
#[test]
fn export_writes_atomically_without_litter() {
    let tmp = TempDir::new("platen-accept-atomic");
    let input = tmp.path.join("in.jpg");
    write_jpeg(&input, &gradient(40, 30), None, None, &[]);
    let out_dir = tmp.path.join("out");
    render_file(&input, &out_dir.join("a.jpg"), &FrameOptions::default(), 90).unwrap();
    render_file(&input, &out_dir.join("a.jpg"), &FrameOptions::default(), 90).unwrap();
    let names: Vec<String> = std::fs::read_dir(&out_dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["a.jpg"]);
}

/// Mats were proportioned from canvas width at any aspect: a 38:1 stitch got
/// a canvas ~10× taller than the photo (3.4 GB RSS) before failing at encode.
#[test]
fn extreme_panoramas_get_bounded_mats_and_early_limit_errors() {
    let meta = |w, h| PhotoMetadata { width: w, height: h, orientation: 1, ..Default::default() };
    for style in FrameStyle::ALL {
        let opts = FrameOptions::new().with_style(style);
        let plan = build_layout(&meta(58_000, 1_500), &opts);
        assert!(plan.canvas_h < 1_500 * 3, "{style:?}: canvas {}x{} for a 1500 px tall photo", plan.canvas_w, plan.canvas_h);
        assert!(plan.canvas_w <= MAX_JPEG_DIMENSION);
        // Up to 3:1 the mat is unchanged (reference width == canvas width).
        let classic = build_layout(&meta(6_500, 2_400), &opts);
        assert_eq!(classic.unit, classic.canvas_w as f32 / 13600.0);
        // Continuity at the cap: 3:1 and just past it frame alike.
        let at_cap = build_layout(&meta(9_000, 3_000), &opts);
        let past = build_layout(&meta(9_030, 3_000), &opts);
        assert!((past.canvas_h as i64 - at_cap.canvas_h as i64).abs() <= 2);
    }

    // Header-only JPEG whose framed canvas exceeds JPEG limits: rejected by
    // planning, i.e. before any pixel buffer is allocated.
    let tmp = TempDir::new("platen-accept-pano");
    let (w, h) = (65_400u16, 1_000u16);
    let mut hdr = vec![0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08];
    hdr.extend_from_slice(&h.to_be_bytes());
    hdr.extend_from_slice(&w.to_be_bytes());
    hdr.extend_from_slice(&[3, 1, 0x11, 0, 2, 0x11, 0, 3, 0x11, 0, 0xFF, 0xD9]);
    let path = tmp.path.join("wide.jpg");
    std::fs::write(&path, &hdr).unwrap();
    let src = PhotoSource::from_path(&path).unwrap();
    let err = export_plan(&src, &FrameOptions::default()).unwrap_err().to_string();
    assert!(err.contains("65500"), "{err}");
}

/// The keyline gap was `round(wc·k) · u` with `u ∝ wc`: quadratic in canvas
/// width, so a 150 MP frame got a visibly wider gap than a 26 MP one.
#[test]
fn keyline_gap_is_resolution_independent() {
    for style in [FrameStyle::Colophon, FrameStyle::Museum] {
        let ratio = |w: u32, h: u32| {
            let p = build_layout(&PhotoMetadata { width: w, height: h, orientation: 1, ..Default::default() }, &FrameOptions::new().with_style(style));
            let k = p.keyline.unwrap();
            (p.photo.x - k.x) / p.canvas_w as f32
        };
        let small = ratio(6_240, 4_160);
        let large = ratio(14_204, 10_652);
        assert!((small - large).abs() < 1.5 / 7_000.0, "{style:?}: gap/width {small} vs {large}");
    }
}

/// The IFD1 thumbnail used to keep the unframed source preview, which
/// ImageIO's thumbnail API serves instead of decoding the export.
#[test]
fn exif_thumbnail_is_regenerated_in_place() {
    let tmp = TempDir::new("platen-accept-thumb");
    let (w, h) = (400u32, 300u32);
    let base_exif = build_exif_app1(w, h, 1, "Capture One Macintosh", 4, true);
    let options = FrameOptions::new().with_surface(MatSurface::DarkroomCharcoal);
    let render_with = |name: &str, exif: &[u8]| {
        let input = tmp.path.join(format!("{name}.jpg"));
        write_jpeg(&input, &gradient(w, h), Some(exif), None, &[]);
        let output = tmp.path.join(format!("{name}-out.jpg"));
        let report = render_file(&input, &output, &options, 92).unwrap();
        let info = jpeg::parse(&std::fs::read(&output).unwrap()).unwrap();
        (report, info)
    };
    let assert_framed_thumb = |info: &jpeg::JpegInfo, app1: &[u8]| {
        let thumb = ifd1_thumbnail(app1).expect("thumbnail still linked");
        let decoded = decode_jpeg_full(&thumb).unwrap();
        let canvas_aspect = info.width as f32 / info.height as f32;
        let thumb_aspect = decoded.width as f32 / decoded.height as f32;
        assert!((canvas_aspect - thumb_aspect).abs() < 0.02, "thumbnail {}x{} vs canvas {}x{}", decoded.width, decoded.height, info.width, info.height);
        // Top-left pixel is darkroom mat, not the source gradient.
        assert!(decoded.pixels[..3].iter().all(|&c| c < 40), "{:?}", &decoded.pixels[..3]);
    };

    // Trailing slot far too small for any JPEG (Capture One reserves ~1 KB
    // for panoramas): the APP1 grows to fit the new thumbnail.
    let tiny_trailing = with_ifd1_thumbnail(&base_exif, &[0xFF, 0xD8, 0xFF, 0xD9], &[]);
    let (report, info) = render_with("trailing", &tiny_trailing);
    assert_eq!(report.exif_thumbnail, Some(ThumbnailUpdate::Replaced));
    let out_exif = info.exif_app1.clone().unwrap();
    assert!(out_exif.len() > tiny_trailing.len());
    assert_framed_thumb(&info, &out_exif);

    // Slot followed by other data: written in place, APP1 length and the
    // trailing bytes untouched.
    let src_thumb = encode_jpeg(&gradient(160, 120).pixels, 160, 120, 90, Subsamp::Sub2x2).unwrap();
    let trailer = b"not-a-thumbnail-trailer-bytes".as_slice();
    let inner = with_ifd1_thumbnail(&base_exif, &src_thumb, trailer);
    let (report, info) = render_with("inner", &inner);
    assert_eq!(report.exif_thumbnail, Some(ThumbnailUpdate::Replaced));
    let out_exif = info.exif_app1.clone().unwrap();
    assert_eq!(out_exif.len(), inner.len(), "in-place slot must not change APP1 length");
    assert!(out_exif.ends_with(trailer));
    assert_framed_thumb(&info, &out_exif);

    // An inner slot too small for any JPEG unlinks IFD1 instead of keeping a stale preview.
    let mut tiny_inner = with_ifd1_thumbnail(&base_exif, &[0xFF, 0xD8, 0xFF, 0xD9], trailer);
    let before = tiny_inner.len();
    assert_eq!(refresh_thumbnail(&mut tiny_inner, |cap| (cap >= 64).then(Vec::new)), ThumbnailUpdate::Removed);
    assert_eq!(tiny_inner.len(), before);
    assert!(ifd1_thumbnail(&tiny_inner).is_none());
    // Growth is capped by the 64 KB segment limit.
    let mut capped = tiny_trailing.clone();
    assert_eq!(refresh_thumbnail(&mut capped, |cap| Some(vec![0; cap + 1])), ThumbnailUpdate::Removed);
    let mut filled = tiny_trailing.clone();
    assert_eq!(refresh_thumbnail(&mut filled, |cap| Some(vec![0; cap])), ThumbnailUpdate::Replaced);
    assert_eq!(filled.len(), platen_core::exif_meta::MAX_APP1_PAYLOAD);
    let mut none = build_exif_app1(w, h, 1, "x", 4, false);
    assert_eq!(refresh_thumbnail(&mut none, |_| unreachable!()), ThumbnailUpdate::Absent);
}

/// A 1 MiB head read that ends exactly on a segment boundary parsed "fine"
/// and silently lost every segment after the cut (here: the ICC profile).
#[test]
fn head_read_cut_on_segment_boundary_falls_back_to_full_file() {
    let tmp = TempDir::new("platen-accept-head");
    let img = gradient(64, 48);
    let enc = encode_jpeg(&img.pixels, 64, 48, 90, Subsamp::None).unwrap();
    let body = jpeg::scan_body(&enc).unwrap();
    // Split the codec body after SOF0 so ICC can follow it.
    let sof = common::find_subslice(body, &[0xFF, 0xC0]).unwrap();
    let sof_end = sof + 2 + u16::from_be_bytes([body[sof + 2], body[sof + 3]]) as usize;
    let (head_part, tail_part) = body.split_at(sof_end);
    let icc = Profile::new_srgb().icc().unwrap();

    let mut out = vec![0xFF, 0xD8];
    let target = 1024 * 1024 - head_part.len();
    let mut remaining = target - out.len();
    while remaining > 0 {
        // Each APP11 filler occupies payload + 4 bytes; never leave < 4 behind.
        let mut seg = remaining.min(65_537);
        if (1..4).contains(&(remaining - seg)) {
            seg -= 4;
        }
        out.extend_from_slice(&[0xFF, 0xEB]);
        out.extend_from_slice(&((seg - 2) as u16).to_be_bytes());
        out.extend(std::iter::repeat_n(b'f', seg - 4));
        remaining -= seg;
    }
    assert_eq!(out.len(), target);
    out.extend_from_slice(head_part);
    assert_eq!(out.len(), 1024 * 1024);
    let mut icc_seg = b"ICC_PROFILE\0\x01\x01".to_vec();
    icc_seg.extend_from_slice(&icc);
    out.extend_from_slice(&[0xFF, 0xE2]);
    out.extend_from_slice(&((icc_seg.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&icc_seg);
    out.extend_from_slice(tail_part);
    let path = tmp.path.join("big_header.jpg");
    std::fs::write(&path, &out).unwrap();

    assert!(!jpeg::parse(&out[..1024 * 1024]).unwrap().reached_scan);
    assert_eq!(read_jpeg_head(&path).unwrap().len(), out.len());
    assert_eq!(PhotoSource::from_path(&path).unwrap().icc.map(|p| p.raw().to_vec()), Some(icc));
}

/// orient_into's affine strides must match the EXIF definition for every
/// orientation, including odd sizes and 1-pixel edges.
#[test]
fn orientation_strides_match_reference_mapping() {
    fn reference(img: &RgbImage, o: u16) -> RgbImage {
        let (w, h) = (img.width as usize, img.height as usize);
        let (nw, nh) = if matches!(o, 5..=8) { (h, w) } else { (w, h) };
        let mut out = vec![0u8; nw * nh * 3];
        for dy in 0..nh {
            for dx in 0..nw {
                let (sx, sy) = match o {
                    2 => (w - 1 - dx, dy),
                    3 => (w - 1 - dx, h - 1 - dy),
                    4 => (dx, h - 1 - dy),
                    5 => (dy, dx),
                    6 => (dy, h - 1 - dx),
                    7 => (w - 1 - dy, h - 1 - dx),
                    8 => (w - 1 - dy, dx),
                    _ => (dx, dy),
                };
                out[(dy * nw + dx) * 3..][..3].copy_from_slice(&img.pixels[(sy * w + sx) * 3..][..3]);
            }
        }
        RgbImage::from_pixels(nw as u32, nh as u32, out).unwrap()
    }
    for (w, h) in [(7u32, 5u32), (1, 9), (9, 1), (1, 1), (16, 3)] {
        let img = gradient(w, h);
        for o in 0..=9u16 {
            let got = apply_orientation(img.clone(), o);
            let want = reference(&img, o);
            assert_eq!((got.width, got.height, &got.pixels), (want.width, want.height, &want.pixels), "{w}x{h} orientation {o}");
            // Into a padded destination (canvas window with a wider pitch).
            let pitch = (want.width as usize + 3) * 3;
            let mut dst = vec![0xAAu8; pitch * want.height as usize];
            orient_into(&img, o, &mut dst, pitch);
            for y in 0..want.height as usize {
                assert_eq!(&dst[y * pitch..y * pitch + want.width as usize * 3], &want.pixels[y * want.width as usize * 3..][..want.width as usize * 3]);
                assert!(dst[y * pitch + want.width as usize * 3..(y + 1) * pitch].iter().all(|&b| b == 0xAA), "wrote past the window");
            }
        }
    }
}

/// Style names used to include "题注", the caption toggle's label.
#[test]
fn style_labels_do_not_collide_with_the_caption_toggle() {
    let labels: Vec<&str> = FrameStyle::ALL.iter().map(|s| s.label()).collect();
    assert!(!labels.contains(&"题注"), "{labels:?}");
    let unique: std::collections::HashSet<_> = labels.iter().collect();
    assert_eq!(unique.len(), labels.len());
}

// -- EXIF IFD1 helpers -------------------------------------------------------

/// Append an IFD1 (JPEG thumbnail) to a little-endian EXIF APP1 built by
/// `build_exif_app1` and link it from IFD0.
/// Link an IFD1 JPEG thumbnail at the end of the TIFF, optionally followed by
/// unrelated `trailer` bytes.
fn with_ifd1_thumbnail(app1: &[u8], thumb: &[u8], trailer: &[u8]) -> Vec<u8> {
    let mut tiff = app1[6..].to_vec();
    let ifd0 = u32::from_le_bytes(tiff[4..8].try_into().unwrap()) as usize;
    let n0 = u16::from_le_bytes([tiff[ifd0], tiff[ifd0 + 1]]) as usize;
    let link = ifd0 + 2 + n0 * 12;
    let ifd1 = tiff.len();
    tiff[link..link + 4].copy_from_slice(&(ifd1 as u32).to_le_bytes());
    let entries: [(u16, u16, u32, u32); 3] = [(0x0103, 3, 1, 6), (0x0201, 4, 1, (ifd1 + 2 + 3 * 12 + 4) as u32), (0x0202, 4, 1, thumb.len() as u32)];
    tiff.extend_from_slice(&3u16.to_le_bytes());
    for (tag, typ, count, value) in entries {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&typ.to_le_bytes());
        tiff.extend_from_slice(&count.to_le_bytes());
        tiff.extend_from_slice(&value.to_le_bytes());
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(thumb);
    tiff.extend_from_slice(trailer);
    let mut out = b"Exif\0\0".to_vec();
    out.extend_from_slice(&tiff);
    out
}

fn ifd1_thumbnail(app1: &[u8]) -> Option<Vec<u8>> {
    let tiff = &app1[6..];
    let rd16 = |at: usize| u16::from_le_bytes([tiff[at], tiff[at + 1]]);
    let rd32 = |at: usize| u32::from_le_bytes(tiff[at..at + 4].try_into().unwrap());
    let ifd0 = rd32(4) as usize;
    let ifd1 = rd32(ifd0 + 2 + rd16(ifd0) as usize * 12) as usize;
    if ifd1 == 0 {
        return None;
    }
    let (mut off, mut len) = (0, 0);
    for i in 0..rd16(ifd1) as usize {
        let e = ifd1 + 2 + i * 12;
        match rd16(e) {
            0x0201 => off = rd32(e + 8) as usize,
            0x0202 => len = rd32(e + 8) as usize,
            _ => {}
        }
    }
    Some(tiff[off..off + len].to_vec())
}
