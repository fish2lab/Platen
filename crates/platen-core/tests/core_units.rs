mod common;

use std::collections::HashSet;
use std::path::PathBuf;

use platen_core::batch::{plan_jobs, variant_specs};
use platen_core::exif_meta::{
    exif_raw_dimensions, format_number, month_name, parse_metadata, patch_exif_app1,
    read_metadata_from_parts, PhotoMetadata,
};
use platen_core::icc::{resolve_palette, IccProfile};
use platen_core::image::{
    apply_orientation, decode_jpeg_full, encode_jpeg, RgbImage,
};
use platen_core::jpeg::{self, JpegInfo};
use platen_core::layout::{
    build_layout, ColorRole, FontRole, FrameOptions, FrameStyle, LayoutPlan, MatSurface,
    Signature, SignaturePlatform, SignatureTone,
};
use platen_core::preview::{
    display_image_from_bytes, render_placeholder_preview, render_preview, render_thumbnail,
};
use platen_core::render::{
    output_file_name, render_bytes, render_file, PLATEN_SOFTWARE,
};
use platen_core::source::PhotoSource;
use platen_core::verify::verify_export;

use common::{build_exif_app1, fake_icc, fuji_makernote, TempDir};

fn gradient_rgb(w: u32, h: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            px.push(((x * 255 / w.max(1)) as u8).wrapping_add(20));
            px.push(((y * 255 / h.max(1)) as u8).wrapping_add(30));
            px.push((((x + y) * 127 / (w + h).max(1)) as u8).wrapping_add(60));
        }
    }
    px
}

fn seg(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.push(0xFF);
    out.push(marker);
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(payload);
}

fn minimal_jpeg_header(w: u16, h: u16, components: u8, precision: u8) -> Vec<u8> {
    let mut out = vec![0xFF, 0xD8];
    seg(&mut out, 0xE0, &jpeg::jfif_payload(300));
    let mut sof = vec![precision];
    sof.extend_from_slice(&h.to_be_bytes());
    sof.extend_from_slice(&w.to_be_bytes());
    sof.push(components);
    sof.extend_from_slice(&[1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
    seg(&mut out, 0xC0, &sof);
    // Start of scan terminates header parsing.
    out.extend_from_slice(&[0xFF, 0xDA, 0, 2]);
    out
}

fn sample_meta(w: u32, h: u32) -> PhotoMetadata {
    PhotoMetadata {
        width: w,
        height: h,
        orientation: 1,
        make: Some("FUJIFILM".into()),
        model: Some("GFX100S".into()),
        lens_make: Some("FUJIFILM".into()),
        lens_model: Some("GF55mmF1.7 R WR".into()),
        focal_length: Some(55.0),
        focal_length_35mm: Some(44),
        f_number: Some(1.7),
        exposure_time: Some("1/125".into()),
        exposure_seconds: Some(1.0 / 125.0),
        iso: Some(400),
        exposure_bias: Some(-0.3),
        date_time_original: Some("2026:11:01 16:25:00".into()),
        film_simulation: Some("CLASSIC CHROME".into()),
        ..Default::default()
    }
}

fn assert_plan_equal(a: &LayoutPlan, b: &LayoutPlan) {
    assert_eq!(a.canvas_w, b.canvas_w);
    assert_eq!(a.canvas_h, b.canvas_h);
    assert_eq!(a.photo, b.photo);
    assert_eq!(a.keyline, b.keyline);
    assert_eq!(a.rule, b.rule);
    assert_eq!(a.hairline_width, b.hairline_width);
    assert_eq!(a.runs, b.runs);
    assert_eq!(a.style, b.style);
    assert_eq!(a.surface, b.surface);
    assert_eq!(a.unit, b.unit);
}

fn assert_plan_geometry_equal(a: &LayoutPlan, b: &LayoutPlan) {
    assert_eq!(a.canvas_w, b.canvas_w);
    assert_eq!(a.canvas_h, b.canvas_h);
    assert_eq!(a.photo, b.photo);
    assert_eq!(a.keyline, b.keyline);
    assert_eq!(a.rule, b.rule);
    assert_eq!(a.hairline_width, b.hairline_width);
    assert_eq!(a.runs, b.runs);
    assert_eq!(a.unit, b.unit);
}

// ---------------------------------------------------------------------------
// JPEG marker parsing / assembly
// ---------------------------------------------------------------------------

#[test]
fn jpeg_parse_and_assemble_round_trip() {
    let rgb = gradient_rgb(64, 48);
    let encoded = encode_jpeg(&rgb, 64, 48, 90, turbojpeg::Subsamp::None).expect("encode");
    let exif = build_exif_app1(64, 48, 1, "OldCam 1.00", 4, true);
    let icc = fake_icc("sRGB IEC61966-2.1");

    // scan_body strips the APP0 emitted by the codec and starts at the first
    // non-APP/COM marker (normally DQT).
    let body = jpeg::scan_body(&encoded).expect("scan_body");
    assert_eq!(body[0], 0xFF);
    assert!(
        !matches!(body[1], 0xE0..=0xEF | 0xFE | 0xD8),
        "scan_body should skip APP/COM segments and SOI, got marker 0x{:02X}",
        body[1]
    );
    assert_eq!(body[1], 0xDB, "expected DQT at start of scan body");

    let assembled = jpeg::assemble(&encoded, Some(&exif), Some(&icc), 300, "hello platen")
        .expect("assemble");
    assert_eq!(&assembled[..2], &[0xFF, 0xD8]);
    let info = jpeg::parse(&assembled).expect("parse assembled");
    assert_eq!((info.width, info.height), (64, 48));
    assert_eq!(info.components, 3);
    assert_eq!(info.precision, 8);
    assert_eq!(info.exif_app1.as_deref(), Some(exif.as_slice()));
    assert_eq!(info.icc.as_deref(), Some(icc.as_slice()));
    assert_eq!(info.icc_chunks, 1);
    assert_eq!(info.jfif_density, Some((1, 300, 300)));
    assert!(
        common::find_subslice(&assembled, b"hello platen").is_some(),
        "COM segment payload should be present"
    );

    // The assembled stream still decodes to the same dimensions.
    let decoded = decode_jpeg_full(&assembled).expect("decode assembled");
    assert_eq!((decoded.width, decoded.height), (64, 48));

    // Chunked ICC: > 2 chunks of 65519 bytes must reassemble byte-for-byte.
    let big_icc: Vec<u8> = (0..140_000usize).map(|i| (i * 31 % 251) as u8).collect();
    let assembled_big = jpeg::assemble(&encoded, None, Some(&big_icc), 240, "").expect("assemble big icc");
    let info_big = jpeg::parse(&assembled_big).expect("parse big icc");
    assert_eq!(info_big.icc_chunks, 3);
    assert_eq!(info_big.icc.as_deref(), Some(big_icc.as_slice()));
    assert_eq!(info_big.jfif_density, Some((1, 240, 240)));
    assert!(info_big.exif_app1.is_none());

    // No EXIF / no ICC / no comment round-trips as absent.
    let assembled_plain = jpeg::assemble(&encoded, None, None, 300, "").expect("assemble plain");
    let info_plain = jpeg::parse(&assembled_plain).expect("parse plain");
    assert!(info_plain.exif_app1.is_none());
    assert!(info_plain.icc.is_none());
    assert_eq!(info_plain.icc_chunks, 0);
    assert_eq!((info_plain.width, info_plain.height), (64, 48));

    // EXIF > 64 KiB is rejected rather than truncated or panicking.
    let too_big = vec![0u8; 65_534];
    assert!(jpeg::assemble(&encoded, Some(&too_big), None, 300, "").is_err());
    // Exactly 65_533 bytes is the maximum accepted EXIF segment.
    let max_exif = build_exif_app1(64, 48, 1, "OldCam 1.00", 4, true);
    let mut padded_exif = max_exif.clone();
    padded_exif.resize(65_533, 0);
    let assembled_max = jpeg::assemble(&encoded, Some(&padded_exif), None, 300, "").expect("assemble max exif");
    let info_max = jpeg::parse(&assembled_max).expect("parse max exif");
    assert_eq!(info_max.exif_app1.as_deref(), Some(padded_exif.as_slice()));

    // assemble / scan_body reject non-JPEG input with Err.
    assert!(jpeg::assemble(b"not a jpeg", None, None, 300, "").is_err());
    assert!(jpeg::assemble(&[], None, None, 300, "").is_err());
    assert!(jpeg::scan_body(b"not a jpeg").is_err());
    assert!(jpeg::scan_body(&[0xFF, 0xD8, 0x00, 0x00]).is_err());
    // SOI followed by APP segment with length past end.
    assert!(jpeg::scan_body(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x50, 0x00]).is_err());
}

#[test]
fn jpeg_parse_rejects_malformed_inputs() {
    assert!(jpeg::parse(&[]).is_err());
    assert!(jpeg::parse(&[0xFF]).is_err());
    assert!(jpeg::parse(&[0xFF, 0xD8]).is_err());
    assert!(jpeg::parse(&[0xFF, 0xD8, 0xFF]).is_err());
    assert!(jpeg::parse(b"garbage bytes that are not a jpeg at all").is_err());
    let garbage: Vec<u8> = (0..512u16).map(|i| (i % 256) as u8).collect();
    assert!(jpeg::parse(&garbage).is_err());

    // SOI + EOI has no frame header.
    assert!(jpeg::parse(&[0xFF, 0xD8, 0xFF, 0xD9]).is_err());

    // Marker byte not 0xFF after SOI.
    assert!(jpeg::parse(&[0xFF, 0xD8, 0x12, 0x34, 0x56, 0x78]).is_err());

    // APP0 declaring a 60000-byte payload in a 10-byte buffer.
    let mut bad_len = vec![0xFF, 0xD8, 0xFF, 0xE0];
    bad_len.extend_from_slice(&60000u16.to_be_bytes());
    bad_len.extend_from_slice(&[0u8; 4]);
    assert!(jpeg::parse(&bad_len).is_err());

    // Segment length smaller than the 2-byte length field itself.
    let mut tiny_len = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x01];
    tiny_len.extend_from_slice(&[0u8; 8]);
    assert!(jpeg::parse(&tiny_len).is_err());

    // Valid minimal header parses.
    let header = minimal_jpeg_header(640, 480, 3, 8);
    let info = jpeg::parse(&header).expect("minimal header");
    assert_eq!((info.width, info.height), (640, 480));
    assert_eq!(info.components, 3);
    assert_eq!(info.precision, 8);
    assert_eq!(info.jfif_density, Some((1, 300, 300)));

    // Every prefix of a real encoded stream must return Ok or Err, never panic.
    let rgb = gradient_rgb(32, 24);
    let encoded = encode_jpeg(&rgb, 32, 24, 85, turbojpeg::Subsamp::None).expect("encode");
    let assembled = jpeg::assemble(&encoded, Some(&build_exif_app1(32, 24, 1, "OldCam", 4, true)), None, 300, "").expect("assemble");
    for cut in 0..assembled.len() {
        let _ = jpeg::parse(&assembled[..cut]);
    }
    // Truncated streams that lose the scan/frame data must be rejected by the decoder.
    for cut in [0usize, 1, 2, 3, 10, assembled.len() / 4, assembled.len() / 2] {
        assert!(decode_jpeg_full(&assembled[..cut]).is_err(), "cut={cut} should fail decode");
    }
    assert!(decode_jpeg_full(b"not a jpeg").is_err());
    assert!(decode_jpeg_full(&[]).is_err());
    assert!(PhotoSource::from_bytes(PathBuf::from("x.jpg"), b"not a jpeg").is_err());
    assert!(PhotoSource::from_bytes(PathBuf::from("x.jpg"), &[]).is_err());
}

// ---------------------------------------------------------------------------
// EXIF in-place patch invariants
// ---------------------------------------------------------------------------

#[test]
fn exif_patch_preserves_length_and_updates_invariants() {
    // LONG dimension tags: can hold dimensions above u16::MAX (large canvas).
    let exif = build_exif_app1(4000, 3000, 6, "OldCam 1.00", 4, true);
    assert_eq!(exif_raw_dimensions(&exif), Some((4000, 3000)));
    let src_meta = parse_metadata(&JpegInfo {
        width: 4000,
        height: 3000,
        exif_app1: Some(exif.clone()),
        ..Default::default()
    });
    assert_eq!(src_meta.orientation, 6);
    assert_eq!(src_meta.software.as_deref(), Some("OldCam 1.00"));
    assert_eq!(src_meta.film_simulation.as_deref(), Some("CLASSIC CHROME"));
    assert_eq!(src_meta.oriented_dimensions(), (3000, 4000));

    let patched = patch_exif_app1(&exif, 70_000, 60_000, PLATEN_SOFTWARE);

    // Invariant 1: buffer length unchanged.
    assert_eq!(patched.len(), exif.len());

    // Invariant 2: dimension tags updated in both IFD0 and ExifIFD.
    assert_eq!(exif_raw_dimensions(&patched), Some((70_000, 60_000)));

    // Invariant 3: Software updated when the new string fits in storage.
    let meta = parse_metadata(&JpegInfo {
        width: 70_000,
        height: 60_000,
        exif_app1: Some(patched.clone()),
        ..Default::default()
    });
    assert_eq!(meta.software.as_deref(), Some(PLATEN_SOFTWARE));
    // Orientation normalized to 1.
    assert_eq!(meta.orientation, 1);
    // Other capture metadata untouched.
    assert_eq!(meta.make.as_deref(), Some("FUJIFILM"));
    assert_eq!(meta.model.as_deref(), Some("GFX100S"));
    assert_eq!(meta.date_time_original.as_deref(), Some("2026:11:01 16:25:00"));
    assert_eq!(meta.camera_line().as_deref(), Some("FUJIFILM GFX 100S"));
    assert_eq!(meta.date_line().as_deref(), Some("NOVEMBER 2026  \u{00b7}  16:25"));
    // Invariant 4: MakerNote still parseable (film simulation survives).
    assert_eq!(meta.film_simulation.as_deref(), Some("CLASSIC CHROME"));
    let note = fuji_makernote();
    let pos_before = common::find_subslice(&exif, &note).expect("makernote present in source");
    let pos_after = common::find_subslice(&patched, &note).expect("makernote present after patch");
    assert_eq!(pos_before, pos_after, "MakerNote bytes and offset must be preserved");

    // read_metadata_from_parts agrees with parse_metadata on the patched bytes.
    let from_parts = read_metadata_from_parts(70_000, 60_000, Some(&patched));
    assert_eq!(from_parts.software, meta.software);
    assert_eq!(from_parts.film_simulation, meta.film_simulation);
    assert_eq!(from_parts.orientation, meta.orientation);

    // SHORT dimension tags update in place for canvas dimensions <= 65535.
    let short_exif = build_exif_app1(640, 480, 3, "OldCam 1.00", 3, false);
    let short_patched = patch_exif_app1(&short_exif, 800, 600, "Platen 1.0");
    assert_eq!(short_patched.len(), short_exif.len());
    assert_eq!(exif_raw_dimensions(&short_patched), Some((800, 600)));
    let short_meta = parse_metadata(&JpegInfo {
        width: 800,
        height: 600,
        exif_app1: Some(short_patched),
        ..Default::default()
    });
    assert_eq!(short_meta.orientation, 1);
    assert_eq!(short_meta.software.as_deref(), Some("Platen 1.0"));
    assert!(short_meta.film_simulation.is_none());

    // Software storage too small: string must stay untouched, length unchanged.
    let tiny_sw = build_exif_app1(64, 48, 1, "X", 4, true);
    let tiny_patched = patch_exif_app1(&tiny_sw, 100, 80, PLATEN_SOFTWARE);
    assert_eq!(tiny_patched.len(), tiny_sw.len());
    assert_eq!(exif_raw_dimensions(&tiny_patched), Some((100, 80)));
    let tiny_meta = parse_metadata(&JpegInfo {
        width: 100,
        height: 80,
        exif_app1: Some(tiny_patched),
        ..Default::default()
    });
    assert_eq!(tiny_meta.software.as_deref(), Some("X"));
    assert_eq!(tiny_meta.film_simulation.as_deref(), Some("CLASSIC CHROME"));

    // Exact-fit Software storage (count == len + 1) is written and NUL-padded.
    let exact = build_exif_app1(64, 48, 1, "OldCam 1.00", 4, true); // 12 bytes incl. NUL
    assert_eq!(PLATEN_SOFTWARE.len() + 1, 11);
    let exact_patched = patch_exif_app1(&exact, 64, 48, PLATEN_SOFTWARE);
    let exact_meta = parse_metadata(&JpegInfo {
        width: 64,
        height: 48,
        exif_app1: Some(exact_patched.clone()),
        ..Default::default()
    });
    assert_eq!(exact_meta.software.as_deref(), Some(PLATEN_SOFTWARE));
    assert_eq!(exact_patched.len(), exact.len());

    // Malformed / truncated EXIF must not panic and must not change length.
    for bad in [
        vec![],
        vec![0u8; 3],
        b"Exif\0\0".to_vec(),
        b"Exif\0\0II".to_vec(),
        b"Exif\0\0II*\0".to_vec(),
        b"Exif\0\0MM\0*\0\0\0\x08\0\0\0".to_vec(),
        vec![0xFFu8; 64],
    ] {
        let out = patch_exif_app1(&bad, 100, 100, "Platen 1.0");
        assert_eq!(out.len(), bad.len());
    }
    // Truncated valid EXIF at every 7-byte step: no panic, length preserved.
    for cut in (0..exif.len()).step_by(7) {
        let out = patch_exif_app1(&exif[..cut], 10, 10, "Platen 1.0");
        assert_eq!(out.len(), cut);
    }
    // Huge/invalid IFD offsets must be tolerated.
    let mut bad_offset = exif.clone();
    // TIFF header starts at 6; IFD0 offset field is at 6+4..6+8.
    bad_offset[10..14].copy_from_slice(&0xFFFF_FF00u32.to_le_bytes());
    let out = patch_exif_app1(&bad_offset, 10, 10, "Platen 1.0");
    assert_eq!(out.len(), bad_offset.len());

    // parse_metadata with malformed APP1 returns defaults without panicking.
    let broken_meta = parse_metadata(&JpegInfo {
        width: 32,
        height: 24,
        exif_app1: Some(b"Exif\0\0not a tiff".to_vec()),
        ..Default::default()
    });
    assert_eq!((broken_meta.width, broken_meta.height), (32, 24));
    assert_eq!(broken_meta.orientation, 1);
    assert!(broken_meta.make.is_none());
    assert!(exif_raw_dimensions(b"Exif\0\0not a tiff").is_none());
    assert!(exif_raw_dimensions(&[]).is_none());
}

#[test]
fn metadata_formatting_helpers() {
    assert_eq!(month_name(1), "JANUARY");
    assert_eq!(month_name(12), "DECEMBER");
    assert_eq!(month_name(99), "");
    assert_eq!(format_number(2.8), "2.8");
    assert_eq!(format_number(2.0), "2");
    assert_eq!(format_number(0.5), "0.5");

    let meta = sample_meta(6000, 4000);
    assert_eq!(meta.aspect_label(), "3:2");
    assert_eq!(sample_meta(6500, 2400).aspect_label(), "65:24");
    assert_eq!(sample_meta(6000, 3000).aspect_label(), "2:1");
    assert_eq!(sample_meta(5000, 4000).aspect_label(), "5:4");
    assert_eq!(sample_meta(4000, 3000).aspect_label(), "4:3");

    // Orientation 6 swaps oriented dimensions.
    let mut rotated = sample_meta(4000, 3000);
    rotated.orientation = 6;
    assert_eq!(rotated.oriented_dimensions(), (3000, 4000));

    // Date parsing rejects short/invalid strings.
    let mut bad_date = sample_meta(100, 100);
    bad_date.date_time_original = Some("2026-11-01".into());
    assert!(bad_date.date_parts().is_none());
    assert!(bad_date.date_line().is_none());
    assert!(bad_date.date_short().is_none());
    assert!(bad_date.date_long_with_day().is_none());
}

// ---------------------------------------------------------------------------
// Malformed inputs across modules: Err, never panic
// ---------------------------------------------------------------------------

#[test]
fn malformed_inputs_return_err_not_panic() {
    // ICC: garbage bytes yield a readable fallback description, not a panic.
    let bad = IccProfile::from_bytes(vec![0xAB; 256]);
    assert_eq!(bad.description(), "Unlabeled profile");
    assert!(!bad.is_srgb());
    assert!(bad.raw().len() == 256);
    assert!(bad.srgb_converter().is_err());
    assert!(bad.convert_srgb_to_self(&[[1, 2, 3]]).is_err());
    let colors = [[10, 20, 30]; 4];
    assert!(resolve_palette(Some(&bad), colors).is_err());

    // Synthetic valid-profile headers: description and is_srgb classification.
    let srgb = IccProfile::from_bytes(fake_icc("sRGB IEC61966-2.1"));
    assert_eq!(srgb.description(), "sRGB IEC61966-2.1");
    assert!(srgb.is_srgb());
    assert_eq!(srgb.convert_srgb_to_self(&[[1, 2, 3]]).unwrap(), vec![[1, 2, 3]]);
    let adobe = IccProfile::from_bytes(fake_icc("Adobe RGB (1998)"));
    assert_eq!(adobe.description(), "Adobe RGB (1998)");
    assert!(!adobe.is_srgb());
    // Truncated profile header -> fallback description.
    let mut truncated = fake_icc("sRGB IEC61966-2.1");
    truncated.truncate(40);
    let trunc_profile = IccProfile::from_bytes(truncated);
    assert_eq!(trunc_profile.description(), "Unlabeled profile");
    assert!(!trunc_profile.is_srgb());

    let tmp = TempDir::new("platen-malformed");
    let garbage_in = tmp.path.join("garbage.jpg");
    let garbage_out = tmp.path.join("garbage_out.jpg");
    std::fs::write(&garbage_in, b"this is definitely not a jpeg file").unwrap();
    std::fs::write(&garbage_out, [0u8; 128]).unwrap();

    let opts = FrameOptions::default();

    // render_file rejects garbage input files.
    assert!(render_file(&garbage_in, &tmp.path.join("o.jpg"), &opts, 90).is_err());
    // Nonexistent input is an I/O Err.
    assert!(render_file(&tmp.path.join("missing.jpg"), &tmp.path.join("o2.jpg"), &opts, 90).is_err());
    // verify_export rejects garbage / missing files.
    assert!(verify_export(&garbage_in, &garbage_out, &opts, false).is_err());
    assert!(verify_export(&tmp.path.join("missing_in.jpg"), &garbage_out, &opts, false).is_err());
    assert!(verify_export(&garbage_in, &tmp.path.join("missing_out.jpg"), &opts, false).is_err());

    // Preview API rejects garbage bytes.
    assert!(display_image_from_bytes(b"garbage", None, 1, 128).is_err());
    assert!(render_thumbnail(b"", None, 1).is_err());

    // Image helpers validate inputs.
    assert!(RgbImage::from_pixels(4, 4, vec![0u8; 10]).is_err());
    let img = RgbImage::from_pixels(2, 2, vec![0u8; 12]).unwrap();
    assert_eq!(img.to_bgra().len(), 16);
    // Orientation outside 1..=8 is identity.
    let same = apply_orientation(img.clone(), 0);
    assert_eq!(same.pixels, img.pixels);
    let same = apply_orientation(img.clone(), 99);
    assert_eq!(same.pixels, img.pixels);

    // build_layout tolerates empty metadata without panicking.
    let empty_plan = build_layout(&PhotoMetadata::default(), &opts);
    assert!(empty_plan.canvas_w > 0);
    assert!(empty_plan.canvas_h > 0);
}

// ---------------------------------------------------------------------------
// Layout invariants
// ---------------------------------------------------------------------------

#[test]
fn layout_invariants_all_combinations() {
    let aspects: [(u32, u32, &str); 4] = [
        (4000, 3000, "4:3"),
        (5000, 4000, "5:4"),
        (6500, 2400, "65:24"),
        (6000, 3000, "2:1"),
    ];

    for (w, h, label) in aspects {
        let meta = sample_meta(w, h);
        assert_eq!(meta.aspect_label(), label);
        let meta_double = sample_meta(w * 2, h * 2);

        for style in FrameStyle::ALL {
            for surface in MatSurface::ALL {
                for hairline in [true, false] {
                    for caption in [true, false] {
                        let opts = FrameOptions::new()
                            .with_surface(surface)
                            .with_style(style)
                            .with_hairline(hairline)
                            .with_caption(caption)
                            .with_plate(4);
                        let plan = build_layout(&meta, &opts);

                        // Plan echoes options.
                        assert_eq!(plan.style, style);
                        assert_eq!(plan.surface, surface);
                        assert_eq!(plan.unit, plan.canvas_w as f32 / 13600.0);

                        // Canvas dimensions are positive and even.
                        assert!(plan.canvas_w > 0 && plan.canvas_h > 0);
                        assert_eq!(plan.canvas_w % 2, 0, "{label} {style:?} canvas_w odd");
                        assert_eq!(plan.canvas_h % 2, 0, "{label} {style:?} canvas_h odd");

                        // Photo rectangle matches oriented source size and sits inside canvas.
                        assert_eq!(plan.photo.w as u32, w);
                        assert_eq!(plan.photo.h as u32, h);
                        assert!(plan.photo.x >= 0.0, "{label} {style:?} photo.x negative");
                        assert!(plan.photo.y >= 0.0, "{label} {style:?} photo.y negative");
                        assert!(
                            plan.photo.right() <= plan.canvas_w as f32 + 0.5,
                            "{label} {style:?} photo right {} > canvas {}",
                            plan.photo.right(),
                            plan.canvas_w
                        );
                        assert!(
                            plan.photo.bottom() <= plan.canvas_h as f32,
                            "{label} {style:?} photo bottom {} > canvas {}",
                            plan.photo.bottom(),
                            plan.canvas_h
                        );

                        // Hairline width is at least 2px.
                        assert!(plan.hairline_width >= 2.0);

                        // Hairline off removes keyline/rule decorations.
                        if !hairline {
                            assert!(plan.keyline.is_none(), "{label} {style:?} keyline should be off");
                            assert!(plan.rule.is_none(), "{label} {style:?} rule should be off");
                        } else {
                            match style {
                                FrameStyle::Colophon | FrameStyle::Museum => {
                                    let k = plan.keyline.expect("keyline expected when hairline on");
                                    assert!(k.x <= plan.photo.x && k.right() >= plan.photo.right());
                                    assert!(k.y <= plan.photo.y && k.bottom() >= plan.photo.bottom());
                                    assert!(plan.rule.is_none());
                                }
                                FrameStyle::Folio => {
                                    assert!(plan.keyline.is_none());
                                    if caption {
                                        let r = plan.rule.expect("folio rule expected when hairline+caption on");
                                        assert_eq!(r.x, plan.photo.x);
                                        assert_eq!(r.w, plan.photo.w);
                                        assert!(r.y > plan.photo.bottom());
                                        assert!(r.y + r.h <= plan.canvas_h as f32);
                                    } else {
                                        assert!(plan.rule.is_none());
                                    }
                                }
                            }
                        }

                        // Caption off removes all caption runs.
                        if caption {
                            assert!(!plan.runs.is_empty(), "{label} {style:?} expected caption runs");
                            for run in &plan.runs {
                                assert!(!run.text.is_empty());
                                assert!(run.size > 0.0);
                                assert!(run.baseline > plan.photo.bottom(), "{label} {style:?} run above photo: {}", run.text);
                                assert!(run.baseline < plan.canvas_h as f32, "{label} {style:?} run baseline outside canvas: {}", run.text);
                                assert!(run.x >= 0.0 && run.x <= plan.canvas_w as f32, "{label} {style:?} run x outside canvas: {}", run.text);
                            }
                        } else {
                            assert!(plan.runs.is_empty(), "{label} {style:?} caption off should have no runs");
                        }

                        // scaled() consistency.
                        for scale in [0.5f32, 0.25, 1.0, 2.0] {
                            let scaled = plan.scaled(scale);
                            assert_eq!(scaled.canvas_w, ((plan.canvas_w as f32 * scale).round() as u32).max(1));
                            assert_eq!(scaled.canvas_h, ((plan.canvas_h as f32 * scale).round() as u32).max(1));
                            assert_eq!(scaled.photo, plan.photo.scaled(scale));
                            assert_eq!(scaled.keyline, plan.keyline.map(|r| r.scaled(scale)));
                            assert_eq!(scaled.rule, plan.rule.map(|r| r.scaled(scale)));
                            assert_eq!(scaled.hairline_width, (plan.hairline_width * scale).max(1.0));
                            assert_eq!(scaled.unit, plan.unit * scale);
                            assert_eq!(scaled.style, plan.style);
                            assert_eq!(scaled.surface, plan.surface);
                            assert_eq!(scaled.runs.len(), plan.runs.len());
                            for (orig, sc) in plan.runs.iter().zip(scaled.runs.iter()) {
                                assert_eq!(sc, &orig.scaled(scale));
                            }
                            if scale == 1.0 {
                                assert_plan_equal(&scaled, &plan);
                            }
                            if scale <= 1.0 {
                                assert!(scaled.canvas_w <= plan.canvas_w || plan.canvas_w <= 2);
                                assert!(scaled.canvas_h <= plan.canvas_h || plan.canvas_h <= 2);
                            } else {
                                assert!(scaled.canvas_w >= plan.canvas_w);
                                assert!(scaled.canvas_h >= plan.canvas_h);
                            }
                        }

                        // Surface does not change geometry/typography; only color role resolution.
                        let reference = build_layout(
                            &meta,
                            &opts.clone().with_surface(MatSurface::ArchivalPaper),
                        );
                        assert_plan_geometry_equal(&plan, &reference);
                        assert_eq!(plan.surface, surface);

                        // Canvas grows monotonically with source dimensions (2x photo -> bigger canvas).
                        let plan_double = build_layout(&meta_double, &opts);
                        assert!(
                            plan_double.canvas_w > plan.canvas_w,
                            "{label} {style:?} {caption} {hairline}: canvas_w not monotonic"
                        );
                        assert!(
                            plan_double.canvas_h > plan.canvas_h,
                            "{label} {style:?} {caption} {hairline}: canvas_h not monotonic"
                        );
                        assert_eq!(plan_double.photo.w as u32, w * 2);
                        assert_eq!(plan_double.photo.h as u32, h * 2);

                        // Caption adds height but never changes width; height monotonic.
                        let flipped = build_layout(&meta, &opts.clone().with_caption(!caption));
                        assert_eq!(flipped.canvas_w, plan.canvas_w);
                        if caption {
                            assert!(plan.canvas_h >= flipped.canvas_h, "{label} {style:?}: caption should not shrink canvas");
                        } else {
                            assert!(plan.canvas_h <= flipped.canvas_h, "{label} {style:?}: caption on should not shrink canvas");
                        }
                    }
                }
            }
        }
    }

    // Hairline does not affect canvas size (decorations only).
    let meta = sample_meta(4000, 3000);
    for style in FrameStyle::ALL {
        let on = build_layout(&meta, &FrameOptions::new().with_style(style).with_hairline(true));
        let off = build_layout(&meta, &FrameOptions::new().with_style(style).with_hairline(false));
        assert_eq!(on.canvas_w, off.canvas_w);
        assert_eq!(on.canvas_h, off.canvas_h);
        assert_eq!(on.photo, off.photo);
        assert_eq!(on.runs.len(), off.runs.len());
    }

    // Plate number sanitization: 0 clamps to 1 and changes the plate label text.
    let plate1 = build_layout(&meta, &FrameOptions::new().with_plate(1));
    let plate0 = build_layout(&meta, &FrameOptions::new().with_plate(0));
    assert_eq!(plate1.runs, plate0.runs);
    assert!(plate1.runs[0].text.contains("01"));
    let plate12 = build_layout(&meta, &FrameOptions::new().with_plate(12));
    assert!(plate12.runs[0].text.contains("12"));
    assert_eq!(output_file_name(PathBuf::from("/x/photo.jpg").as_path(), &FrameOptions::new().with_style(FrameStyle::Folio)), "photo__paper__folio.jpg");
    assert_eq!(
        output_file_name(PathBuf::from("/x/photo.jpg").as_path(), &FrameOptions::new().with_style(FrameStyle::Folio).with_hairline(false)),
        "photo__paper__folio-plain.jpg"
    );

    // Slugs round-trip for all surfaces/styles.
    for s in MatSurface::ALL {
        assert_eq!(MatSurface::from_slug(s.slug()), Some(s));
        assert_eq!(s.is_dark(), matches!(s, MatSurface::DarkroomCharcoal));
        let _ = s.palette();
    }
    for st in FrameStyle::ALL {
        assert_eq!(FrameStyle::from_slug(st.slug()), Some(st));
    }
    assert!(MatSurface::from_slug("nope").is_none());
    assert!(FrameStyle::from_slug("nope").is_none());
}

// ---------------------------------------------------------------------------
// Batch plan_jobs collision disambiguation
// ---------------------------------------------------------------------------

#[test]
fn plan_jobs_collision_disambiguation() {
    let out_dir = PathBuf::from("/virtual/platen-out");
    let inputs = vec![
        PathBuf::from("/a/shot.jpg"),
        PathBuf::from("/b/shot.jpg"),
        PathBuf::from("/c/shot.jpg"),
    ];
    let default = FrameOptions::default();
    let names_of = |jobs: &[platen_core::BatchJob]| -> Vec<String> {
        jobs.iter().map(|j| j.output.file_name().unwrap().to_string_lossy().into_owned()).collect()
    };

    // Single variant, identical stems -> -2, -3 suffixes, unique paths.
    let jobs = plan_jobs(&variant_specs(&inputs, std::slice::from_ref(&default), 1), &out_dir);
    assert_eq!(names_of(&jobs), ["shot__paper__colophon.jpg", "shot__paper__colophon-2.jpg", "shot__paper__colophon-3.jpg"]);
    for (job, input) in jobs.iter().zip(inputs.iter()) {
        assert_eq!(&job.input, input);
        assert_eq!(job.output.parent(), Some(out_dir.as_path()));
    }
    // Plates count up by input position.
    assert_eq!(jobs.iter().map(|j| j.options.plate).collect::<Vec<_>>(), [1, 2, 3]);
    let from_seven = plan_jobs(&variant_specs(&inputs, std::slice::from_ref(&default), 7), &out_dir);
    assert_eq!(from_seven.iter().map(|j| j.options.plate).collect::<Vec<_>>(), [7, 8, 9]);

    // Deterministic across calls.
    let again = plan_jobs(&variant_specs(&inputs, std::slice::from_ref(&default), 1), &out_dir);
    assert_eq!(names_of(&again), names_of(&jobs));

    // Multiple distinct variants, colliding stems -> 6 unique outputs; one plate per input.
    let variants = vec![
        FrameOptions::new().with_surface(MatSurface::ArchivalPaper).with_style(FrameStyle::Colophon),
        FrameOptions::new().with_surface(MatSurface::DarkroomCharcoal).with_style(FrameStyle::Museum),
    ];
    let multi = plan_jobs(&variant_specs(&inputs, &variants, 1), &out_dir);
    assert_eq!(multi.len(), 6);
    assert_eq!(multi.iter().map(|j| j.output.clone()).collect::<HashSet<_>>().len(), 6);
    assert_eq!(multi.iter().map(|j| j.options.plate).collect::<Vec<_>>(), [1, 1, 2, 2, 3, 3]);

    // Duplicate variant entries (identical slugs) still produce unique outputs.
    let dup = plan_jobs(&variant_specs(&inputs, &[default.clone(), default.clone()], 1), &out_dir);
    assert_eq!(dup.iter().map(|j| j.output.clone()).collect::<HashSet<_>>().len(), 6);

    // Case-only differences are the same file on case-insensitive APFS, and
    // A.jpg / A.jpeg share a stem: both must be disambiguated.
    let mixed = [PathBuf::from("/x/A.jpg"), PathBuf::from("/y/a.jpg"), PathBuf::from("/x/A.jpeg")];
    let mixed_jobs = plan_jobs(&variant_specs(&mixed, std::slice::from_ref(&default), 1), &out_dir);
    let lower: HashSet<String> = names_of(&mixed_jobs).iter().map(|n| n.to_lowercase()).collect();
    assert_eq!(lower.len(), 3, "{:?}", names_of(&mixed_jobs));
    assert_eq!(names_of(&mixed_jobs), ["A__paper__colophon.jpg", "a__paper__colophon-2.jpg", "A__paper__colophon-3.jpg"]);

    // Options are sanitized on generated jobs (plate 0 -> 1).
    let sanitized = plan_jobs(&[(inputs[0].clone(), FrameOptions::new().with_plate(0))], &out_dir);
    assert_eq!(sanitized[0].options.plate, 1);

    // Empty inputs or variants -> no jobs.
    assert!(plan_jobs(&variant_specs(&[], &variants, 1), &out_dir).is_empty());
    assert!(plan_jobs(&variant_specs(&inputs, &[], 1), &out_dir).is_empty());
}

// ---------------------------------------------------------------------------
// verify_export detects wrong expectations and tampering
// ---------------------------------------------------------------------------

fn make_synthetic_input(tmp: &TempDir) -> (PathBuf, Vec<u8>, Vec<u8>, Vec<u8>, FrameOptions) {
    let rgb = gradient_rgb(64, 48);
    let encoded = encode_jpeg(&rgb, 64, 48, 92, turbojpeg::Subsamp::None).expect("encode");
    let exif = build_exif_app1(64, 48, 1, "OldCam 1.00", 4, true);
    let icc = fake_icc("sRGB IEC61966-2.1");
    let input_bytes = jpeg::assemble(&encoded, Some(&exif), Some(&icc), 300, "").expect("assemble input");
    let input = tmp.path.join("input.jpg");
    std::fs::write(&input, &input_bytes).unwrap();
    (input, input_bytes, exif, icc, FrameOptions::default())
}

#[test]
fn verify_export_passes_good_output_and_detects_failures() {
    let tmp = TempDir::new("platen-verify");
    let (input, input_bytes, exif, icc, opts) = make_synthetic_input(&tmp);
    let out = tmp.path.join("out.jpg");
    let source = PhotoSource::from_bytes(input.clone(), &input_bytes).expect("source");
    let report = render_bytes(&source, &input_bytes, &out, &opts, 95).expect("render");
    assert!(report.icc_preserved, "render report icc_preserved");
    assert!(report.exif_preserved, "render report exif_preserved");
    assert!(report.icc_present);
    assert!(report.exif_present);

    // Correct export passes all checks including pixel comparison.
    let good = verify_export(&input, &out, &opts, true).expect("verify good");
    assert!(
        good.ok,
        "good export should pass; failed checks: {:?}",
        good.checks.iter().filter(|c| !c.ok).collect::<Vec<_>>()
    );
    assert_eq!(good.expected_dimensions, [report.output_width, report.output_height]);
    assert_eq!(good.output_dimensions, [report.output_width, report.output_height]);
    assert!(good.checks.iter().any(|c| c.name == "photo_region_psnr" && c.ok));
    assert!(good.checks.iter().any(|c| c.name == "exif_dimension_tags" && c.ok));
    assert!(good.checks.iter().any(|c| c.name == "fujifilm_makernote" && c.ok));
    assert!(good.checks.iter().any(|c| c.name == "icc_profile_bytes" && c.ok));
    assert!(good.checks.iter().any(|c| c.name == "jfif_density_300dpi" && c.ok));
    assert!(good.pixel_psnr_db.unwrap_or(0.0) >= 36.0);

    // Wrong expected style -> dimensions / EXIF dimension tags fail.
    let wrong_style = opts.clone().with_style(FrameStyle::Museum);
    let bad_style = verify_export(&input, &out, &wrong_style, true).expect("verify wrong style");
    assert!(!bad_style.ok, "wrong expected style must not pass");
    let dims_check = bad_style.checks.iter().find(|c| c.name == "dimensions").unwrap();
    assert!(!dims_check.ok, "dimensions check should fail for wrong style: {}", dims_check.detail);

    // Wrong expected style + caption combination -> must fail at least one check.
    // (Caption off alone coincides in canvas height at this tiny 64x48 size because
    // layout enforces a minimum top margin and even-height rounding.)
    let wrong_combo = opts.clone().with_style(FrameStyle::Folio).with_caption(false);
    let bad_caption = verify_export(&input, &out, &wrong_combo, false).expect("verify wrong combo");
    assert!(!bad_caption.ok, "wrong style/caption combination must not pass");
    assert!(bad_caption.checks.iter().any(|c| !c.ok));

    // Wrong surface keeps geometry and metadata identical; only the sampled mat
    // colour gives it away.
    let other_surface = opts.clone().with_surface(MatSurface::DarkroomCharcoal);
    let wrong_surface = verify_export(&input, &out, &other_surface, false).expect("verify other surface");
    assert!(!wrong_surface.ok, "a paper export must not verify as darkroom");
    let failed: Vec<&str> = wrong_surface.checks.iter().filter(|c| !c.ok).map(|c| c.name.as_str()).collect();
    assert_eq!(failed, ["mat_surface_color"]);

    // Tampered pixel region: same dims/EXIF/ICC, flat wrong image -> only PSNR fails.
    let out_bytes = std::fs::read(&out).unwrap();
    let decoded = decode_jpeg_full(&out_bytes).expect("decode output");
    let flat = RgbImage::from_pixels(decoded.width, decoded.height, vec![200u8; decoded.pixels.len()]).unwrap();
    let flat_encoded = encode_jpeg(&flat.pixels, flat.width, flat.height, 95, turbojpeg::Subsamp::None).expect("encode flat");
    let patched_exif = patch_exif_app1(&exif, flat.width, flat.height, PLATEN_SOFTWARE);
    let tampered_pixels_bytes = jpeg::assemble(&flat_encoded, Some(&patched_exif), Some(&icc), 300, "").expect("assemble tampered");
    let tampered_pixels = tmp.path.join("tampered_pixels.jpg");
    std::fs::write(&tampered_pixels, &tampered_pixels_bytes).unwrap();
    let bad_pixels = verify_export(&input, &tampered_pixels, &opts, true).expect("verify tampered pixels");
    assert!(!bad_pixels.ok, "tampered pixel region must not pass");
    for name in ["dimensions", "icc_profile_bytes", "exif_capture_fields", "exif_dimension_tags", "fujifilm_makernote", "jfif_density_300dpi"] {
        let check = bad_pixels.checks.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("missing check {name}"));
        assert!(check.ok, "check {name} should still pass: {}", check.detail);
    }
    let psnr_check = bad_pixels.checks.iter().find(|c| c.name == "photo_region_psnr").expect("psnr check");
    assert!(!psnr_check.ok, "PSNR check must fail: {}", psnr_check.detail);

    // Tampered ICC bytes: flip a profile byte inside the APP2 segment.
    let icc_pos = common::find_subslice(&out_bytes, b"ICC_PROFILE\0").expect("ICC segment present");
    let mut tampered_icc_bytes = out_bytes.clone();
    let flip_at = icc_pos + 14 + 3;
    assert!(flip_at < tampered_icc_bytes.len());
    tampered_icc_bytes[flip_at] ^= 0xFF;
    let tampered_icc = tmp.path.join("tampered_icc.jpg");
    std::fs::write(&tampered_icc, &tampered_icc_bytes).unwrap();
    let bad_icc = verify_export(&input, &tampered_icc, &opts, false).expect("verify tampered icc");
    assert!(!bad_icc.ok, "tampered ICC bytes must not pass");
    let icc_check = bad_icc.checks.iter().find(|c| c.name == "icc_profile_bytes").unwrap();
    assert!(!icc_check.ok);
    let dims_check = bad_icc.checks.iter().find(|c| c.name == "dimensions").unwrap();
    assert!(dims_check.ok);

    // Truncated output file: verify (with pixels) returns Err rather than passing.
    let truncated = tmp.path.join("truncated.jpg");
    std::fs::write(&truncated, &out_bytes[..out_bytes.len() / 2]).unwrap();
    match verify_export(&input, &truncated, &opts, true) {
        Err(_) => {}
        Ok(report) => assert!(!report.ok, "truncated output must not pass verify"),
    }

    // Replacing output with random garbage returns Err.
    let garbage = tmp.path.join("garbage_out.jpg");
    std::fs::write(&garbage, b"not a jpeg").unwrap();
    assert!(verify_export(&input, &garbage, &opts, false).is_err());
}

// ---------------------------------------------------------------------------
// Preview pipeline smoke (small synthetic JPEG)
// ---------------------------------------------------------------------------

#[test]
fn preview_pipeline_composes_small_sheet() {
    let tmp = TempDir::new("platen-preview");
    let (input, input_bytes, _exif, _icc, opts) = make_synthetic_input(&tmp);
    let source = PhotoSource::from_bytes(input, &input_bytes).expect("source");

    let base = display_image_from_bytes(
        &input_bytes,
        source.icc.as_ref(),
        source.metadata.orientation,
        48,
    )
    .expect("display image");
    assert_eq!(base.long_edge(), 48);
    assert_eq!((base.width, base.height), (48, 36));

    let sheet = render_preview(&base, &source.metadata, &opts, 60).expect("preview sheet");
    let full = build_layout(&source.metadata, &opts);
    let expected_plan = full.scaled(60.0 / full.canvas_w as f32);
    assert_eq!(sheet.width, expected_plan.canvas_w);
    assert_eq!(sheet.height, expected_plan.canvas_h);
    assert_eq!(sheet.pixels.len(), sheet.width as usize * sheet.height as usize * 3);

    // Thumbnails downscale to 256 px but never upscale a smaller source.
    let thumb = render_thumbnail(&input_bytes, source.icc.as_ref(), source.metadata.orientation)
        .expect("thumbnail");
    assert_eq!(thumb.long_edge(), 64);

    // The optimistic placeholder uses the same sheet size as the real preview
    // and keeps the mat, caption and a tinted photo tile instead of a blank sheet.
    let placeholder = render_placeholder_preview(&source.metadata, &opts, 60).expect("placeholder");
    assert_eq!(placeholder.width, expected_plan.canvas_w);
    assert_eq!(placeholder.height, expected_plan.canvas_h);
    assert_eq!(placeholder.pixels.len(), placeholder.width as usize * placeholder.height as usize * 3);
    let distinct: HashSet<[u8; 3]> = placeholder
        .pixels
        .as_chunks::<3>()
        .0
        .iter()
        .copied()
        .collect();
    assert!(distinct.len() >= 3, "placeholder keeps mat, caption and photo tile");
}

// ---------------------------------------------------------------------------
// Title, signature and icon coverage
// ---------------------------------------------------------------------------

#[test]
fn title_and_signature_layout_is_opt_in_and_bounded() {
    let meta = sample_meta(6000, 4000);
    let base_opts = FrameOptions::new().with_plate(1);

    // Without title/signature the layout stays exactly as before.
    let captions_off = build_layout(&meta, &FrameOptions::new().with_caption(false));
    assert!(captions_off.runs.is_empty());
    assert!(captions_off.signature.is_none());
    let base = build_layout(&meta, &base_opts);
    assert!(base.runs.iter().all(|run| run.text != "Autumn Light"));
    assert!(base.signature.is_none());

    for style in FrameStyle::ALL {
        for surface in MatSurface::ALL {
            let plain = build_layout(&meta, &base_opts.clone().with_style(style).with_surface(surface));
            let opts = base_opts
                .clone()
                .with_style(style)
                .with_surface(surface)
                .with_title("  Autumn Light  ")
                .with_signature(Some(
                    Signature::new(Some(SignaturePlatform::GitHub), "fish2lab")
                        .with_tone(SignatureTone::Auto),
                ));
            let plan = build_layout(&meta, &opts);
            assert!(plan.canvas_h >= plain.canvas_h);
            let title = plan
                .runs
                .iter()
                .find(|run| run.text == "Autumn Light")
                .expect("title run");
            assert_eq!(title.font, FontRole::Serif);
            assert!(title.size > 0.0 && title.baseline > plan.photo.bottom());
            assert!(title.baseline < plan.canvas_h as f32);
            let sig = plan.signature.as_ref().expect("signature run");
            assert_eq!(sig.platform, Some(SignaturePlatform::GitHub));
            assert_eq!(sig.handle, "fish2lab");
            assert_eq!(sig.color, ColorRole::Ink);
            assert!((sig.x - plan.photo.right()).abs() < 0.5);
            assert!(sig.baseline > plan.photo.bottom() && sig.baseline < plan.canvas_h as f32);
        }
    }

    // Tone overrides the mat ink colour; sanitize drops empty title/handle.
    let mut opts = FrameOptions::new().with_signature(Some(
        Signature::new(Some(SignaturePlatform::X), "").with_tone(SignatureTone::White),
    ));
    let plan = build_layout(&meta, &opts);
    let icon_only = plan.signature.as_ref().unwrap();
    assert_eq!(icon_only.color, ColorRole::White);
    assert_eq!(icon_only.platform, Some(SignaturePlatform::X));
    opts = opts.with_signature(Some(Signature::new(None, "solo").with_tone(SignatureTone::Black)));
    let plan = build_layout(&meta, &opts);
    let handle_only = plan.signature.as_ref().unwrap();
    assert_eq!(handle_only.color, ColorRole::Black);
    assert!(handle_only.platform.is_none());

    let cleaned = FrameOptions::new()
        .with_title("   ")
        .with_signature(Some(Signature::new(None, "   ")))
        .sanitized();
    assert!(cleaned.title.is_none());
    assert!(cleaned.signature.is_none());
}

#[test]
fn signature_icon_masks_cover_every_platform() {
    for platform in SignaturePlatform::ALL {
        let mask = platen_core::signature_icon::platform_mask(platform, 24);
        assert_eq!(mask.len(), 24 * 24);
        assert!(mask.iter().any(|&alpha| alpha > 0), "{platform:?} mask is empty");
        assert!(mask.iter().any(|&alpha| alpha > 200), "{platform:?} mask has no solid pixels");
        assert_eq!(platen_core::signature_icon::platform_mask(platform, 24).as_ptr(), mask.as_ptr());
    }
    let mut pixels = vec![240u8; 16 * 16 * 3];
    platen_core::signature_icon::draw_platform(
        &mut pixels,
        16,
        16,
        SignaturePlatform::GitHub,
        2,
        2,
        12,
        [20, 20, 20],
    );
    assert!(pixels.chunks(3).any(|px| px == [20, 20, 20]));
}
