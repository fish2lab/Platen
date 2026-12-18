use std::sync::OnceLock;

use lcms2::{Intent, PixelFormat, Profile, Transform};

use crate::error::{Error, Result};

/// The data colour space an ICC profile declares in its header (bytes 16..20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IccColorSpace {
    Rgb,
    Gray,
    Cmyk,
    Other([u8; 4]),
}

impl IccColorSpace {
    pub fn label(self) -> String {
        match self {
            IccColorSpace::Rgb => "RGB".into(),
            IccColorSpace::Gray => "GRAY".into(),
            IccColorSpace::Cmyk => "CMYK".into(),
            IccColorSpace::Other(sig) => String::from_utf8_lossy(&sig).trim().to_string(),
        }
    }
}

/// ICC profile bytes plus a human-readable description and colorimetric helpers.
#[derive(Clone, Debug)]
pub struct IccProfile {
    raw: Vec<u8>,
    description: String,
    /// Lazily computed: does this profile encode colours like sRGB?
    srgb_identity: OnceLock<bool>,
}

impl IccProfile {
    pub fn from_bytes(raw: Vec<u8>) -> Self {
        let description = parse_description(&raw).unwrap_or_else(|| "Unlabeled profile".into());
        Self { raw, description, srgb_identity: OnceLock::new() }
    }

    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn color_space(&self) -> IccColorSpace {
        match self.raw.get(16..20) {
            Some(b"RGB ") => IccColorSpace::Rgb,
            Some(b"GRAY") => IccColorSpace::Gray,
            Some(b"CMYK") => IccColorSpace::Cmyk,
            Some(sig) => IccColorSpace::Other(sig.try_into().unwrap_or([b'?'; 4])),
            None => IccColorSpace::Other(*b"????"),
        }
    }

    /// True when the profile encodes RGB values the way sRGB does, so sRGB
    /// pixels and design tokens can pass through without a transform.
    ///
    /// Decided colorimetrically: probe colours are pushed through
    /// profile → sRGB and must come back within one code value. Names are only
    /// a fallback for profiles lcms cannot parse ("Linear sRGB" or
    /// "sRGB-elle-V4-g10" would fool a name test; a probe cannot be fooled).
    pub fn is_srgb(&self) -> bool {
        *self.srgb_identity.get_or_init(|| {
            if self.color_space() != IccColorSpace::Rgb {
                return false;
            }
            match self.self_to_srgb_transform() {
                Ok(t) => {
                    let probes = srgb_probe_colors();
                    let mut out = probes.clone();
                    t.transform_pixels(&probes, &mut out);
                    probes.iter().zip(&out).all(|(a, b)| a.iter().zip(b).all(|(x, y)| x.abs_diff(*y) <= 1))
                }
                Err(_) => {
                    let d = self.description.to_ascii_lowercase();
                    d.contains("srgb") && !d.contains("linear") && !d.contains("p3")
                }
            }
        })
    }

    fn srgb_to_self_transform(&self) -> Result<Transform<[u8; 3], [u8; 3]>> {
        let src = Profile::new_srgb();
        let dst = Profile::new_icc(&self.raw)?;
        Ok(Transform::new(&src, PixelFormat::RGB_8, &dst, PixelFormat::RGB_8, Intent::Perceptual)?)
    }

    fn self_to_srgb_transform(&self) -> Result<Transform<[u8; 3], [u8; 3]>> {
        let src = Profile::new_icc(&self.raw)?;
        let dst = Profile::new_srgb();
        Ok(Transform::new(&src, PixelFormat::RGB_8, &dst, PixelFormat::RGB_8, Intent::Perceptual)?)
    }

    /// Convert design-space sRGB colors into the profile's encoded RGB values.
    pub fn convert_srgb_to_self(&self, colors: &[[u8; 3]]) -> Result<Vec<[u8; 3]>> {
        if self.is_srgb() {
            return Ok(colors.to_vec());
        }
        if self.color_space() != IccColorSpace::Rgb {
            return Err(Error::Icc(format!("cannot encode RGB mat colours in a {} profile", self.color_space().label())));
        }
        let transform = self.srgb_to_self_transform()?;
        let mut out = colors.to_vec();
        transform.transform_pixels(colors, &mut out);
        Ok(out)
    }

    /// Build a converter from this profile's encoding into sRGB, or `None`
    /// when the pixels already are sRGB. RGB and GRAY profiles are supported;
    /// gray pixels are read from the R channel of decoded RGB (libjpeg
    /// replicates the single channel).
    pub fn srgb_converter(&self) -> Result<Option<SrgbConverter>> {
        match self.color_space() {
            IccColorSpace::Rgb if self.is_srgb() => Ok(None),
            IccColorSpace::Rgb => Ok(Some(SrgbConverter::Rgb(self.self_to_srgb_transform()?))),
            IccColorSpace::Gray => {
                let src = Profile::new_icc(&self.raw)?;
                let dst = Profile::new_srgb();
                let t = Transform::new(&src, PixelFormat::GRAY_8, &dst, PixelFormat::RGB_8, Intent::Perceptual)?;
                Ok(Some(SrgbConverter::Gray(t)))
            }
            other => Err(Error::Icc(format!("{} ICC profiles are not supported", other.label()))),
        }
    }

    /// Convert interleaved RGB8 pixels from this profile into sRGB in place.
    pub fn convert_pixels_to_srgb(&self, rgb: &mut [u8]) -> Result<()> {
        if let Some(conv) = self.srgb_converter()? {
            conv.convert(rgb);
        }
        Ok(())
    }
}

/// A prepared profile → sRGB transform for interleaved RGB8 buffers.
pub enum SrgbConverter {
    Rgb(Transform<[u8; 3], [u8; 3]>),
    Gray(Transform<u8, [u8; 3]>),
}

impl SrgbConverter {
    /// Convert a run of interleaved RGB8 pixels in place.
    pub fn convert(&self, rgb: &mut [u8]) {
        let px = as_rgb_pixels_mut(rgb);
        match self {
            SrgbConverter::Rgb(t) => t.transform_in_place(px),
            SrgbConverter::Gray(t) => {
                // Bound the scratch buffer so 100MP rows / images never double memory.
                for chunk in px.chunks_mut(1 << 16) {
                    let gray: Vec<u8> = chunk.iter().map(|p| p[0]).collect();
                    t.transform_pixels(&gray, chunk);
                }
            }
        }
    }
}

/// View an interleaved RGB8 byte buffer as pixels (trailing partial pixel ignored).
fn as_rgb_pixels_mut(rgb: &mut [u8]) -> &mut [[u8; 3]] {
    let n = rgb.len() / 3;
    // SAFETY: [u8; 3] has alignment 1 and size 3; `n * 3 <= rgb.len()`.
    unsafe { std::slice::from_raw_parts_mut(rgb.as_mut_ptr() as *mut [u8; 3], n) }
}

fn srgb_probe_colors() -> Vec<[u8; 3]> {
    let mut v = Vec::with_capacity(32);
    for &a in &[0u8, 18, 64, 128, 192, 240, 255] {
        v.push([a, a, a]);
    }
    v.extend_from_slice(&[[255, 0, 0], [0, 255, 0], [0, 0, 255], [200, 60, 30], [30, 160, 90], [60, 70, 200], [248, 246, 241], [21, 21, 20]]);
    v
}

/// ICC bytes of lcms2's built-in sRGB profile, embedded when Platen has to
/// convert pixels into sRGB (gray sources).
pub fn srgb_profile_bytes() -> &'static [u8] {
    static BYTES: OnceLock<Vec<u8>> = OnceLock::new();
    BYTES.get_or_init(|| Profile::new_srgb().icc().unwrap_or_default())
}

/// Parse the ICC `desc` (v2) or `mluc` (v4) tag for a readable profile name.
fn parse_description(raw: &[u8]) -> Option<String> {
    if raw.len() < 132 || &raw[36..40] != b"acsp" {
        return None;
    }
    let tag_count = u32::from_be_bytes(raw[128..132].try_into().ok()?) as usize;
    for i in 0..tag_count.min(1024) {
        let at = 132 + i * 12;
        let sig = raw.get(at..at + 4)?;
        if sig != b"desc" {
            continue;
        }
        let off = u32::from_be_bytes(raw.get(at + 4..at + 8)?.try_into().ok()?) as usize;
        let len = u32::from_be_bytes(raw.get(at + 8..at + 12)?.try_into().ok()?) as usize;
        let end = off.checked_add(len)?.min(raw.len());
        let data = raw.get(off..end)?;
        if data.len() < 8 {
            return None;
        }
        let kind = &data[0..4];
        if kind == b"desc" || kind == b"text" {
            // v2 textDescriptionType: sig(4), reserved(4), ASCII count(4), bytes…
            let count = u32::from_be_bytes(data.get(8..12)?.try_into().ok()?) as usize;
            let stop = 12usize.saturating_add(count).min(data.len());
            let text = String::from_utf8_lossy(&data[12..stop]).trim_matches('\0').trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        } else if kind == b"mluc" {
            let records = u32::from_be_bytes(data.get(8..12)?.try_into().ok()?) as usize;
            let rec_len = u32::from_be_bytes(data.get(12..16)?.try_into().ok()?) as usize;
            let stride = rec_len.max(12);
            for r in 0..records.min(8) {
                let Some(rec) = r.checked_mul(stride).and_then(|v| v.checked_add(16)).and_then(|b| data.get(b..b.checked_add(12)?)) else {
                    break;
                };
                let len = u32::from_be_bytes(rec[4..8].try_into().ok()?) as usize;
                let off = u32::from_be_bytes(rec[8..12].try_into().ok()?) as usize;
                let lang = &rec[0..2];
                let Some(text) = off.checked_add(len).and_then(|end| data.get(off..end)) else {
                    continue;
                };
                if lang == b"en" || r == 0 {
                    let units: Vec<u16> = text.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
                    let text = String::from_utf16_lossy(&units).trim_matches('\0').trim().to_string();
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
        }
    }
    None
}

/// A resolved color set in the output profile's RGB space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ResolvedPalette {
    pub background: [u8; 3],
    pub ink: [u8; 3],
    pub muted: [u8; 3],
    pub hairline: [u8; 3],
}

/// Convert sRGB design colors into the target profile, or identity when no profile exists.
pub fn resolve_palette(profile: Option<&IccProfile>, srgb: [[u8; 3]; 4]) -> Result<ResolvedPalette> {
    let converted: Vec<[u8; 3]> = match profile {
        Some(p) => p.convert_srgb_to_self(&srgb)?,
        None => srgb.to_vec(),
    };
    Ok(ResolvedPalette { background: converted[0], ink: converted[1], muted: converted[2], hairline: converted[3] })
}
