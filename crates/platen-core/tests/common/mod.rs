#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Self-cleaning unique temporary directory.
pub struct TempDir {
    pub path: PathBuf,
}

impl TempDir {
    pub fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "{prefix}-{}-{nanos}-{n}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

/// Build a minimal RGB ICC header that carries only a v2 `desc` tag. Enough
/// for description / colour-space parsing; lcms2 rejects it, so `is_srgb`
/// falls back to the name heuristic.
pub fn fake_icc(description: &str) -> Vec<u8> {
    let mut text = description.as_bytes().to_vec();
    text.push(0);
    let data_len = 12 + text.len();
    let data_off = 144usize;
    let mut raw = vec![0u8; data_off + data_len];
    raw[12..16].copy_from_slice(b"mntr");
    raw[16..20].copy_from_slice(b"RGB ");
    raw[20..24].copy_from_slice(b"XYZ ");
    raw[36..40].copy_from_slice(b"acsp");
    raw[128..132].copy_from_slice(&1u32.to_be_bytes());
    raw[132..136].copy_from_slice(b"desc");
    raw[136..140].copy_from_slice(&(data_off as u32).to_be_bytes());
    raw[140..144].copy_from_slice(&(data_len as u32).to_be_bytes());
    raw[data_off..data_off + 4].copy_from_slice(b"desc");
    raw[data_off + 8..data_off + 12].copy_from_slice(&(text.len() as u32).to_be_bytes());
    raw[data_off + 12..data_off + 12 + text.len()].copy_from_slice(&text);
    raw
}

/// Synthetic Fujifilm MakerNote: header + one IFD entry setting FilmMode to
/// 1536 (CLASSIC CHROME).
pub fn fuji_makernote() -> Vec<u8> {
    let mut mn = Vec::new();
    mn.extend_from_slice(b"FUJIFILM");
    mn.extend_from_slice(&12u32.to_le_bytes());
    mn.extend_from_slice(&1u16.to_le_bytes()); // IFD entry count
    mn.extend_from_slice(&0x1401u16.to_le_bytes()); // FilmMode
    mn.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    mn.extend_from_slice(&1u32.to_le_bytes()); // count
    mn.extend_from_slice(&1536u16.to_le_bytes()); // CLASSIC CHROME
    mn.extend_from_slice(&[0u8; 2]); // pad entry to 12 bytes
    mn
}

fn put_entry(buf: &mut [u8], at: usize, tag: u16, typ: u16, count: u32, value: [u8; 4]) {
    buf[at..at + 2].copy_from_slice(&tag.to_le_bytes());
    buf[at + 2..at + 4].copy_from_slice(&typ.to_le_bytes());
    buf[at + 4..at + 8].copy_from_slice(&count.to_le_bytes());
    buf[at + 8..at + 12].copy_from_slice(&value);
}

fn short_val(v: u16) -> [u8; 4] {
    let b = v.to_le_bytes();
    [b[0], b[1], 0, 0]
}

fn long_val(v: u32) -> [u8; 4] {
    v.to_le_bytes()
}

fn ascii_inline(bytes: &[u8]) -> [u8; 4] {
    let mut out = [0u8; 4];
    let n = bytes.len().min(4);
    out[..n].copy_from_slice(&bytes[..n]);
    out
}

/// Build an APP1 payload ("Exif\0\0" + little-endian TIFF) with IFD0
/// ImageWidth/ImageLength, Make, Model, Orientation, Software, ExifIFD pointer
/// and ExifIFD DateTimeOriginal, Fujifilm MakerNote, PixelX/YDimension.
/// `dim_type` selects SHORT (3) or LONG (4) for the dimension tags.
pub fn build_exif_app1(
    width: u32,
    height: u32,
    orientation: u16,
    software: &str,
    dim_type: u16,
    maker_note: bool,
) -> Vec<u8> {
    let make: &[u8] = b"FUJIFILM\0";
    let model: &[u8] = b"GFX100S\0";
    let date: &[u8] = b"2026:11:01 16:25:00\0";
    let mut sw_bytes = software.as_bytes().to_vec();
    sw_bytes.push(0);
    let sw_inline = sw_bytes.len() <= 4;
    let mn = if maker_note { fuji_makernote() } else { Vec::new() };

    let ifd0_off = 8usize;
    let ifd0_entries = 7usize;
    let exif_off = ifd0_off + 2 + ifd0_entries * 12 + 4;
    let exif_entries = if maker_note { 4usize } else { 3usize };
    let mut data_off = exif_off + 2 + exif_entries * 12 + 4;

    let make_off = data_off;
    data_off += make.len();
    let model_off = data_off;
    data_off += model.len();
    let date_off = data_off;
    data_off += date.len();
    let sw_off = if sw_inline {
        0
    } else {
        let o = data_off;
        data_off += sw_bytes.len();
        o
    };
    let mn_off = if maker_note {
        let o = data_off;
        data_off += mn.len();
        o
    } else {
        0
    };
    let total = data_off;

    let mut tiff = vec![0u8; total];
    tiff[0..2].copy_from_slice(b"II");
    tiff[2..4].copy_from_slice(&42u16.to_le_bytes());
    tiff[4..8].copy_from_slice(&(ifd0_off as u32).to_le_bytes());

    let dim = |v: u32| -> (u16, u32, [u8; 4]) {
        if dim_type == 3 {
            (3u16, 1u32, short_val(v as u16))
        } else {
            (4u16, 1u32, long_val(v))
        }
    };

    let mut p = ifd0_off;
    tiff[p..p + 2].copy_from_slice(&(ifd0_entries as u16).to_le_bytes());
    p += 2;
    let (wt, wc, wv) = dim(width);
    put_entry(&mut tiff, p, 0x0100, wt, wc, wv);
    p += 12;
    let (ht, hc, hv) = dim(height);
    put_entry(&mut tiff, p, 0x0101, ht, hc, hv);
    p += 12;
    put_entry(&mut tiff, p, 0x010F, 2, make.len() as u32, long_val(make_off as u32));
    p += 12;
    put_entry(&mut tiff, p, 0x0110, 2, model.len() as u32, long_val(model_off as u32));
    p += 12;
    put_entry(&mut tiff, p, 0x0112, 3, 1, short_val(orientation));
    p += 12;
    if sw_inline {
        put_entry(&mut tiff, p, 0x0131, 2, sw_bytes.len() as u32, ascii_inline(&sw_bytes));
    } else {
        put_entry(&mut tiff, p, 0x0131, 2, sw_bytes.len() as u32, long_val(sw_off as u32));
    }
    p += 12;
    put_entry(&mut tiff, p, 0x8769, 4, 1, long_val(exif_off as u32));
    p += 12;
    debug_assert_eq!(p, ifd0_off + 2 + ifd0_entries * 12);

    let mut q = exif_off;
    tiff[q..q + 2].copy_from_slice(&(exif_entries as u16).to_le_bytes());
    q += 2;
    put_entry(&mut tiff, q, 0x9003, 2, date.len() as u32, long_val(date_off as u32));
    q += 12;
    if maker_note {
        put_entry(&mut tiff, q, 0x927C, 7, mn.len() as u32, long_val(mn_off as u32));
        q += 12;
    }
    let (xw_t, xw_c, xw_v) = dim(width);
    put_entry(&mut tiff, q, 0xA002, xw_t, xw_c, xw_v);
    q += 12;
    let (yh_t, yh_c, yh_v) = dim(height);
    put_entry(&mut tiff, q, 0xA003, yh_t, yh_c, yh_v);

    tiff[make_off..make_off + make.len()].copy_from_slice(make);
    tiff[model_off..model_off + model.len()].copy_from_slice(model);
    tiff[date_off..date_off + date.len()].copy_from_slice(date);
    if !sw_inline {
        tiff[sw_off..sw_off + sw_bytes.len()].copy_from_slice(&sw_bytes);
    }
    if maker_note {
        tiff[mn_off..mn_off + mn.len()].copy_from_slice(&mn);
    }

    let mut app1 = Vec::with_capacity(6 + tiff.len());
    app1.extend_from_slice(b"Exif\0\0");
    app1.extend_from_slice(&tiff);
    app1
}

/// Locate a byte subsequence.
pub fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}
