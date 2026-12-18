use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::error::{Error, Result};
use crate::exif_meta::{parse_metadata, PhotoMetadata};
use crate::icc::IccProfile;
use crate::jpeg::{self, JpegInfo};

/// File-backed photo description. Header metadata is read from the first
/// megabyte; full pixels are only decoded on demand.
#[derive(Clone, Debug)]
pub struct PhotoSource {
    pub path: PathBuf,
    pub metadata: PhotoMetadata,
    pub icc: Option<IccProfile>,
    pub exif_app1: Option<Vec<u8>>,
    pub jpeg: JpegInfo,
    pub file_bytes: u64,
}

/// Read enough of a JPEG to cover all header segments (metadata, ICC, SOF).
pub fn read_jpeg_head(path: &Path) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let cap = len.min(1024 * 1024) as usize;
    let mut buf = vec![0u8; cap];
    let mut filled = 0usize;
    while filled < cap {
        let n = file.read(&mut buf[filled..])?;
        if n == 0 {
            break;
        }
        filled += n;
    }
    buf.truncate(filled);
    // Verify that the header scan reached SOS (or EOI); otherwise read the full file.
    if jpeg::parse(&buf).is_ok() {
        Ok(buf)
    } else {
        Ok(std::fs::read(path)?)
    }
}

impl PhotoSource {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let head = read_jpeg_head(&path)?;
        let info = jpeg::parse(&head)?;
        let metadata = parse_metadata(&info);
        let icc = info.icc.clone().map(IccProfile::from_bytes);
        let file_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(head.len() as u64);
        Ok(Self { path, metadata, icc, exif_app1: info.exif_app1.clone(), jpeg: info, file_bytes })
    }

    pub fn from_bytes(path: impl Into<PathBuf>, bytes: &[u8]) -> Result<Self> {
        let info = jpeg::parse(bytes)?;
        let metadata = parse_metadata(&info);
        let icc = info.icc.clone().map(IccProfile::from_bytes);
        Ok(Self {
            path: path.into(),
            metadata,
            icc,
            exif_app1: info.exif_app1.clone(),
            jpeg: info,
            file_bytes: bytes.len() as u64,
        })
    }

    /// Full-resolution pixel decode, auto-oriented. Used by export and pixel verification.
    pub fn decode_full_oriented(&self, bytes: &[u8]) -> Result<crate::image::RgbImage> {
        let img = crate::image::decode_jpeg_full(bytes)?;
        Ok(crate::image::apply_orientation(img, self.metadata.orientation))
    }
}

/// List supported image files in a directory, sorted naturally by file name.
pub fn list_photos(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Err(Error::Unsupported { path: dir.to_path_buf(), reason: "directory does not exist".into() });
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.') {
            continue;
        }
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
        if matches!(ext.as_str(), "jpg" | "jpeg" | "jpe") {
            paths.push(path);
        }
    }
    paths.sort_by(|a, b| natural_cmp(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy()));
    Ok(paths)
}

pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut ai, mut bi) = (a.as_bytes(), b.as_bytes());
    while !ai.is_empty() && !bi.is_empty() {
        if ai[0].is_ascii_digit() && bi[0].is_ascii_digit() {
            let an = ai.iter().take_while(|c| c.is_ascii_digit()).count();
            let bn = bi.iter().take_while(|c| c.is_ascii_digit()).count();
            let av: u128 = std::str::from_utf8(&ai[..an]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            let bv: u128 = std::str::from_utf8(&bi[..bn]).ok().and_then(|s| s.parse().ok()).unwrap_or(0);
            if av != bv {
                return av.cmp(&bv);
            }
            ai = &ai[an..];
            bi = &bi[bn..];
        } else {
            let ac = ai[0].to_ascii_lowercase();
            let bc = bi[0].to_ascii_lowercase();
            if ac != bc {
                return ac.cmp(&bc);
            }
            ai = &ai[1..];
            bi = &bi[1..];
        }
    }
    ai.len().cmp(&bi.len()).then_with(|| a.cmp(b))
}
