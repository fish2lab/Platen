use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use rayon::prelude::*;
use turbojpeg::{Colorspace, DecompressHeader, Decompressor, Image as TjImage, PixelFormat, ScalingFactor, Subsamp};

use crate::error::{Error, Result};

/// Interleaved RGB8 image.
#[derive(Clone, Debug)]
pub struct RgbImage {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl RgbImage {
    pub fn new(width: u32, height: u32) -> Self {
        Self { width, height, pixels: vec![0u8; width as usize * height as usize * 3] }
    }

    pub fn from_pixels(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self> {
        if pixels.len() != width as usize * height as usize * 3 {
            return Err(Error::InvalidInput(format!("RGB buffer has {} bytes, expected {}", pixels.len(), width as usize * height as usize * 3)));
        }
        Ok(Self { width, height, pixels })
    }

    pub fn long_edge(&self) -> u32 {
        self.width.max(self.height)
    }

    pub fn pitch(&self) -> usize {
        self.width as usize * 3
    }

    /// Convert to the BGRA layout GPUI's RenderImage expects.
    pub fn to_bgra(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.width as usize * self.height as usize * 4);
        for px in self.pixels.as_chunks::<3>().0 {
            out.extend_from_slice(&[px[2], px[1], px[0], 255]);
        }
        out
    }

    /// Convert into BGRA in place, growing the buffer to 4 bytes per pixel.
    /// Viewer frames (up to 100 MP at 100%) then hold only one buffer instead
    /// of an RGB image plus a separate BGRA copy.
    pub fn into_bgra(mut self) -> Vec<u8> {
        let n = self.width as usize * self.height as usize;
        self.pixels.resize(n * 4, 0);
        for i in (0..n).rev() {
            let r = self.pixels[i * 3];
            let g = self.pixels[i * 3 + 1];
            let b = self.pixels[i * 3 + 2];
            let at = i * 4;
            self.pixels[at] = b;
            self.pixels[at + 1] = g;
            self.pixels[at + 2] = r;
            self.pixels[at + 3] = 255;
        }
        self.pixels
    }
}

/// Reject codestreams that cannot be decoded to RGB with a clear message
/// instead of libjpeg's "Unsupported color conversion request".
fn ensure_rgb_decodable(header: &DecompressHeader) -> Result<()> {
    match header.colorspace {
        Colorspace::CMYK | Colorspace::YCCK => Err(Error::Jpeg("CMYK JPEGs are not supported; export the photo as RGB or grayscale".into())),
        _ if header.is_lossless => Err(Error::Jpeg("lossless JPEGs are not supported".into())),
        _ => Ok(()),
    }
}

/// Decode a full-resolution JPEG to RGB8 using libjpeg-turbo (SIMD).
pub fn decode_jpeg_full(data: &[u8]) -> Result<RgbImage> {
    let mut dec = Decompressor::new()?;
    let header = dec.read_header(data)?;
    let mut img = RgbImage::new(header.width as u32, header.height as u32);
    let pitch = img.pitch();
    decode_jpeg_into(&mut dec, data, &header, &mut img.pixels, pitch)?;
    Ok(img)
}

/// Decode straight into a caller-provided buffer whose rows are `pitch` bytes
/// apart, e.g. the photo window of a larger canvas. This is what lets export
/// skip a separate full-size photo buffer and the copy into the canvas.
pub fn decode_jpeg_into(dec: &mut Decompressor, data: &[u8], header: &DecompressHeader, dst: &mut [u8], pitch: usize) -> Result<()> {
    ensure_rgb_decodable(header)?;
    let row = header.width * 3;
    let needed = if header.height == 0 { 0 } else { pitch * (header.height - 1) + row };
    if pitch < row || dst.len() < needed {
        return Err(Error::InvalidInput(format!("decode target too small for {}x{}", header.width, header.height)));
    }
    let img = TjImage { pixels: dst, width: header.width, height: header.height, pitch, format: PixelFormat::RGB };
    dec.decompress(data, img)?;
    Ok(())
}

/// Choose the smallest libjpeg-turbo DCT scaling factor whose long edge still
/// covers `target_long_edge`.
pub fn choose_scaling_factor(width: usize, height: usize, target_long_edge: u32) -> ScalingFactor {
    let long = width.max(height);
    if target_long_edge == 0 || target_long_edge as usize >= long {
        return ScalingFactor::ONE;
    }
    let mut best: Option<(usize, ScalingFactor)> = None;
    for factor in Decompressor::supported_scaling_factors() {
        if factor.num() > factor.denom() {
            continue;
        }
        let sl = factor.scale(width).max(factor.scale(height));
        if sl >= target_long_edge as usize && best.is_none_or(|(cur, _)| sl < cur) {
            best = Some((sl, factor));
        }
    }
    best.map(|(_, f)| f).unwrap_or(ScalingFactor::ONE)
}

/// Decode a JPEG using DCT scaling so its long edge is at least `target_long_edge`.
/// Returns the decoded RGB image and the scaling factor used.
pub fn decode_jpeg_scaled_rgb(data: &[u8], target_long_edge: u32) -> Result<(RgbImage, ScalingFactor)> {
    let mut dec = Decompressor::new()?;
    let header = dec.read_header(data)?;
    ensure_rgb_decodable(&header)?;
    let factor = choose_scaling_factor(header.width, header.height, target_long_edge);
    if factor != ScalingFactor::ONE {
        dec.set_scaling_factor(factor)?;
    }
    let scaled = header.scaled(factor);
    let mut img = RgbImage::new(scaled.width as u32, scaled.height as u32);
    let pitch = img.pitch();
    let tj = TjImage { pixels: img.pixels.as_mut_slice(), width: scaled.width, height: scaled.height, pitch, format: PixelFormat::RGB };
    dec.decompress(data, tj)?;
    Ok((img, factor))
}

/// Resize an RGB8 image with Lanczos3 (or another filter) using SIMD.
pub fn resize_rgb(src: &RgbImage, dst_w: u32, dst_h: u32, filter: FilterType) -> Result<RgbImage> {
    resize_rgb_with(src, dst_w, dst_h, ResizeAlg::Convolution(filter))
}

pub fn resize_rgb_with(src: &RgbImage, dst_w: u32, dst_h: u32, alg: ResizeAlg) -> Result<RgbImage> {
    if src.width == dst_w && src.height == dst_h {
        return Ok(src.clone());
    }
    if dst_w == 0 || dst_h == 0 || src.width == 0 || src.height == 0 {
        return Err(Error::InvalidInput("resize target has zero dimension".into()));
    }
    let src_view = fast_image_resize::images::ImageRef::new(src.width, src.height, &src.pixels, PixelType::U8x3)
        .map_err(|e| Error::InvalidInput(format!("resize source: {e}")))?;
    let mut dst = FirImage::new(dst_w, dst_h, PixelType::U8x3);
    let opts = ResizeOptions::new().resize_alg(alg);
    Resizer::new().resize(&src_view, &mut dst, Some(&opts)).map_err(|e| Error::InvalidInput(format!("resize failed: {e}")))?;
    RgbImage::from_pixels(dst_w, dst_h, dst.into_vec())
}

/// Encode RGB8 pixels to JPEG with libjpeg-turbo. Full 4:4:4 chroma is used by
/// default so fine caption text and 100MP detail survive compression.
pub fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8, subsamp: Subsamp) -> Result<Vec<u8>> {
    let mut compressor = turbojpeg::Compressor::new()?;
    compressor.set_quality(quality as i32)?;
    compressor.set_subsamp(subsamp)?;
    let image = TjImage { pixels: rgb, width: width as usize, height: height as usize, pitch: width as usize * 3, format: PixelFormat::RGB };
    Ok(compressor.compress_to_vec(image)?)
}

/// Displayed size of a `w`×`h` buffer after applying EXIF `orientation`.
pub fn oriented_size(w: u32, h: u32, orientation: u16) -> (u32, u32) {
    if matches!(orientation, 5..=8) { (h, w) } else { (w, h) }
}

/// Write `src` rotated/mirrored by EXIF `orientation` (1..=8; anything else is
/// treated as 1) into `dst`, whose rows are `pitch` bytes apart.
///
/// Every orientation is an affine map from destination (dx, dy) to a source
/// byte index `base + dx*step_x + dy*step_y`, so the inner loop is a strided
/// copy without per-pixel branching; rows run in parallel.
pub fn orient_into(src: &RgbImage, orientation: u16, dst: &mut [u8], pitch: usize) {
    let (w, h) = (src.width as isize, src.height as isize);
    let (nw, nh) = oriented_size(src.width, src.height, orientation);
    let (nw, nh) = (nw as usize, nh as usize);
    if nw == 0 || nh == 0 {
        return;
    }
    let row = w * 3;
    let last_row = (h - 1) * row;
    let last_col = (w - 1) * 3;
    let (base, step_x, step_y): (isize, isize, isize) = match orientation {
        2 => (last_col, -3, row),
        3 => (last_row + last_col, -3, -row),
        4 => (last_row, 3, -row),
        5 => (0, row, 3),
        6 => (last_row, -row, 3),
        7 => (last_row + last_col, -row, -3),
        8 => (last_col, row, -3),
        _ => (0, 3, row),
    };
    assert!(pitch >= nw * 3 && dst.len() >= pitch * (nh - 1) + nw * 3, "orient_into target too small");
    let s = src.pixels.as_slice();
    dst.par_chunks_mut(pitch).take(nh).enumerate().for_each(|(dy, out)| {
        let mut si = base + dy as isize * step_y;
        for px in out[..nw * 3].as_chunks_mut::<3>().0 {
            let i = si as usize;
            px.copy_from_slice(&s[i..i + 3]);
            si += step_x;
        }
    });
}

/// Apply an EXIF orientation (1..=8) to pixel data.
pub fn apply_orientation(img: RgbImage, orientation: u16) -> RgbImage {
    if !(2..=8).contains(&orientation) {
        return img;
    }
    let (nw, nh) = oriented_size(img.width, img.height, orientation);
    let mut out = RgbImage::new(nw, nh);
    let pitch = out.pitch();
    orient_into(&img, orientation, &mut out.pixels, pitch);
    out
}
