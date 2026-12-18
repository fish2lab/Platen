use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use turbojpeg::{Decompressor, Image as TjImage, PixelFormat, ScalingFactor, Subsamp};

use crate::error::{Error, Result};
use crate::icc::IccProfile;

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

    /// Convert to tightly packed RGBA with an opaque alpha channel (sRGB previews).
    pub fn to_rgba(&self) -> Vec<u8> {
        let n = self.width as usize * self.height as usize;
        let mut out = vec![255u8; n * 4];
        for (i, px) in self.pixels.chunks_exact(3).enumerate() {
            let o = i * 4;
            out[o] = px[0];
            out[o + 1] = px[1];
            out[o + 2] = px[2];
        }
        out
    }

    /// Convert to the BGRA layout GPUI's RenderImage expects.
    pub fn to_bgra(&self) -> Vec<u8> {
        let n = self.width as usize * self.height as usize;
        let mut out = vec![255u8; n * 4];
        for (i, px) in self.pixels.chunks_exact(3).enumerate() {
            let o = i * 4;
            out[o] = px[2];
            out[o + 1] = px[1];
            out[o + 2] = px[0];
        }
        out
    }

    pub fn avg_color(&self) -> [u8; 3] {
        if self.pixels.is_empty() {
            return [0, 0, 0];
        }
        let n = (self.pixels.len() / 3).max(1) as u64;
        let step = (n / 4096).max(1) as usize * 3;
        let mut sum = [0u64; 3];
        let mut count = 0u64;
        let mut i = 0usize;
        while i + 2 < self.pixels.len() {
            sum[0] += self.pixels[i] as u64;
            sum[1] += self.pixels[i + 1] as u64;
            sum[2] += self.pixels[i + 2] as u64;
            count += 1;
            i += step;
        }
        [(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8]
    }
}

fn repack(image: TjImage<Vec<u8>>, format: PixelFormat) -> Result<RgbImage> {
    let channels = match format {
        PixelFormat::RGB => 3usize,
        PixelFormat::RGBA | PixelFormat::BGRX | PixelFormat::RGBX => 4usize,
        _ => return Err(Error::Jpeg(format!("unsupported decoder pixel format {format:?}"))),
    };
    let row_bytes = image.width * channels;
    if image.pitch == row_bytes && format == PixelFormat::RGB {
        return RgbImage::from_pixels(image.width as u32, image.height as u32, image.pixels);
    }
    let mut out = Vec::with_capacity(image.width * image.height * 3);
    for y in 0..image.height {
        let row = &image.pixels[y * image.pitch..y * image.pitch + row_bytes];
        match format {
            PixelFormat::RGB => out.extend_from_slice(row),
            PixelFormat::BGRX => {
                for px in row.chunks_exact(4) {
                    out.extend_from_slice(&[px[2], px[1], px[0]]);
                }
            }
            _ => {
                for px in row.chunks_exact(4) {
                    out.extend_from_slice(&px[..3]);
                }
            }
        }
    }
    RgbImage::from_pixels(image.width as u32, image.height as u32, out)
}

/// Decode a full-resolution JPEG to RGB8 using libjpeg-turbo (SIMD).
pub fn decode_jpeg_full(data: &[u8]) -> Result<RgbImage> {
    let image = turbojpeg::decompress(data, PixelFormat::RGB)?;
    repack(image, PixelFormat::RGB)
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
        let f = factor.num() as f64 / factor.denom() as f64;
        if f > 1.0 {
            continue;
        }
        let sw = factor.scale(width);
        let sh = factor.scale(height);
        let sl = sw.max(sh);
        if sl >= target_long_edge as usize {
            match best {
                Some((cur, _)) if cur <= sl => {}
                _ => best = Some((sl, factor)),
            }
        }
    }
    best.map(|(_, f)| f).unwrap_or(ScalingFactor::ONE)
}

/// Decode a JPEG using DCT scaling so its long edge is at least `target_long_edge`.
/// Returns the decoded RGB image and the scaling factor used.
pub fn decode_jpeg_scaled_rgb(data: &[u8], target_long_edge: u32) -> Result<(RgbImage, ScalingFactor)> {
    let mut dec = Decompressor::new()?;
    let header = dec.read_header(data)?;
    let factor = choose_scaling_factor(header.width, header.height, target_long_edge);
    if factor != ScalingFactor::ONE {
        dec.set_scaling_factor(factor)?;
    }
    let scaled = header.scaled(factor);
    let mut pixels = vec![0u8; scaled.width * scaled.height * 3];
    let img = TjImage {
        pixels: pixels.as_mut_slice(),
        width: scaled.width,
        height: scaled.height,
        pitch: scaled.width * 3,
        format: PixelFormat::RGB,
    };
    dec.decompress(data, img)?;
    Ok((RgbImage { width: scaled.width as u32, height: scaled.height as u32, pixels }, factor))
}

/// Resize an RGB8 image with Lanczos3 (or another filter) using SIMD.
pub fn resize_rgb(src: &RgbImage, dst_w: u32, dst_h: u32, filter: FilterType) -> Result<RgbImage> {
    if src.width == dst_w && src.height == dst_h {
        return Ok(src.clone());
    }
    if dst_w == 0 || dst_h == 0 {
        return Err(Error::InvalidInput("resize target has zero dimension".into()));
    }
    let mut src_view = FirImage::new(src.width, src.height, PixelType::U8x3);
    src_view.buffer_mut().copy_from_slice(&src.pixels);
    let mut dst = FirImage::new(dst_w, dst_h, PixelType::U8x3);
    let mut resizer = Resizer::new();
    let opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(filter));
    resizer.resize(&src_view, &mut dst, Some(&opts)).map_err(|e| Error::InvalidInput(format!("resize failed: {e}")))?;
    RgbImage::from_pixels(dst_w, dst_h, dst.buffer().to_vec())
}

/// Decode a JPEG at reduced DCT scale, resize to the exact requested long edge,
/// and convert its colors into sRGB for display previews / thumbnails.
pub fn decode_display_srgb(data: &[u8], icc: Option<&IccProfile>, target_long_edge: u32) -> Result<RgbImage> {
    let (decoded, _) = decode_jpeg_scaled_rgb(data, target_long_edge)?;
    let long = decoded.long_edge();
    let resized = if target_long_edge > 0 && long != target_long_edge {
        let ratio = target_long_edge as f64 / long as f64;
        let w = ((decoded.width as f64 * ratio).round() as u32).max(1);
        let h = ((decoded.height as f64 * ratio).round() as u32).max(1);
        resize_rgb(&decoded, w, h, FilterType::Lanczos3)?
    } else {
        decoded
    };
    let mut out = resized;
    if let Some(profile) = icc {
        if !profile.is_srgb() {
            profile.convert_pixels_to_srgb(&mut out.pixels)?;
        }
    }
    Ok(out)
}

/// Encode RGB8 pixels to JPEG with libjpeg-turbo. Full 4:4:4 chroma is used by
/// default so fine caption text and 100MP detail survive compression.
pub fn encode_jpeg(rgb: &[u8], width: u32, height: u32, quality: u8, subsamp: Subsamp) -> Result<Vec<u8>> {
    let mut compressor = turbojpeg::Compressor::new()?;
    compressor.set_quality(quality as i32)?;
    compressor.set_subsamp(subsamp)?;
    let image = TjImage {
        pixels: rgb,
        width: width as usize,
        height: height as usize,
        pitch: width as usize * 3,
        format: PixelFormat::RGB,
    };
    Ok(compressor.compress_to_vec(image)?)
}

/// Apply an EXIF orientation (1..=8) to pixel data.
pub fn apply_orientation(img: RgbImage, orientation: u16) -> RgbImage {
    if orientation <= 1 || orientation > 8 {
        return img;
    }
    let (w, h) = (img.width as usize, img.height as usize);
    let swap = matches!(orientation, 5..=8);
    let (nw, nh) = if swap { (h, w) } else { (w, h) };
    let mut out = vec![0u8; img.pixels.len()];
    let src = &img.pixels;
    for dy in 0..nh {
        for dx in 0..nw {
            let (sx, sy) = match orientation {
                2 => (w - 1 - dx, dy),
                3 => (w - 1 - dx, h - 1 - dy),
                4 => (dx, h - 1 - dy),
                5 => (dy, dx),
                6 => (dy, h - 1 - dx),
                7 => (w - 1 - dy, h - 1 - dx),
                8 => (w - 1 - dy, dx),
                _ => (dx, dy),
            };
            let si = (sy * w + sx) * 3;
            let di = (dy * nw + dx) * 3;
            out[di..di + 3].copy_from_slice(&src[si..si + 3]);
        }
    }
    RgbImage { width: nw as u32, height: nh as u32, pixels: out }
}
