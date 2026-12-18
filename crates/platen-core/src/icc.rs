use std::sync::Arc;

use lcms2::{Intent, PixelFormat, Profile, Transform};

use crate::error::{Error, Result};

/// ICC profile bytes plus a human-readable description and colorimetric helpers.
#[derive(Clone, Debug)]
pub struct IccProfile {
    raw: Vec<u8>,
    description: String,
}

impl IccProfile {
    pub fn from_bytes(raw: Vec<u8>) -> Self {
        let description = parse_description(&raw).unwrap_or_else(|| "Unlabeled RGB profile".into());
        Self { raw, description }
    }

    pub fn raw(&self) -> &[u8] {
        &self.raw
    }

    pub fn description(&self) -> &str {
        &self.description
    }

    pub fn is_srgb(&self) -> bool {
        let d = self.description.to_ascii_lowercase();
        d.contains("srgb") && !d.contains("p3")
    }

    /// Build an lcms2 transform from sRGB (the design-token space) into this profile.
    pub fn srgb_to_self_transform(&self) -> Result<Transform<[u8; 3], [u8; 3]>> {
        let src = Profile::new_srgb();
        let dst = Profile::new_icc(&self.raw)?;
        Ok(Transform::new(&src, PixelFormat::RGB_8, &dst, PixelFormat::RGB_8, Intent::Perceptual)?)
    }

    /// Build an lcms2 transform from this profile into sRGB (for previews).
    pub fn self_to_srgb_transform(&self) -> Result<Transform<[u8; 3], [u8; 3]>> {
        let src = Profile::new_icc(&self.raw)?;
        let dst = Profile::new_srgb();
        Ok(Transform::new(&src, PixelFormat::RGB_8, &dst, PixelFormat::RGB_8, Intent::Perceptual)?)
    }

    /// Convert design-space sRGB colors into the profile's encoded RGB values.
    pub fn convert_srgb_to_self(&self, colors: &[[u8; 3]]) -> Result<Vec<[u8; 3]>> {
        if self.is_srgb() {
            return Ok(colors.to_vec());
        }
        let transform = self.srgb_to_self_transform()?;
        let mut out = colors.to_vec();
        transform.transform_pixels(colors, &mut out);
        Ok(out)
    }

    /// Convert interleaved RGB8 pixels from this profile into sRGB for display previews.
    pub fn convert_pixels_to_srgb(&self, rgb: &mut [u8]) -> Result<()> {
        if self.is_srgb() {
            return Ok(());
        }
        let n = rgb.len() / 3;
        if n == 0 {
            return Ok(());
        }
        let transform = self.self_to_srgb_transform()?;
        // lcms2 accepts byte slices without alignment requirements for RGB8.
        let src: &[[u8; 3]] = unsafe { std::slice::from_raw_parts(rgb.as_ptr() as *const [u8; 3], n) };
        let dst: &mut [[u8; 3]] = unsafe { std::slice::from_raw_parts_mut(rgb.as_mut_ptr() as *mut [u8; 3], n) };
        transform.transform_pixels(src, dst);
        Ok(())
    }

    /// Convert interleaved RGB8 pixels from this profile into a freshly allocated sRGB buffer.
    pub fn pixels_to_srgb(&self, rgb: &[u8]) -> Result<Vec<u8>> {
        if self.is_srgb() {
            return Ok(rgb.to_vec());
        }
        let mut out = rgb.to_vec();
        self.convert_pixels_to_srgb(&mut out)?;
        Ok(out)
    }
}

/// Parse the ICC `desc` (v2) or `mluc` (v4) tag for a readable profile name.
fn parse_description(raw: &[u8]) -> Option<String> {
    if raw.len() < 132 || &raw[36..40] != b"acsp" {
        return None;
    }
    let tag_count = u32::from_be_bytes(raw[128..132].try_into().ok()?) as usize;
    for i in 0..tag_count {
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
            if data.len() < 12 {
                return None;
            }
            let count = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
            let start = 12usize;
            let stop = (start + count).min(data.len());
            let text = String::from_utf8_lossy(&data[start..stop]).trim_matches('\0').trim().to_string();
            if !text.is_empty() {
                return Some(text);
            }
        } else if kind == b"mluc" {
            if data.len() < 16 {
                return None;
            }
            let records = u32::from_be_bytes(data[8..12].try_into().ok()?) as usize;
            let rec_len = u32::from_be_bytes(data[12..16].try_into().ok()?) as usize;
            let stride = rec_len.max(12);
            for r in 0..records.min(8) {
                let Some(base) = r.checked_mul(stride).and_then(|v| v.checked_add(16)) else {
                    break;
                };
                if base + 12 > data.len() {
                    break;
                }
                let len = u32::from_be_bytes(data[base..base + 4].try_into().ok()?) as usize;
                let off = u32::from_be_bytes(data[base + 4..base + 8].try_into().ok()?) as usize;
                let lang = &data[base + 8..base + 10];
                let Some(end) = off.checked_add(len) else {
                    continue;
                };
                if end <= data.len() && (lang == b"en" || r == 0) {
                    let units: Vec<u16> = data[off..end]
                        .chunks_exact(2)
                        .map(|c| u16::from_be_bytes([c[0], c[1]]))
                        .collect();
                    let text = String::from_utf16_lossy(&units);
                    let text = text.trim_matches('\0').trim().to_string();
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
        Some(p) if !p.is_srgb() => p.convert_srgb_to_self(&srgb)?,
        _ => srgb.to_vec(),
    };
    Ok(ResolvedPalette {
        background: converted[0],
        ink: converted[1],
        muted: converted[2],
        hairline: converted[3],
    })
}

pub type SharedProfile = Arc<IccProfile>;

#[allow(dead_code)]
pub fn ensure_rgb_profile(raw: &[u8]) -> Result<()> {
    if raw.len() < 132 || &raw[36..40] != b"acsp" {
        return Err(Error::Icc("not an ICC profile".into()));
    }
    Ok(())
}
