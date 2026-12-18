use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use turbojpeg::Decompressor;

use crate::error::{Error, Result};
use crate::exif_meta::{parse_metadata, PhotoMetadata};
use crate::icc::{resolve_palette, srgb_profile_bytes, IccColorSpace, IccProfile, ResolvedPalette};
use crate::image::{decode_jpeg_full, decode_jpeg_into, orient_into, oriented_size, RgbImage};
use crate::jpeg::{self, JpegInfo};
use crate::layout::MatSurface;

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

/// How an export encodes its samples and which ICC profile it embeds.
#[derive(Clone, Debug)]
pub enum ExportColor {
    /// No source ICC: samples pass through untagged and mats use the sRGB
    /// design tokens, which is how untagged JPEGs are displayed anyway.
    Untagged,
    /// RGB ICC: samples stay in the source space, mat colours are converted
    /// into it and the ICC bytes are copied verbatim.
    Source(IccProfile),
    /// GRAY ICC: a gray profile cannot describe a warm RGB mat, so samples are
    /// converted to sRGB through the source profile and lcms' sRGB profile is
    /// embedded instead.
    GrayToSrgb(IccProfile),
}

impl ExportColor {
    /// ICC bytes the export embeds.
    pub fn output_icc(&self) -> Option<&[u8]> {
        match self {
            ExportColor::Untagged => None,
            ExportColor::Source(p) => Some(p.raw()),
            ExportColor::GrayToSrgb(_) => Some(srgb_profile_bytes()),
        }
    }

    /// Mat colours resolved into the export's sample encoding.
    pub fn palette(&self, surface: MatSurface) -> Result<ResolvedPalette> {
        let p = surface.palette();
        let tokens = [p.background, p.ink, p.muted, p.hairline];
        match self {
            ExportColor::Source(profile) => resolve_palette(Some(profile), tokens),
            ExportColor::Untagged | ExportColor::GrayToSrgb(_) => resolve_palette(None, tokens),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            ExportColor::Untagged => "untagged (no ICC)".into(),
            ExportColor::Source(p) => format!("{} (verbatim)", p.description()),
            ExportColor::GrayToSrgb(p) => format!("{} → sRGB", p.description()),
        }
    }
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
    // The head is only trustworthy if the marker scan reached SOS: a cut that
    // happens to fall on a segment boundary would otherwise parse "fine" and
    // silently lose later ICC chunks or XMP.
    match jpeg::parse(&buf) {
        Ok(info) if info.reached_scan || filled as u64 == len => Ok(buf),
        _ if filled as u64 == len => Ok(buf),
        _ => Ok(std::fs::read(path)?),
    }
}

impl PhotoSource {
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref().to_path_buf();
        let head = read_jpeg_head(&path)?;
        let file_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(head.len() as u64);
        let mut src = Self::from_bytes(path, &head)?;
        src.file_bytes = file_bytes;
        Ok(src)
    }

    pub fn from_bytes(path: impl Into<PathBuf>, bytes: &[u8]) -> Result<Self> {
        let info = jpeg::parse(bytes)?;
        let metadata = parse_metadata(&info);
        let icc = info.icc.clone().map(IccProfile::from_bytes);
        Ok(Self { path: path.into(), metadata, icc, exif_app1: info.exif_app1.clone(), jpeg: info, file_bytes: bytes.len() as u64 })
    }

    /// Displayed (orientation-corrected) pixel size.
    pub fn display_size(&self) -> (u32, u32) {
        oriented_size(self.jpeg.width, self.jpeg.height, self.metadata.orientation)
    }

    /// Decide how this photo's colours are carried into an export, rejecting
    /// inputs Platen cannot represent faithfully.
    pub fn export_color(&self) -> Result<ExportColor> {
        let unsupported = |reason: String| Error::Unsupported { path: self.path.clone(), reason };
        if !matches!(self.jpeg.components, 1 | 3) {
            return Err(unsupported(format!("{}-channel (CMYK) JPEG; export it as RGB or grayscale", self.jpeg.components)));
        }
        if self.jpeg.precision > 8 {
            return Err(unsupported(format!("{}-bit JPEG", self.jpeg.precision)));
        }
        Ok(match &self.icc {
            None => ExportColor::Untagged,
            Some(p) => match p.color_space() {
                IccColorSpace::Rgb => ExportColor::Source(p.clone()),
                IccColorSpace::Gray => ExportColor::GrayToSrgb(p.clone()),
                other => return Err(unsupported(format!("{} ICC profile", other.label()))),
            },
        })
    }

    /// Decode the full-resolution photo upright and in the export's colour
    /// encoding straight into `dst` (rows `pitch` bytes apart), which must hold
    /// `display_size()` pixels.
    pub fn decode_export_into(&self, bytes: &[u8], color: &ExportColor, dst: &mut [u8], pitch: usize) -> Result<()> {
        let (dw, dh) = self.display_size();
        let orientation = self.metadata.orientation;
        if (2..=8).contains(&orientation) {
            let decoded = decode_jpeg_full(bytes)?;
            if (decoded.width, decoded.height) != (self.jpeg.width, self.jpeg.height) {
                return Err(Error::Jpeg("decoded size differs from header".into()));
            }
            orient_into(&decoded, orientation, dst, pitch);
        } else {
            let mut dec = Decompressor::new()?;
            let header = dec.read_header(bytes)?;
            if (header.width as u32, header.height as u32) != (dw, dh) {
                return Err(Error::Jpeg("decoded size differs from header".into()));
            }
            decode_jpeg_into(&mut dec, bytes, &header, dst, pitch)?;
        }
        if let ExportColor::GrayToSrgb(profile) = color {
            if let Some(conv) = profile.srgb_converter()? {
                let row = dw as usize * 3;
                dst.chunks_mut(pitch).take(dh as usize).for_each(|r| conv.convert(&mut r[..row]));
            }
        }
        Ok(())
    }

    /// Full-resolution pixels exactly as an export embeds them (used by pixel verification).
    pub fn decode_export_pixels(&self, bytes: &[u8]) -> Result<RgbImage> {
        let color = self.export_color()?;
        let (w, h) = self.display_size();
        let mut img = RgbImage::new(w, h);
        let pitch = img.pitch();
        self.decode_export_into(bytes, &color, &mut img.pixels, pitch)?;
        Ok(img)
    }
}

/// List supported image files in a directory, sorted naturally by file name.
pub fn list_photos(dir: &Path) -> Result<Vec<PathBuf>> {
    if !dir.exists() {
        return Err(Error::Unsupported { path: dir.to_path_buf(), reason: "directory does not exist".into() });
    }
    let mut paths: Vec<PathBuf> = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_file() && is_jpeg_name(&path) {
            paths.push(path);
        }
    }
    paths.sort_by(|a, b| natural_cmp(&file_name_lossy(a), &file_name_lossy(b)));
    Ok(paths)
}

/// `*.jpg|jpeg|jpe` (any case), excluding dotfiles such as AppleDouble `._x.jpg`.
pub fn is_jpeg_name(path: &Path) -> bool {
    let name = file_name_lossy(path);
    if name.starts_with('.') {
        return false;
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    matches!(ext.as_str(), "jpg" | "jpeg" | "jpe")
}

pub fn file_name_lossy(path: &Path) -> String {
    path.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut ai, mut bi) = (a.as_bytes(), b.as_bytes());
    while !ai.is_empty() && !bi.is_empty() {
        if ai[0].is_ascii_digit() && bi[0].is_ascii_digit() {
            let an = ai.iter().take_while(|c| c.is_ascii_digit()).count();
            let bn = bi.iter().take_while(|c| c.is_ascii_digit()).count();
            // Compare digit runs numerically without parsing (no overflow on
            // long runs): strip leading zeros, then longer run is larger.
            let at = trim_zeros(&ai[..an]);
            let bt = trim_zeros(&bi[..bn]);
            let ord = at.len().cmp(&bt.len()).then_with(|| at.cmp(bt));
            if ord != std::cmp::Ordering::Equal {
                return ord;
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

fn trim_zeros(d: &[u8]) -> &[u8] {
    let z = d.iter().take_while(|&&c| c == b'0').count();
    &d[z..]
}
