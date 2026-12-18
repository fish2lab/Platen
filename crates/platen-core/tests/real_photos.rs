mod common;

use std::path::PathBuf;
use std::time::Instant;

use platen_core::exif_meta::parse_metadata;
use platen_core::icc::IccProfile;
use platen_core::jpeg;
use platen_core::layout::{build_layout, FrameOptions, FrameStyle, MatSurface};
use platen_core::render::render_file;
use platen_core::source::{read_jpeg_head, PhotoSource};
use platen_core::verify::verify_export;

use common::TempDir;

fn test_dir() -> Option<PathBuf> {
    let manifest = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let candidates = [
        manifest.join("../../test"),
        manifest.join("test"),
        PathBuf::from("test"),
    ];
    for c in candidates {
        if c.join("_FSH0158.jpg").is_file() && c.join("DSCF0181.JPG").is_file() {
            return Some(c);
        }
    }
    None
}

/// Render two real photos at quality 92 with distinct surface/style pairs,
/// verify metadata/ICC/dimensions/pixels, and clean up the temp dir.
#[test]
fn renders_real_photos_and_verifies() {
    let Some(dir) = test_dir() else {
        eprintln!("skipping real_photos tests: test/ reference photos not present");
        return;
    };
    let tmp = TempDir::new("platen-real");
    let started = Instant::now();

    let cases: [(&str, FrameOptions); 2] = [
        (
            "_FSH0158.jpg",
            FrameOptions::new()
                .with_surface(MatSurface::ArchivalPaper)
                .with_style(FrameStyle::Colophon)
                .with_hairline(true)
                .with_caption(true)
                .with_plate(7),
        ),
        (
            "DSCF0181.JPG",
            FrameOptions::new()
                .with_surface(MatSurface::DarkroomCharcoal)
                .with_style(FrameStyle::Museum)
                .with_hairline(true)
                .with_caption(true)
                .with_plate(3),
        ),
    ];

    for (name, opts) in &cases {
        let input = dir.join(name);
        assert!(input.is_file(), "missing reference photo {name}");
        let out = tmp.path.join(format!("{name}__out.jpg"));
        let case_start = Instant::now();

        let report = render_file(&input, &out, opts, 92)
            .unwrap_or_else(|e| panic!("render {name} failed: {e}"));
        assert!(out.is_file(), "output file not written for {name}");
        assert_eq!(report.surface, opts.surface);
        assert_eq!(report.style, opts.style);
        assert_eq!(report.quality, 92);
        assert_eq!(report.output_bytes, std::fs::metadata(&out).unwrap().len());
        assert!(report.output_bytes > 0);
        assert!(report.icc_preserved, "render report icc_preserved false for {name}");
        assert!(report.exif_preserved, "render report exif_preserved false for {name}");
        assert!(report.source_width > 0 && report.source_height > 0);
        assert!(report.source_megapixels > 0.0);

        // Container-level comparison of source and output markers.
        let in_head = read_jpeg_head(&input).expect("read input head");
        let out_head = read_jpeg_head(&out).expect("read output head");
        let in_info = jpeg::parse(&in_head).expect("parse input header");
        let out_info = jpeg::parse(&out_head).expect("parse output header");
        assert_eq!(out_info.jfif_density, Some((1, 300, 300)), "dpi mismatch for {name}");

        // ICC bytes identical where source has ICC, absent where source has none.
        match &in_info.icc {
            Some(src_icc) => {
                assert!(report.icc_present, "{name}: expected icc_present");
                assert_eq!(report.icc_bytes, src_icc.len());
                assert_eq!(
                    out_info.icc.as_deref(),
                    Some(src_icc.as_slice()),
                    "{name}: embedded ICC bytes differ from source"
                );
                // ICC description / sRGB classification on real embedded bytes.
                let profile = IccProfile::from_bytes(src_icc.clone());
                assert!(!profile.description().is_empty(), "{name}: empty ICC description");
                assert!(
                    !profile.description().starts_with("Unlabeled"),
                    "{name}: ICC description failed to parse ({})",
                    profile.description()
                );
                if *name == "_FSH0158.jpg" {
                    assert!(
                        profile.is_srgb(),
                        "{name}: expected sRGB profile, got {}",
                        profile.description()
                    );
                }
                if let Some(desc) = &report.icc_description {
                    assert_eq!(desc, profile.description());
                }
            }
            None => {
                assert!(out_info.icc.is_none(), "{name}: source has no ICC but output does");
                assert!(!report.icc_present, "{name}: report claims icc_present for ICC-less source");
                assert_eq!(report.icc_bytes, 0);
                assert!(report.icc_description.is_none());
            }
        }

        // Output dimensions must match build_layout() on the oriented metadata.
        let source = PhotoSource::from_path(&input).expect("source from path");
        let mut meta = source.metadata.clone();
        let (ow, oh) = meta.oriented_dimensions();
        meta.width = ow;
        meta.height = oh;
        let plan = build_layout(&meta, opts);
        assert_eq!(
            (out_info.width, out_info.height),
            (plan.canvas_w, plan.canvas_h),
            "{name}: JPEG header dims differ from build_layout"
        );
        assert_eq!(
            (report.output_width, report.output_height),
            (plan.canvas_w, plan.canvas_h),
            "{name}: render report dims differ from build_layout"
        );
        assert_eq!(report.source_width, ow);
        assert_eq!(report.source_height, oh);

        // Full verification with pixel comparison must pass.
        let vr = verify_export(&input, &out, opts, true)
            .unwrap_or_else(|e| panic!("verify_export {name} failed: {e}"));
        if !vr.ok {
            let failed: Vec<String> = vr
                .checks
                .iter()
                .filter(|c| !c.ok)
                .map(|c| format!("{}: {}", c.name, c.detail))
                .collect();
            panic!("verify_export failed for {name}: {}", failed.join("; "));
        }
        assert!(vr.ok);
        assert_eq!(vr.expected_dimensions, [plan.canvas_w, plan.canvas_h]);
        assert_eq!(vr.output_dimensions, [plan.canvas_w, plan.canvas_h]);
        assert!(
            vr.pixel_psnr_db.unwrap_or(0.0) >= 36.0,
            "{name}: PSNR too low: {:?}",
            vr.pixel_psnr_db
        );
        for check_name in ["dimensions", "icc_profile_bytes", "exif_capture_fields", "exif_dimension_tags", "fujifilm_makernote", "jfif_density_300dpi", "photo_region_psnr"] {
            let check = vr.checks.iter().find(|c| c.name == check_name)
                .unwrap_or_else(|| panic!("{name}: missing check {check_name}"));
            assert!(check.ok, "{name}: check {check_name} failed: {}", check.detail);
        }

        eprintln!(
            "[real_photos] {name}: {}x{} -> {}x{}, psnr {:.2} dB, {:.1} MB, {:.1}s",
            report.source_width,
            report.source_height,
            report.output_width,
            report.output_height,
            vr.pixel_psnr_db.unwrap_or(0.0),
            report.output_bytes as f64 / (1024.0 * 1024.0),
            case_start.elapsed().as_secs_f64()
        );
    }

    let elapsed = started.elapsed().as_secs_f64();
    eprintln!("[real_photos] total render+verify time: {elapsed:.1}s");
    assert!(elapsed < 90.0, "real photo test exceeded 90s budget: {elapsed:.1}s");
}

/// Header-only ICC/MakerNote checks over the other reference photos (fast).
#[test]
fn reference_photo_headers() {
    let Some(dir) = test_dir() else {
        eprintln!("skipping real_photos tests: test/ reference photos not present");
        return;
    };

    let check_icc = |name: &str, expect_srgb: bool| {
        let path = dir.join(name);
        if !path.is_file() {
            return;
        }
        let head = read_jpeg_head(&path).expect("read head");
        let info = jpeg::parse(&head).expect("parse header");
        let raw = info.icc.expect("reference photo should embed ICC");
        let profile = IccProfile::from_bytes(raw);
        assert!(
            !profile.description().is_empty() && !profile.description().starts_with("Unlabeled"),
            "{name}: ICC description not parsed"
        );
        assert_eq!(profile.is_srgb(), expect_srgb, "{name}: is_srgb mismatch for {}", profile.description());
    };

    check_icc("_FSH0158.jpg", true);
    check_icc("_FSH0077.jpg", false);
    check_icc("A 2.jpg", false);

    let dscf = dir.join("DSCF0181.JPG");
    if dscf.is_file() {
        let head = read_jpeg_head(&dscf).expect("read head");
        let info = jpeg::parse(&head).expect("parse header");
        assert!(info.icc.is_none(), "DSCF0181.JPG should have no ICC");
        let meta = parse_metadata(&info);
        assert_eq!(meta.orientation, 1);
        assert!(
            meta.film_simulation.as_deref() == Some("PROVIA"),
            "expected Fujifilm MakerNote PROVIA, got {:?}",
            meta.film_simulation
        );
    }

    let f0158 = dir.join("_FSH0158.jpg");
    if f0158.is_file() {
        let head = read_jpeg_head(&f0158).expect("read head");
        let info = jpeg::parse(&head).expect("parse header");
        let meta = parse_metadata(&info);
        assert!(info.exif_app1.is_some(), "_FSH0158.jpg should carry EXIF");
        assert_eq!((info.width, info.height), (11648, 8736));
        assert!(meta.megapixels() > 100.0);
        assert_eq!(meta.aspect_label(), "4:3");
        assert_eq!(meta.make.as_deref(), Some("FUJIFILM"));
        assert_eq!(meta.model.as_deref(), Some("GFX100S"));
        // The EXIF blob still carries the MakerNote tag (0x927C, little-endian).
        let app1 = info.exif_app1.as_deref().unwrap();
        assert!(
            common::find_subslice(app1, &[0x7C, 0x92]).is_some()
                || common::find_subslice(app1, &[0x92, 0x7C]).is_some(),
            "_FSH0158.jpg EXIF should contain a MakerNote tag"
        );
    }
}
