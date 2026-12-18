use serde::{Deserialize, Serialize};

use crate::exif_meta::PhotoMetadata;

/// Mat / paper surfaces. Colors are defined in sRGB as design tokens and are
/// converted into the source photo's ICC profile at export time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MatSurface {
    ArchivalPaper,
    CottonRag,
    DarkroomCharcoal,
}

impl MatSurface {
    pub const ALL: [MatSurface; 3] = [MatSurface::ArchivalPaper, MatSurface::CottonRag, MatSurface::DarkroomCharcoal];

    pub fn label(self) -> &'static str {
        match self {
            MatSurface::ArchivalPaper => "档案纸白",
            MatSurface::CottonRag => "棉浆暖白",
            MatSurface::DarkroomCharcoal => "暗房炭黑",
        }
    }

    pub fn english_label(self) -> &'static str {
        match self {
            MatSurface::ArchivalPaper => "Archival Paper",
            MatSurface::CottonRag => "Cotton Rag",
            MatSurface::DarkroomCharcoal => "Darkroom Charcoal",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            MatSurface::ArchivalPaper => "paper",
            MatSurface::CottonRag => "rag",
            MatSurface::DarkroomCharcoal => "darkroom",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "paper" | "archival" | "archival-paper" | "archival_paper" => Some(MatSurface::ArchivalPaper),
            "rag" | "cotton" | "cotton-rag" | "cotton_rag" => Some(MatSurface::CottonRag),
            "darkroom" | "charcoal" | "dark" | "darkroom-charcoal" | "darkroom_charcoal" => Some(MatSurface::DarkroomCharcoal),
            _ => None,
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, MatSurface::DarkroomCharcoal)
    }

    pub fn palette(self) -> Palette {
        match self {
            MatSurface::ArchivalPaper => Palette {
                background: [0xF8, 0xF6, 0xF1],
                ink: [0x1D, 0x1C, 0x19],
                muted: [0x6E, 0x69, 0x60],
                hairline: [0x9C, 0x95, 0x89],
            },
            MatSurface::CottonRag => Palette {
                background: [0xFA, 0xF8, 0xF4],
                ink: [0x21, 0x1F, 0x1B],
                muted: [0x76, 0x70, 0x66],
                hairline: [0xAA, 0xA2, 0x95],
            },
            MatSurface::DarkroomCharcoal => Palette {
                background: [0x15, 0x15, 0x14],
                ink: [0xEC, 0xE7, 0xDD],
                muted: [0x9A, 0x94, 0x88],
                hairline: [0x4C, 0x48, 0x42],
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub background: [u8; 3],
    pub ink: [u8; 3],
    pub muted: [u8; 3],
    pub hairline: [u8; 3],
}

/// Colophon layout families. Each adapts margins and caption hierarchy to the
/// photo's aspect ratio (classic 4:3 / 5:4, square, portrait, panorama).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameStyle {
    /// Bottom-weighted gallery mat with a serif plate number and two aligned metadata columns.
    Colophon,
    /// Tighter editorial folio: larger plate, hairline rule and one tracked caption row.
    Folio,
    /// Centered museum mount with a stacked, centered label.
    Museum,
}

impl FrameStyle {
    pub const ALL: [FrameStyle; 3] = [FrameStyle::Colophon, FrameStyle::Folio, FrameStyle::Museum];

    pub fn label(self) -> &'static str {
        match self {
            // "题注" is the caption toggle; style names must not collide with it.
            FrameStyle::Colophon => "画册",
            FrameStyle::Folio => "对开",
            FrameStyle::Museum => "博物馆",
        }
    }

    pub fn english_label(self) -> &'static str {
        match self {
            FrameStyle::Colophon => "Colophon",
            FrameStyle::Folio => "Folio",
            FrameStyle::Museum => "Museum",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            FrameStyle::Colophon => "colophon",
            FrameStyle::Folio => "folio",
            FrameStyle::Museum => "museum",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "colophon" => Some(FrameStyle::Colophon),
            "folio" | "editorial" => Some(FrameStyle::Folio),
            "museum" | "gallery" => Some(FrameStyle::Museum),
            _ => None,
        }
    }
}

/// Social platforms whose monochrome mark may lead a signature line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignaturePlatform {
    X,
    Bilibili,
    GitHub,
    Qq,
    Instagram,
    Weibo,
    YouTube,
}

impl SignaturePlatform {
    pub const ALL: [SignaturePlatform; 7] = [
        SignaturePlatform::X,
        SignaturePlatform::Bilibili,
        SignaturePlatform::GitHub,
        SignaturePlatform::Qq,
        SignaturePlatform::Instagram,
        SignaturePlatform::Weibo,
        SignaturePlatform::YouTube,
    ];

    pub fn label(self) -> &'static str {
        match self {
            SignaturePlatform::X => "X",
            SignaturePlatform::Bilibili => "哔哩哔哩",
            SignaturePlatform::GitHub => "GitHub",
            SignaturePlatform::Qq => "QQ",
            SignaturePlatform::Instagram => "Instagram",
            SignaturePlatform::Weibo => "微博",
            SignaturePlatform::YouTube => "YouTube",
        }
    }

    pub fn english_label(self) -> &'static str {
        match self {
            SignaturePlatform::X => "X",
            SignaturePlatform::Bilibili => "Bilibili",
            SignaturePlatform::GitHub => "GitHub",
            SignaturePlatform::Qq => "QQ",
            SignaturePlatform::Instagram => "Instagram",
            SignaturePlatform::Weibo => "Weibo",
            SignaturePlatform::YouTube => "YouTube",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            SignaturePlatform::X => "x",
            SignaturePlatform::Bilibili => "bilibili",
            SignaturePlatform::GitHub => "github",
            SignaturePlatform::Qq => "qq",
            SignaturePlatform::Instagram => "instagram",
            SignaturePlatform::Weibo => "weibo",
            SignaturePlatform::YouTube => "youtube",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "x" | "twitter" => Some(SignaturePlatform::X),
            "bilibili" | "b站" | "bili" => Some(SignaturePlatform::Bilibili),
            "github" | "gh" => Some(SignaturePlatform::GitHub),
            "qq" | "tencentqq" => Some(SignaturePlatform::Qq),
            "instagram" | "ins" | "ig" => Some(SignaturePlatform::Instagram),
            "weibo" | "sinaweibo" | "微博" => Some(SignaturePlatform::Weibo),
            "youtube" | "yt" => Some(SignaturePlatform::YouTube),
            _ => None,
        }
    }
}

/// Monochrome ink for the signature mark and handle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SignatureTone {
    /// Follows the mat ink colour: black on paper, white on darkroom.
    #[default]
    Auto,
    Black,
    White,
}

impl SignatureTone {
    pub const ALL: [SignatureTone; 3] = [SignatureTone::Auto, SignatureTone::Black, SignatureTone::White];

    pub fn label(self) -> &'static str {
        match self {
            SignatureTone::Auto => "随底纸",
            SignatureTone::Black => "黑",
            SignatureTone::White => "白",
        }
    }

    pub fn english_label(self) -> &'static str {
        match self {
            SignatureTone::Auto => "Auto",
            SignatureTone::Black => "Black",
            SignatureTone::White => "White",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            SignatureTone::Auto => "auto",
            SignatureTone::Black => "black",
            SignatureTone::White => "white",
        }
    }

    pub fn from_slug(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "auto" | "ink" => Some(SignatureTone::Auto),
            "black" | "dark" => Some(SignatureTone::Black),
            "white" | "light" => Some(SignatureTone::White),
            _ => None,
        }
    }
}

/// A monochrome social mark followed by a handle in the signature corner.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Signature {
    #[serde(default)]
    pub platform: Option<SignaturePlatform>,
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub tone: SignatureTone,
}

impl Signature {
    pub fn new(platform: Option<SignaturePlatform>, handle: impl Into<String>) -> Self {
        Self { platform, handle: handle.into(), tone: SignatureTone::Auto }
    }

    pub fn with_platform(mut self, platform: Option<SignaturePlatform>) -> Self {
        self.platform = platform;
        self
    }

    pub fn with_handle(mut self, handle: impl Into<String>) -> Self {
        self.handle = handle.into();
        self
    }

    pub fn with_tone(mut self, tone: SignatureTone) -> Self {
        self.tone = tone;
        self
    }

    pub fn is_empty(&self) -> bool {
        self.platform.is_none() && self.handle.trim().is_empty()
    }

    /// Trimmed signature, or `None` when it carries neither a mark nor a handle.
    pub fn sanitized(self) -> Option<Self> {
        let handle = self.handle.trim().to_string();
        let sig = Self { handle, ..self };
        if sig.is_empty() { None } else { Some(sig) }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameOptions {
    pub surface: MatSurface,
    pub style: FrameStyle,
    pub hairline: bool,
    pub caption: bool,
    /// 1-based plate number shown in the colophon.
    pub plate: u32,
    /// Optional work title rendered as a serif line in the mat.
    #[serde(default)]
    pub title: Option<String>,
    /// Optional monochrome platform mark + handle in the bottom-right corner.
    #[serde(default)]
    pub signature: Option<Signature>,
}

impl Default for FrameOptions {
    fn default() -> Self {
        Self {
            surface: MatSurface::ArchivalPaper,
            style: FrameStyle::Colophon,
            hairline: true,
            caption: true,
            plate: 1,
            title: None,
            signature: None,
        }
    }
}

impl FrameOptions {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn with_surface(mut self, surface: MatSurface) -> Self {
        self.surface = surface;
        self
    }
    pub fn with_style(mut self, style: FrameStyle) -> Self {
        self.style = style;
        self
    }
    pub fn with_hairline(mut self, hairline: bool) -> Self {
        self.hairline = hairline;
        self
    }
    pub fn with_caption(mut self, caption: bool) -> Self {
        self.caption = caption;
        self
    }
    pub fn with_plate(mut self, plate: u32) -> Self {
        self.plate = plate.max(1);
        self
    }
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }
    pub fn with_signature(mut self, signature: Option<Signature>) -> Self {
        self.signature = signature;
        self
    }
    pub fn with_signature_parts(mut self, platform: Option<SignaturePlatform>, handle: impl Into<String>) -> Self {
        self.signature = Some(Signature::new(platform, handle));
        self
    }
    pub fn sanitized(mut self) -> Self {
        self.plate = self.plate.max(1);
        self.title = self.title.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        self.signature = self.signature.and_then(Signature::sanitized);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn expanded(&self, by: f32) -> Self {
        Self { x: self.x - by, y: self.y - by, w: self.w + by * 2.0, h: self.h + by * 2.0 }
    }
    pub fn scaled(&self, s: f32) -> Self {
        Self { x: self.x * s, y: self.y * s, w: self.w * s, h: self.h * s }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorRole {
    Ink,
    Muted,
    Hairline,
    /// Pure black, independent of the mat surface.
    Black,
    /// Pure white, independent of the mat surface.
    White,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontRole {
    Serif,
    SerifItalic,
    Sans,
    SansMedium,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TextRun {
    pub text: String,
    pub font: FontRole,
    pub size: f32,
    pub tracking_em: f32,
    pub color: ColorRole,
    pub align: TextAlign,
    /// Left, center or right anchor depending on `align`.
    pub x: f32,
    /// Baseline y coordinate.
    pub baseline: f32,
    /// If set, the renderer shrinks size and tracking (down to 80%) to fit.
    pub fit_width: Option<f32>,
}

impl TextRun {
    pub fn scaled(&self, s: f32) -> Self {
        Self {
            size: self.size * s,
            x: self.x * s,
            baseline: self.baseline * s,
            fit_width: self.fit_width.map(|w| w * s),
            ..self.clone()
        }
    }
}

/// Right-aligned monochrome signature line: optional platform mark plus handle.
#[derive(Clone, Debug, PartialEq)]
pub struct SignatureRun {
    pub platform: Option<SignaturePlatform>,
    pub handle: String,
    pub color: ColorRole,
    pub size: f32,
    /// Right edge of the signature block.
    pub x: f32,
    /// Baseline y coordinate.
    pub baseline: f32,
    /// If set, the renderer shrinks mark + handle (down to 80%) to fit.
    pub fit_width: Option<f32>,
}

impl SignatureRun {
    fn new(sig: &Signature, x: f32, baseline: f32, size: f32, fit_width: f32) -> Self {
        let color = match sig.tone {
            SignatureTone::Auto => ColorRole::Ink,
            SignatureTone::Black => ColorRole::Black,
            SignatureTone::White => ColorRole::White,
        };
        Self {
            platform: sig.platform,
            handle: sig.handle.clone(),
            color,
            size,
            x,
            baseline,
            fit_width: Some(fit_width),
        }
    }

    pub fn scaled(&self, s: f32) -> Self {
        Self {
            size: self.size * s,
            x: self.x * s,
            baseline: self.baseline * s,
            fit_width: self.fit_width.map(|w| w * s),
            ..self.clone()
        }
    }
}

/// Complete resolution-independent composition plan for one framed photo.
#[derive(Clone, Debug)]
pub struct LayoutPlan {
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub photo: Rect,
    /// Keyline rectangle around the photo (Colophon / Museum).
    pub keyline: Option<Rect>,
    /// Horizontal hairline rule under the photo (Folio).
    pub rule: Option<Rect>,
    /// Stroke width of keyline / rule in output pixels.
    pub hairline_width: f32,
    pub runs: Vec<TextRun>,
    /// Optional bottom-right signature (monochrome mark + handle).
    pub signature: Option<SignatureRun>,
    pub style: FrameStyle,
    pub surface: MatSurface,
    /// Typography scale unit, useful for inspection and tests.
    pub unit: f32,
}

impl LayoutPlan {
    pub fn scaled(&self, scale: f32) -> Self {
        Self {
            canvas_w: ((self.canvas_w as f32 * scale).round() as u32).max(1),
            canvas_h: ((self.canvas_h as f32 * scale).round() as u32).max(1),
            photo: self.photo.scaled(scale),
            keyline: self.keyline.map(|r| r.scaled(scale)),
            rule: self.rule.map(|r| r.scaled(scale)),
            hairline_width: (self.hairline_width * scale).max(1.0),
            runs: self.runs.iter().map(|r| r.scaled(scale)).collect(),
            signature: self.signature.as_ref().map(|s| s.scaled(scale)),
            style: self.style,
            surface: self.surface,
            unit: self.unit * scale,
        }
    }
}

/// Largest canvas edge libjpeg-turbo will encode.
pub const MAX_JPEG_DIMENSION: u32 = 65_500;

/// Beyond this aspect ratio margins and type stop growing with the photo's
/// width. Mats are proportioned from the canvas width, which is right up to
/// ~3:1 (65:24, 6×17); for a 38:1 stitch it would make the top margin alone
/// three times the photo height and the canvas ten times taller than the
/// photo. Past the cap the mat is sized as if the photo were `cap`:1.
pub const MAX_REFERENCE_ASPECT: f32 = 3.0;

fn round_even(v: f32) -> u32 {
    let n = v.max(2.0).round() as u32;
    n + (n & 1)
}

/// Air between photo edge and keyline: a fixed fraction of the canvas width
/// (so a 26 MP and a 150 MP frame look alike), never tighter than two strokes.
fn keyline_gap(canvas_w: f32, frac: f32, stroke: f32) -> f32 {
    (canvas_w * frac).max(stroke * 2.0).round()
}

fn plate_label(plate: u32) -> String {
    format!("No. {:02}", plate.max(1))
}

/// Build a full-resolution layout plan from photo metadata and options.
pub fn build_layout(meta: &PhotoMetadata, opts: &FrameOptions) -> LayoutPlan {
    let opts = opts.clone().sanitized();
    let (iw, ih) = meta.oriented_dimensions();
    let w = iw as f32;
    let h = ih as f32;
    let ar = if h > 0.0 { w / h } else { 4.0 / 3.0 };
    let panorama = ar >= 2.15;
    let portrait = ar <= 0.88;
    let square = !panorama && !portrait && ar < 1.15;

    let surface = opts.surface;
    let style = opts.style;
    let caption = opts.caption;
    let plate = opts.plate.max(1);

    let (side_frac, top_frac) = match style {
        FrameStyle::Colophon => {
            if panorama {
                (0.060, 0.078)
            } else if portrait {
                (0.085, 0.070)
            } else if square {
                (0.078, 0.070)
            } else {
                (0.072, 0.062)
            }
        }
        FrameStyle::Folio => {
            if panorama {
                (0.048, 0.068)
            } else if portrait {
                (0.058, 0.060)
            } else if square {
                (0.062, 0.060)
            } else {
                (0.058, 0.058)
            }
        }
        FrameStyle::Museum => {
            if panorama {
                (0.070, 0.080)
            } else if portrait {
                (0.078, 0.070)
            } else if square {
                (0.086, 0.072)
            } else {
                (0.082, 0.072)
            }
        }
    };

    // `wr` is the canvas width the mat proportions are derived from; it equals
    // the real canvas width except for panoramas wider than MAX_REFERENCE_ASPECT.
    let ref_w = if h > 0.0 { w.min(h * MAX_REFERENCE_ASPECT) } else { w };
    let wr = round_even(ref_w / (1.0 - 2.0 * side_frac));
    let side_px = (wr - (ref_w.round() as u32).min(wr)) / 2;
    let wc = round_even((iw + 2 * side_px) as f32);
    let side = ((wc - iw) / 2) as f32;
    let wr_f = wr as f32;
    let u = wr_f / 13600.0;
    let top = (wr_f * top_frac).round().max(8.0) as u32;
    let photo_x = side.round();
    let photo_y = top as f32;
    let photo = Rect { x: photo_x, y: photo_y, w, h };
    let right = photo.right();
    let photo_bottom = photo.bottom();
    let center_x = photo_x + w * 0.5;

    let mut runs: Vec<TextRun> = Vec::new();
    let mut keyline: Option<Rect> = None;
    let mut rule: Option<Rect> = None;
    let hairline_width = (3.0 * u).round().max(2.0);

    let title = opts.title.clone();
    let signature = opts.signature.clone();
    let mut signature_run: Option<SignatureRun> = None;

    let mut hc_f: f32;

    match style {
        FrameStyle::Colophon => {
            if caption {
                let gap = (wr_f * if panorama { 0.050 } else { 0.040 }).round() as u32;
                let bottom_margin = (wr_f * if panorama { 0.066 } else { 0.058 }).round() as u32;
                let plate_size = 236.0 * u;
                let date_size = 84.0 * u;
                let camera_size = 108.0 * u;
                let exposure_size = 92.0 * u;
                let row_gap = 150.0 * u;
                let top_pad = 170.0 * u;
                let b1 = (photo_bottom + gap as f32 + top_pad).round();
                let b2 = (b1 + row_gap).round();
                let mut bottom = b2 + 28.0 * u;
                hc_f = (bottom + bottom_margin as f32).ceil();

                runs.push(TextRun {
                    text: plate_label(plate),
                    font: FontRole::Serif,
                    size: plate_size,
                    tracking_em: 0.005,
                    color: ColorRole::Ink,
                    align: TextAlign::Left,
                    x: photo_x,
                    baseline: b1,
                    fit_width: Some(w * 0.42),
                });
                if let Some(date) = meta.date_line() {
                    runs.push(TextRun {
                        text: date,
                        font: FontRole::SansMedium,
                        size: date_size,
                        tracking_em: 0.22,
                        color: ColorRole::Muted,
                        align: TextAlign::Left,
                        x: photo_x + 4.0 * u,
                        baseline: b2,
                        fit_width: Some(w * 0.40),
                    });
                }
                if let Some(cam) = meta.camera_and_lens_line() {
                    runs.push(TextRun {
                        text: cam,
                        font: FontRole::SansMedium,
                        size: camera_size,
                        tracking_em: 0.14,
                        color: ColorRole::Ink,
                        align: TextAlign::Right,
                        x: right,
                        baseline: b1,
                        fit_width: Some(w * 0.54),
                    });
                }
                if let Some(exp) = meta.exposure_line() {
                    runs.push(TextRun {
                        text: exp,
                        font: FontRole::Sans,
                        size: exposure_size,
                        tracking_em: 0.17,
                        color: ColorRole::Muted,
                        align: TextAlign::Right,
                        x: right,
                        baseline: b2,
                        fit_width: Some(w * 0.54),
                    });
                }
                if title.is_some() || signature.is_some() {
                    let title_size = 176.0 * u;
                    let sig_size = 92.0 * u;
                    if let Some(title_text) = &title {
                        let baseline = (bottom + 105.0 * u + title_size * 0.72).round();
                        runs.push(TextRun {
                            text: title_text.clone(),
                            font: FontRole::Serif,
                            size: title_size,
                            tracking_em: 0.012,
                            color: ColorRole::Ink,
                            align: TextAlign::Left,
                            x: photo_x,
                            baseline,
                            fit_width: Some(w * 0.86),
                        });
                        bottom = baseline + title_size * 0.26;
                    }
                    if let Some(sig) = &signature {
                        let baseline = (bottom + 92.0 * u + sig_size * 0.74).round();
                        signature_run = Some(SignatureRun::new(sig, right, baseline, sig_size, w * 0.56));
                        bottom = baseline + sig_size * 0.26;
                    }
                    hc_f = (bottom + bottom_margin as f32).ceil();
                }
            } else if title.is_some() || signature.is_some() {
                let title_size = 176.0 * u;
                let sig_size = 92.0 * u;
                let mut bottom = photo_bottom;
                if let Some(title_text) = &title {
                    let baseline = (bottom + 120.0 * u + title_size * 0.72).round();
                    runs.push(TextRun {
                        text: title_text.clone(),
                        font: FontRole::Serif,
                        size: title_size,
                        tracking_em: 0.012,
                        color: ColorRole::Ink,
                        align: TextAlign::Left,
                        x: photo_x,
                        baseline,
                        fit_width: Some(w * 0.86),
                    });
                    bottom = baseline + title_size * 0.26;
                }
                if let Some(sig) = &signature {
                    let baseline = (bottom + 92.0 * u + sig_size * 0.74).round();
                    signature_run = Some(SignatureRun::new(sig, right, baseline, sig_size, w * 0.56));
                    bottom = baseline + sig_size * 0.26;
                }
                hc_f = bottom + (top as f32 * 1.16).round();
            } else {
                hc_f = top as f32 + h + (top as f32 * 1.16).round();
            }
            if opts.hairline {
                keyline = Some(photo.expanded(keyline_gap(wr_f, 0.0020, hairline_width)));
            }
        }
        FrameStyle::Folio => {
            if caption {
                let gap_rule = (wr_f * if panorama { 0.036 } else { 0.026 }).round() as u32;
                let rule_y = photo_bottom + gap_rule as f32;
                let text_size = 98.0 * u;
                let tech_size = 92.0 * u;
                let baseline = (rule_y + (wr_f * if panorama { 0.022 } else { 0.018 }).round() + text_size * 0.74).round();
                let bottom_margin = (wr_f * if panorama { 0.060 } else { 0.054 }).round();
                let mut bottom = baseline + text_size * 0.26;
                hc_f = bottom + bottom_margin;

                let mut left_parts: Vec<String> = vec![format!("{:02}", plate)];
                if let Some(d) = meta.date_short() {
                    left_parts.push(d);
                }
                if let Some(c) = meta.camera_line() {
                    left_parts.push(c);
                }
                if let Some(l) = meta.lens_line() {
                    left_parts.push(l);
                }
                runs.push(TextRun {
                    text: left_parts.join("  ·  "),
                    font: FontRole::SansMedium,
                    size: text_size,
                    tracking_em: 0.13,
                    color: ColorRole::Ink,
                    align: TextAlign::Left,
                    x: photo_x,
                    baseline,
                    fit_width: Some(w * 0.63),
                });
                if let Some(exp) = meta.exposure_line() {
                    runs.push(TextRun {
                        text: exp,
                        font: FontRole::Sans,
                        size: tech_size,
                        tracking_em: 0.14,
                        color: ColorRole::Muted,
                        align: TextAlign::Right,
                        x: right,
                        baseline,
                        fit_width: Some(w * 0.32),
                    });
                }
                if title.is_some() || signature.is_some() {
                    let title_size = 164.0 * u;
                    let sig_size = 88.0 * u;
                    if let Some(title_text) = &title {
                        let title_baseline = (bottom + 102.0 * u + title_size * 0.72).round();
                        runs.push(TextRun {
                            text: title_text.clone(),
                            font: FontRole::Serif,
                            size: title_size,
                            tracking_em: 0.012,
                            color: ColorRole::Ink,
                            align: TextAlign::Left,
                            x: photo_x,
                            baseline: title_baseline,
                            fit_width: Some(w * 0.86),
                        });
                        bottom = title_baseline + title_size * 0.26;
                    }
                    if let Some(sig) = &signature {
                        let sig_baseline = (bottom + 90.0 * u + sig_size * 0.74).round();
                        signature_run = Some(SignatureRun::new(sig, right, sig_baseline, sig_size, w * 0.56));
                        bottom = sig_baseline + sig_size * 0.26;
                    }
                    hc_f = bottom + bottom_margin;
                }
                if opts.hairline {
                    rule = Some(Rect { x: photo_x, y: rule_y, w, h: hairline_width });
                }
            } else if title.is_some() || signature.is_some() {
                let title_size = 164.0 * u;
                let sig_size = 88.0 * u;
                let mut bottom = photo_bottom;
                if let Some(title_text) = &title {
                    let title_baseline = (bottom + 118.0 * u + title_size * 0.72).round();
                    runs.push(TextRun {
                        text: title_text.clone(),
                        font: FontRole::Serif,
                        size: title_size,
                        tracking_em: 0.012,
                        color: ColorRole::Ink,
                        align: TextAlign::Left,
                        x: photo_x,
                        baseline: title_baseline,
                        fit_width: Some(w * 0.86),
                    });
                    bottom = title_baseline + title_size * 0.26;
                }
                if let Some(sig) = &signature {
                    let sig_baseline = (bottom + 90.0 * u + sig_size * 0.74).round();
                    signature_run = Some(SignatureRun::new(sig, right, sig_baseline, sig_size, w * 0.56));
                    bottom = sig_baseline + sig_size * 0.26;
                }
                hc_f = bottom + (top as f32 * 1.14).round();
            } else {
                hc_f = top as f32 + h + (top as f32 * 1.14).round();
            }
        }
        FrameStyle::Museum => {
            if caption {
                let gap = (wr_f * if panorama { 0.052 } else { 0.046 }).round() as u32;
                let plate_size = 188.0 * u;
                let camera_size = 84.0 * u;
                let info_size = 76.0 * u;
                let b1 = (photo_bottom + gap as f32 + plate_size * 0.72).round();
                let b2 = (b1 + 116.0 * u).round();
                let b3 = (b2 + 104.0 * u).round();
                let bottom_margin = (wr_f * 0.070).round();
                let mut bottom = b3 + 28.0 * u;
                hc_f = bottom + bottom_margin;

                runs.push(TextRun {
                    text: plate_label(plate),
                    font: FontRole::Serif,
                    size: plate_size,
                    tracking_em: 0.01,
                    color: ColorRole::Ink,
                    align: TextAlign::Center,
                    x: center_x,
                    baseline: b1,
                    fit_width: Some(w * 0.5),
                });
                if let Some(cam) = meta.camera_and_lens_line() {
                    runs.push(TextRun {
                        text: cam,
                        font: FontRole::SansMedium,
                        size: camera_size,
                        tracking_em: 0.16,
                        color: ColorRole::Ink,
                        align: TextAlign::Center,
                        x: center_x,
                        baseline: b2,
                        fit_width: Some(w * 0.86),
                    });
                }
                let mut info_parts: Vec<String> = Vec::new();
                if let Some(d) = meta.date_line() {
                    info_parts.push(d);
                }
                if let Some(e) = meta.exposure_line() {
                    info_parts.push(e);
                }
                if !info_parts.is_empty() {
                    runs.push(TextRun {
                        text: info_parts.join("  ·  "),
                        font: FontRole::Sans,
                        size: info_size,
                        tracking_em: 0.16,
                        color: ColorRole::Muted,
                        align: TextAlign::Center,
                        x: center_x,
                        baseline: b3,
                        fit_width: Some(w * 0.92),
                    });
                }
                if title.is_some() || signature.is_some() {
                    let title_size = 170.0 * u;
                    let sig_size = 90.0 * u;
                    if let Some(title_text) = &title {
                        let title_baseline = (bottom + 108.0 * u + title_size * 0.72).round();
                        runs.push(TextRun {
                            text: title_text.clone(),
                            font: FontRole::Serif,
                            size: title_size,
                            tracking_em: 0.012,
                            color: ColorRole::Ink,
                            align: TextAlign::Center,
                            x: center_x,
                            baseline: title_baseline,
                            fit_width: Some(w * 0.86),
                        });
                        bottom = title_baseline + title_size * 0.26;
                    }
                    if let Some(sig) = &signature {
                        let sig_baseline = (bottom + 90.0 * u + sig_size * 0.74).round();
                        signature_run = Some(SignatureRun::new(sig, right, sig_baseline, sig_size, w * 0.56));
                        bottom = sig_baseline + sig_size * 0.26;
                    }
                    hc_f = bottom + bottom_margin;
                }
            } else if title.is_some() || signature.is_some() {
                let title_size = 170.0 * u;
                let sig_size = 90.0 * u;
                let mut bottom = photo_bottom;
                if let Some(title_text) = &title {
                    let title_baseline = (bottom + 124.0 * u + title_size * 0.72).round();
                    runs.push(TextRun {
                        text: title_text.clone(),
                        font: FontRole::Serif,
                        size: title_size,
                        tracking_em: 0.012,
                        color: ColorRole::Ink,
                        align: TextAlign::Center,
                        x: center_x,
                        baseline: title_baseline,
                        fit_width: Some(w * 0.86),
                    });
                    bottom = title_baseline + title_size * 0.26;
                }
                if let Some(sig) = &signature {
                    let sig_baseline = (bottom + 90.0 * u + sig_size * 0.74).round();
                    signature_run = Some(SignatureRun::new(sig, right, sig_baseline, sig_size, w * 0.56));
                    bottom = sig_baseline + sig_size * 0.26;
                }
                hc_f = bottom + top as f32;
            } else {
                hc_f = (top + ih + top) as f32;
            }
            if opts.hairline {
                keyline = Some(photo.expanded(keyline_gap(wr_f, 0.0022, hairline_width)));
            }
        }
    }

    LayoutPlan {
        canvas_w: wc,
        canvas_h: round_even(hc_f),
        photo,
        keyline,
        rule,
        hairline_width,
        runs,
        signature: signature_run,
        style,
        surface,
        unit: u,
    }
}
