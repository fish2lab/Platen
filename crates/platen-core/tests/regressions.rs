mod common;

use platen_core::icc::IccProfile;
use platen_core::image::{encode_jpeg, RgbImage};
use platen_core::jpeg;
use platen_core::layout::FrameOptions;
use platen_core::render::render_file;
use platen_core::verify::verify_export;
use turbojpeg::Subsamp;

use common::{build_exif_app1, fake_icc, TempDir};

fn gradient(w: u32, h: u32) -> Vec<u8> {
    let mut px = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            px.push((x * 255 / w.max(1)) as u8);
            px.push((y * 255 / h.max(1)) as u8);
            px.push((((x + y) * 127 / (w + h).max(1)) as u8).wrapping_add(40));
        }
    }
    px
}

/// Build a JPEG from a synthetic image plus the given EXIF APP1 payload.
fn write_jpeg_with_exif(path: &std::path::Path, w: u32, h: u32, exif: &[u8]) {
    let rgb = RgbImage::from_pixels(w, h, gradient(w, h)).unwrap();
    let encoded = encode_jpeg(&rgb.pixels, w, h, 96, Subsamp::None).unwrap();
    let assembled = jpeg::assemble(&encoded, Some(exif), None, 300, "").unwrap();
    std::fs::write(path, assembled).unwrap();
}

fn rename_dims_in_ifd(tiff: &mut [u8], off: usize, follow_exif: bool) {
    let u16_at = |d: &[u8], at: usize| u16::from_le_bytes([d[at], d[at + 1]]);
    let u32_at = |d: &[u8], at: usize| u32::from_le_bytes([d[at], d[at + 1], d[at + 2], d[at + 3]]);
    let n = u16_at(tiff, off) as usize;
    for i in 0..n {
        let e = off + 2 + i * 12;
        let tag = u16_at(tiff, e);
        if matches!(tag, 0x0100 | 0x0101 | 0xA002 | 0xA003) {
            tiff[e..e + 2].copy_from_slice(&0xEEE0u16.to_le_bytes());
        }
        if follow_exif && tag == 0x8769 {
            let sub = u32_at(tiff, e + 8) as usize;
            rename_dims_in_ifd(tiff, sub, false);
        }
    }
}

/// Rename dimension tags in a synthetic EXIF payload so the EXIF block is
/// otherwise valid but carries no pixel-dimension tags at all.
fn strip_dimension_tags(app1: &mut [u8]) {
    let tiff = &mut app1[6..];
    let ifd0 = u32::from_le_bytes([tiff[4], tiff[5], tiff[6], tiff[7]]) as usize;
    rename_dims_in_ifd(tiff, ifd0, true);
}

#[test]
fn malformed_icc_description_tags_do_not_panic() {
    // desc tag whose data block is shorter than 12 bytes (truncated count field).
    let mut short_desc = fake_icc("truncated");
    short_desc.truncate(144 + 8);
    short_desc[140..144].copy_from_slice(&8u32.to_be_bytes());
    let profile = IccProfile::from_bytes(short_desc);
    assert_eq!(profile.description(), "Unlabeled profile");

    // mluc tag whose data block is >= 8 but < 16 bytes.
    for len in [8usize, 12usize, 15usize] {
        let mut raw = vec![0u8; 144 + len];
        raw[36..40].copy_from_slice(b"acsp");
        raw[128..132].copy_from_slice(&1u32.to_be_bytes());
        raw[132..136].copy_from_slice(b"mluc");
        raw[136..140].copy_from_slice(&144u32.to_be_bytes());
        raw[140..144].copy_from_slice(&(len as u32).to_be_bytes());
        raw[144..148].copy_from_slice(b"mluc");
        let profile = IccProfile::from_bytes(raw);
        assert_eq!(profile.description(), "Unlabeled profile");
    }

    // mluc record table with absurd record counts/lengths/offsets.
    let mut raw = vec![0u8; 200];
    raw[36..40].copy_from_slice(b"acsp");
    raw[128..132].copy_from_slice(&1u32.to_be_bytes());
    raw[132..136].copy_from_slice(b"mluc");
    raw[136..140].copy_from_slice(&144u32.to_be_bytes());
    raw[140..144].copy_from_slice(&56u32.to_be_bytes());
    raw[144..148].copy_from_slice(b"mluc");
    raw[152..156].copy_from_slice(&u32::MAX.to_be_bytes()); // record count
    raw[156..160].copy_from_slice(&u32::MAX.to_be_bytes()); // record length
    raw[160..164].copy_from_slice(&u32::MAX.to_be_bytes()); // string length
    raw[164..168].copy_from_slice(&u32::MAX.to_be_bytes()); // string offset
    raw[168..170].copy_from_slice(b"en");
    let profile = IccProfile::from_bytes(raw);
    assert_eq!(profile.description(), "Unlabeled profile");
}

#[test]
fn verify_accepts_rotated_source_and_normalized_orientation() {
    let tmp = TempDir::new("platen-regression-rot");
    let input = tmp.path.join("rotated.jpg");
    let output = tmp.path.join("out.jpg");
    // Stored 80x50 with Orientation=6: displayed dimensions are 50x80.
    let exif = build_exif_app1(80, 50, 6, "Capture One Macintosh", 4, true);
    write_jpeg_with_exif(&input, 80, 50, &exif);

    let opts = FrameOptions::default();
    let report = render_file(&input, &output, &opts, 95).unwrap();
    assert!(report.exif_preserved, "exif_preserved flag should be true");
    let check = verify_export(&input, &output, &opts, true).unwrap();
    assert!(
        check.ok,
        "verify failed: {:?}",
        check.checks.iter().filter(|c| !c.ok).collect::<Vec<_>>()
    );
    let out_bytes = std::fs::read(&output).unwrap();
    let out_info = platen_core::jpeg::parse(&out_bytes).unwrap();
    let parsed = platen_core::exif_meta::parse_metadata(&out_info);
    assert_eq!(parsed.orientation, 1, "output orientation must be normalized to 1");
}

#[test]
fn verify_accepts_source_without_dimension_tags() {
    let tmp = TempDir::new("platen-regression-notags");
    let input = tmp.path.join("notags.jpg");
    let output = tmp.path.join("out.jpg");
    let mut exif = build_exif_app1(96, 64, 1, "Capture One Macintosh", 4, false);
    strip_dimension_tags(&mut exif);
    assert_eq!(platen_core::exif_meta::exif_raw_dimensions(&exif), None);
    write_jpeg_with_exif(&input, 96, 64, &exif);

    let opts = FrameOptions::default();
    let report = render_file(&input, &output, &opts, 95).unwrap();
    assert!(report.exif_preserved, "exif_preserved flag should be true without dim tags");
    let check = verify_export(&input, &output, &opts, true).unwrap();
    assert!(
        check.ok,
        "verify failed: {:?}",
        check.checks.iter().filter(|c| !c.ok).collect::<Vec<_>>()
    );
    assert!(check.checks.iter().any(|c| c.name == "exif_dimension_tags" && c.ok));
}


#[test]
fn extra_metadata_segments_are_preserved_verbatim() {
    let tmp = TempDir::new("platen-regression-extras");
    let input = tmp.path.join("withmeta.jpg");
    let output = tmp.path.join("out.jpg");

    let rgb = RgbImage::from_pixels(96, 64, gradient(96, 64)).unwrap();
    let encoded = encode_jpeg(&rgb.pixels, 96, 64, 96, Subsamp::None).unwrap();
    let exif = build_exif_app1(96, 64, 1, "Capture One Macintosh", 4, true);
    let extras: Vec<(u8, Vec<u8>)> = vec![
        (0xE1, b"http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>keep me</x:xmpmeta>".to_vec()),
        (0xED, b"Photoshop 3.0\08BIM\x04\x04\x00\x00\x00\x00\x00\x05IPTC!".to_vec()),
        (0xE2, b"FlashPix\0\0\0\0FPXR payload".to_vec()),
        (0xFE, b"author comment".to_vec()),
    ];
    let assembled = jpeg::assemble_with_extras(&encoded, Some(&exif), None, &extras, 300, "").unwrap();
    std::fs::write(&input, &assembled).unwrap();

    let parsed = jpeg::parse(&assembled).unwrap();
    assert_eq!(parsed.extra_segments, extras);

    let opts = FrameOptions::default();
    let report = render_file(&input, &output, &opts, 95).unwrap();
    assert!(report.exif_preserved);
    let out_bytes = std::fs::read(&output).unwrap();
    let out_info = jpeg::parse(&out_bytes).unwrap();
    assert_eq!(out_info.extra_segments, extras, "XMP/IPTC/FlashPix/COM must survive export byte-for-byte");
    assert!(out_info.icc.is_none());

    let check = verify_export(&input, &output, &opts, false).unwrap();
    assert!(check.ok, "verify failed: {:?}", check.checks.iter().filter(|c| !c.ok).collect::<Vec<_>>());
    let seg_check = check.checks.iter().find(|c| c.name == "extra_metadata_segments").expect("extra check");
    assert!(seg_check.ok, "{}", seg_check.detail);

    // Tampering with an extra segment in the output must be detected.
    let mut tampered = out_bytes.clone();
    let needle = b"keep me";
    let at = common::find_subslice(&tampered, needle).expect("needle in output");
    tampered[at] = b'K';
    let tampered_path = tmp.path.join("tampered.jpg");
    std::fs::write(&tampered_path, tampered).unwrap();
    let bad = verify_export(&input, &tampered_path, &opts, false).unwrap();
    assert!(!bad.ok);
    let seg_bad = bad.checks.iter().find(|c| c.name == "extra_metadata_segments").unwrap();
    assert!(!seg_bad.ok);
}

#[test]
fn batch_collision_numbering_is_sequential() {
    use platen_core::batch::{plan_jobs, variant_specs};
    use platen_core::layout::FrameOptions;
    use std::collections::HashSet;
    let out_dir = std::path::PathBuf::from("/virtual/out");
    let inputs = vec![
        std::path::PathBuf::from("/a/A.jpg"),
        std::path::PathBuf::from("/b/A.jpg"),
    ];
    let default = FrameOptions::default();
    // Duplicate variants exercise the multi-variant collision path.
    let jobs = plan_jobs(&variant_specs(&inputs, &[default.clone(), default.clone()], 1), &out_dir);
    let names: Vec<String> = jobs
        .iter()
        .map(|j| j.output.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        vec![
            "A__paper__colophon.jpg",
            "A__paper__colophon-2.jpg",
            "A__paper__colophon-3.jpg",
            "A__paper__colophon-4.jpg",
        ]
    );
    let uniq: HashSet<_> = jobs.iter().map(|j| &j.output).collect();
    assert_eq!(uniq.len(), 4);
}

#[test]
fn cancelled_batch_skips_unstarted_jobs_and_writes_nothing() {
    use platen_core::batch::{plan_jobs, run_batch_cancellable};
    use std::sync::atomic::AtomicBool;
    let dir = TempDir::new("platen-cancel");
    let mut specs = Vec::new();
    for i in 0..3 {
        let path = dir.path.join(format!("p{i}.jpg"));
        let rgb = RgbImage::from_pixels(48, 32, gradient(48, 32)).unwrap();
        std::fs::write(&path, encode_jpeg(&rgb.pixels, 48, 32, 90, Subsamp::None).unwrap()).unwrap();
        specs.push((path, FrameOptions::default().with_plate(i + 1)));
    }
    let out = dir.path.join("out");
    let flag = AtomicBool::new(true);
    let summary = run_batch_cancellable(plan_jobs(&specs, &out), 90, 2, None::<fn(platen_core::BatchProgress)>, Some(&flag)).unwrap();
    assert_eq!((summary.total, summary.succeeded, summary.failed, summary.cancelled), (3, 0, 0, 3));
    let written = std::fs::read_dir(&out).map(|d| d.count()).unwrap_or(0);
    assert_eq!(written, 0, "a cancelled batch must not write outputs");

    // Not cancelled: every job runs and the count stays zero.
    flag.store(false, std::sync::atomic::Ordering::SeqCst);
    let summary = run_batch_cancellable(plan_jobs(&specs, &out), 90, 2, None::<fn(platen_core::BatchProgress)>, Some(&flag)).unwrap();
    assert_eq!((summary.succeeded, summary.cancelled), (3, 0));
}
