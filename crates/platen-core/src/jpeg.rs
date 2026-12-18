use crate::error::{Error, Result};

pub const EXIF_PREFIX: &[u8] = b"Exif\0\0";
pub const ICC_PREFIX: &[u8] = b"ICC_PROFILE\0";
pub const JFIF_PREFIX: &[u8] = b"JFIF\0";
/// Maximum ICC chunk payload: 65533 (max segment payload) - 14 (ICC prefix + sequence).
const ICC_CHUNK: usize = 65_533 - 14;

#[derive(Clone, Debug, Default)]
pub struct JpegInfo {
    pub width: u32,
    pub height: u32,
    pub components: u8,
    pub precision: u8,
    /// Complete APP1 payload including the `Exif\0\0` prefix.
    pub exif_app1: Option<Vec<u8>>,
    /// Reassembled ICC profile bytes (without APP2 framing).
    pub icc: Option<Vec<u8>>,
    pub jfif_density: Option<(u16, u16, u16)>,
    pub icc_chunks: usize,
    /// Other APPn / COM segments carried into exports verbatim, in file order:
    /// XMP APP1, IPTC/Photoshop APP13, FlashPix APP2, APP3..APP15 and source
    /// comments. Excluded: segments Platen rebuilds (JFIF APP0, Exif APP1, ICC
    /// APP2, its own COM) and segments bound to the source codestream, see
    /// [`codestream_bound_segment`].
    pub extra_segments: Vec<(u8, Vec<u8>)>,
    /// Human-readable list of source segments that exports deliberately drop.
    pub dropped_segments: Vec<String>,
    /// Whether the marker scan reached SOS (or EOI). False means `data` ended
    /// inside the header, e.g. a truncated head read.
    pub reached_scan: bool,
}

/// Segments describing the *source* codestream or file layout rather than the
/// photograph. Copying them onto a re-encoded file makes them lie:
///
/// - Adobe APP14 declares the colour transform of the stored samples
///   (0 = RGB/CMYK without YCbCr). Platen always writes YCbCr; decoders that
///   honour APP14 over JFIF (Apple ImageIO) would misread every pixel.
/// - MPF APP2 indexes secondary images by byte offset after the primary EOI.
///   Platen writes only the primary image, so the offsets would point into
///   the new scan data.
pub fn codestream_bound_segment(marker: u8, payload: &[u8]) -> Option<&'static str> {
    match marker {
        0xEE if payload.starts_with(b"Adobe") => Some("APP14 Adobe colour transform"),
        0xE2 if payload.starts_with(b"MPF\0") => Some("APP2 MPF multi-picture index"),
        _ => None,
    }
}

fn u16_be(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]))
}

fn is_sof(marker: u8) -> bool {
    matches!(
        marker,
        0xC0 | 0xC1 | 0xC2 | 0xC3 | 0xC5 | 0xC6 | 0xC7 | 0xC9 | 0xCA | 0xCB | 0xCD | 0xCE | 0xCF
    )
}

/// Parse the marker segments of a JPEG stream up to the start of scan.
pub fn parse(data: &[u8]) -> Result<JpegInfo> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err(Error::Jpeg("missing JPEG SOI marker".into()));
    }
    let mut info = JpegInfo::default();
    let mut icc_parts: Vec<(u8, u8, Vec<u8>)> = Vec::new();
    let mut pos = 2usize;
    while pos + 1 < data.len() {
        if data[pos] != 0xFF {
            return Err(Error::Jpeg(format!("expected marker at byte {pos}")));
        }
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        match marker {
            0xD8 | 0x01 | 0xD0..=0xD7 => continue,
            0xD9 | 0xDA => {
                info.reached_scan = true;
                break;
            }
            _ => {}
        }
        let seg_len = u16_be(data, pos)
            .ok_or_else(|| Error::Jpeg("truncated segment length".into()))? as usize;
        if seg_len < 2 || pos + seg_len > data.len() {
            return Err(Error::Jpeg(format!("invalid segment length {seg_len} at byte {pos}")));
        }
        let payload = &data[pos + 2..pos + seg_len];
        match marker {
            0xE0 => {
                if payload.starts_with(JFIF_PREFIX) && payload.len() >= 14 {
                    let units = payload[7] as u16;
                    let (xd, yd) = (u16::from_be_bytes([payload[8], payload[9]]), u16::from_be_bytes([payload[10], payload[11]]));
                    info.jfif_density = Some((units, xd, yd));
                }
            }
            0xE1 if payload.starts_with(EXIF_PREFIX) => {
                if info.exif_app1.is_none() {
                    info.exif_app1 = Some(payload.to_vec());
                }
            }
            0xE2 if payload.starts_with(ICC_PREFIX) && payload.len() >= 14 => {
                icc_parts.push((payload[12], payload[13], payload[14..].to_vec()));
            }
            0xFE if payload == crate::render::PLATEN_COMMENT.as_bytes() => {}
            0xE1..=0xEF | 0xFE => match codestream_bound_segment(marker, payload) {
                Some(reason) => info.dropped_segments.push(reason.to_string()),
                None => info.extra_segments.push((marker, payload.to_vec())),
            },
            m if is_sof(m) => {
                if payload.len() >= 6 {
                    info.precision = payload[0];
                    info.height = u16::from_be_bytes([payload[1], payload[2]]) as u32;
                    info.width = u16::from_be_bytes([payload[3], payload[4]]) as u32;
                    info.components = payload[5];
                }
            }
            _ => {}
        }
        pos += seg_len;
    }
    if info.width == 0 || info.height == 0 {
        return Err(Error::Jpeg("JPEG header has no frame dimensions".into()));
    }
    if !icc_parts.is_empty() {
        let total = icc_parts[0].1;
        if icc_parts.iter().all(|p| p.1 == total) && icc_parts.len() == total as usize {
            icc_parts.sort_by_key(|p| p.0);
            if icc_parts.iter().enumerate().all(|(i, p)| p.0 as usize == i + 1) {
                let mut merged = Vec::with_capacity(icc_parts.iter().map(|p| p.2.len()).sum());
                for p in &icc_parts {
                    merged.extend_from_slice(&p.2);
                }
                info.icc = Some(merged);
                info.icc_chunks = total as usize;
            }
        }
    }
    Ok(info)
}

/// Return the encoded image body, starting at the first non-APP/COM marker
/// (normally DQT). Used to replace codec-generated application segments.
pub fn scan_body(encoded: &[u8]) -> Result<&[u8]> {
    if encoded.len() < 4 || encoded[0] != 0xFF || encoded[1] != 0xD8 {
        return Err(Error::Jpeg("encoder output missing SOI".into()));
    }
    let mut pos = 2usize;
    while pos + 1 < encoded.len() {
        let start = pos;
        if encoded[pos] != 0xFF {
            return Err(Error::Jpeg("encoder output has invalid marker structure".into()));
        }
        while pos < encoded.len() && encoded[pos] == 0xFF {
            pos += 1;
        }
        if pos >= encoded.len() {
            break;
        }
        let marker = encoded[pos];
        pos += 1;
        if marker == 0xDA {
            return Ok(&encoded[start..]);
        }
        let keep = !matches!(marker, 0xE0..=0xEF | 0xFE);
        if keep {
            return Ok(&encoded[start..]);
        }
        let seg_len = u16_be(encoded, pos)
            .ok_or_else(|| Error::Jpeg("truncated encoder segment".into()))? as usize;
        if seg_len < 2 || pos + seg_len > encoded.len() {
            return Err(Error::Jpeg("invalid encoder segment length".into()));
        }
        pos += seg_len;
    }
    Err(Error::Jpeg("encoder output has no scan".into()))
}

fn push_segment(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    debug_assert!(payload.len() <= u16::MAX as usize - 2);
    out.push(0xFF);
    out.push(marker);
    out.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(payload);
}

pub fn jfif_payload(dpi: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(14);
    p.extend_from_slice(JFIF_PREFIX);
    p.extend_from_slice(&[1, 1, 1]); // v1.01, dots per inch
    p.extend_from_slice(&dpi.to_be_bytes());
    p.extend_from_slice(&dpi.to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p
}

/// Assemble the final JPEG from a TurboJPEG-encoded stream and Platen-owned
/// metadata segments. The ICC bytes are embedded verbatim (chunked if large).
pub fn assemble(
    encoded: &[u8],
    exif_app1: Option<&[u8]>,
    icc: Option<&[u8]>,
    dpi: u16,
    comment: &str,
) -> Result<Vec<u8>> {
    assemble_with_extras(encoded, exif_app1, icc, &[], dpi, comment)
}

/// Like [`assemble`], additionally re-emitting preserved APPn / COM segments
/// (XMP APP1, IPTC APP13, FlashPix APP2, source comments, …) verbatim in their
/// original order, before Platen's own comment segment.
pub fn assemble_with_extras(
    encoded: &[u8],
    exif_app1: Option<&[u8]>,
    icc: Option<&[u8]>,
    extras: &[(u8, Vec<u8>)],
    dpi: u16,
    comment: &str,
) -> Result<Vec<u8>> {
    let body = scan_body(encoded)?;
    let extras_bytes: usize = extras.iter().map(|(_, p)| p.len() + 4).sum();
    let mut out = Vec::with_capacity(body.len() + 4096 + extras_bytes + icc.map_or(0, |i| i.len()) + exif_app1.map_or(0, |e| e.len()));
    out.extend_from_slice(&[0xFF, 0xD8]);
    push_segment(&mut out, 0xE0, &jfif_payload(dpi));
    if let Some(exif) = exif_app1 {
        if exif.len() <= 65_533 {
            push_segment(&mut out, 0xE1, exif);
        } else {
            return Err(Error::Metadata("EXIF segment exceeds 64 KiB".into()));
        }
    }
    if let Some(icc) = icc {
        let chunks: Vec<&[u8]> = icc.chunks(ICC_CHUNK).collect();
        let total = chunks.len();
        if total > 255 {
            return Err(Error::Icc("ICC profile needs more than 255 chunks".into()));
        }
        for (i, chunk) in chunks.iter().enumerate() {
            let mut payload = Vec::with_capacity(14 + chunk.len());
            payload.extend_from_slice(ICC_PREFIX);
            payload.push((i + 1) as u8);
            payload.push(total as u8);
            payload.extend_from_slice(chunk);
            push_segment(&mut out, 0xE2, &payload);
        }
    }
    for (marker, payload) in extras {
        if !matches!(marker, 0xE1..=0xEF | 0xFE) || payload.len() > 65_533 {
            return Err(Error::Jpeg(format!("cannot carry segment 0xFF{marker:02X} of {} bytes", payload.len())));
        }
        if *marker == 0xFE && payload == comment.as_bytes() {
            continue;
        }
        push_segment(&mut out, *marker, payload);
    }
    if !comment.is_empty() {
        push_segment(&mut out, 0xFE, comment.as_bytes());
    }
    out.extend_from_slice(body);
    Ok(out)
}
