use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use rustybuzz::{Direction, UnicodeBuffer};
use swash::scale::{Render, ScaleContext, Source};
use swash::zeno::Format;
use swash::FontRef;

use crate::error::{Error, Result};
use crate::layout::{ColorRole, FontRole, SignatureRun, TextAlign, TextRun};

#[derive(Clone, Debug, Default)]
pub struct TextColors {
    pub ink: [u8; 3],
    pub muted: [u8; 3],
}

#[derive(Clone)]
struct FaceData {
    data: Arc<Vec<u8>>,
    index: u32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FaceKey {
    family: String,
    weight: u16,
    italic: bool,
}

struct FontStore {
    db: fontdb::Database,
    cache: Mutex<HashMap<FaceKey, Option<FaceData>>>,
}

static FONTS: OnceLock<FontStore> = OnceLock::new();

fn store() -> &'static FontStore {
    FONTS.get_or_init(|| {
        let mut db = fontdb::Database::new();
        db.load_system_fonts();
        FontStore { db, cache: Mutex::new(HashMap::new()) }
    })
}

fn query_face(family: &str, weight: u16, italic: bool) -> Option<FaceData> {
    let st = store();
    let key = FaceKey { family: family.to_string(), weight, italic };
    if let Ok(cache) = st.cache.lock()
        && let Some(hit) = cache.get(&key) {
            return hit.clone();
        }
    let families = [fontdb::Family::Name(family)];
    let query = fontdb::Query {
        families: &families,
        weight: fontdb::Weight(weight),
        stretch: fontdb::Stretch::Normal,
        style: if italic { fontdb::Style::Italic } else { fontdb::Style::Normal },
    };
    let found = st.db.query(&query).and_then(|id| st.db.with_face_data(id, |data, index| FaceData { data: Arc::new(data.to_vec()), index }));
    if let Ok(mut cache) = st.cache.lock() {
        cache.insert(key, found.clone());
    }
    found
}

fn face_chain(role: FontRole) -> Vec<FaceData> {
    let primary: Vec<(&str, u16, bool)> = match role {
        FontRole::Serif => vec![("Iowan Old Style", 400, false), ("Baskerville", 400, false), ("Georgia", 400, false), ("Times New Roman", 400, false)],
        FontRole::SerifItalic => vec![("Iowan Old Style", 400, true), ("Baskerville", 400, true), ("Georgia", 400, true), ("Times New Roman", 400, true)],
        FontRole::Sans => vec![("Avenir Next", 400, false), ("Helvetica Neue", 400, false), ("Helvetica", 400, false), ("Arial", 400, false)],
        FontRole::SansMedium => vec![("Avenir Next", 500, false), ("Avenir Next", 400, false), ("Helvetica Neue", 500, false), ("Helvetica Neue", 400, false), ("Arial", 400, false)],
    };
    let mut faces: Vec<FaceData> = Vec::new();
    let mut seen: Vec<(usize, u32)> = Vec::new();
    fn push_unique(faces: &mut Vec<FaceData>, seen: &mut Vec<(usize, u32)>, face: Option<FaceData>) {
        if let Some(f) = face {
            let key = (f.data.as_ptr() as usize, f.index);
            if !seen.contains(&key) {
                seen.push(key);
                faces.push(f);
            }
        }
    }
    for (family, weight, italic) in primary {
        push_unique(&mut faces, &mut seen, query_face(family, weight, italic));
    }
    if faces.is_empty() {
        // Last-resort generic families.
        let generic = if matches!(role, FontRole::Serif | FontRole::SerifItalic) { fontdb::Family::Serif } else { fontdb::Family::SansSerif };
        let families = [generic];
        let query = fontdb::Query { families: &families, weight: fontdb::Weight(400), stretch: fontdb::Stretch::Normal, style: fontdb::Style::Normal };
        let st = store();
        if let Some(id) = st.db.query(&query) {
            push_unique(&mut faces, &mut seen, st.db.with_face_data(id, |data, index| FaceData { data: Arc::new(data.to_vec()), index }));
        }
    }
    // Glyph fallbacks for symbols (ƒ, №, arrows, CJK titles, …).
    for (family, weight) in [("Helvetica Neue", 400), ("Arial Unicode MS", 400), ("PingFang SC", 400), ("Apple Symbols", 400)] {
        push_unique(&mut faces, &mut seen, query_face(family, weight, false));
    }
    faces
}

fn covers(face: &FaceData, ch: char) -> bool {
    if ch == ' ' {
        return true;
    }
    FontRef::from_index(&face.data, face.index as usize).map(|f| f.charmap().map(ch) != 0).unwrap_or(false)
}

#[derive(Clone, Debug)]
struct PositionedGlyph {
    face_ix: usize,
    glyph_id: u16,
    x: f32,
    y: f32,
}

#[derive(Clone, Debug)]
struct ShapedText {
    glyphs: Vec<PositionedGlyph>,
    width: f32,
    size: f32,
}

fn shape_text(text: &str, faces: &[FaceData], size: f32, tracking_em: f32) -> ShapedText {
    if faces.is_empty() || text.is_empty() {
        return ShapedText { glyphs: Vec::new(), width: 0.0, size };
    }
    let mut glyphs: Vec<PositionedGlyph> = Vec::new();
    let mut pen_x = 0.0f32;
    let tracking = tracking_em * size;

    // Split into runs sharing one font face.
    let mut segments: Vec<(usize, String)> = Vec::new();
    for ch in text.chars() {
        let mut chosen = 0usize;
        for (ix, face) in faces.iter().enumerate() {
            if covers(face, ch) {
                chosen = ix;
                break;
            }
        }
        if let Some(last) = segments.last_mut()
            && last.0 == chosen {
                last.1.push(ch);
                continue;
            }
        segments.push((chosen, ch.to_string()));
    }

    let mut emitted_any = false;
    for (face_ix, seg) in &segments {
        if seg.is_empty() {
            continue;
        }
        let face = &faces[*face_ix];
        let Some(rb_face) = rustybuzz::Face::from_slice(&face.data, face.index) else {
            continue;
        };
        let upem = rb_face.units_per_em().max(1) as f32;
        let scale = size / upem;
        let mut buffer = UnicodeBuffer::new();
        buffer.push_str(seg);
        buffer.set_direction(Direction::LeftToRight);
        buffer.guess_segment_properties();
        let output = rustybuzz::shape(&rb_face, &[], buffer);
        let infos = output.glyph_infos();
        let positions = output.glyph_positions();
        for (info, pos) in infos.iter().zip(positions.iter()) {
            let gx = pen_x + pos.x_offset as f32 * scale;
            let gy = pos.y_offset as f32 * scale;
            glyphs.push(PositionedGlyph { face_ix: *face_ix, glyph_id: info.glyph_id as u16, x: gx, y: gy });
            // Tracking is the letter-spacing between glyphs; adding it after
            // every glyph and subtracting one at the end keeps multi-face
            // runs on the same rhythm.
            pen_x += pos.x_advance as f32 * scale + tracking;
            emitted_any = true;
        }
    }
    let width = if emitted_any { (pen_x - tracking).max(0.0) } else { 0.0 };
    ShapedText { glyphs, width, size }
}

fn layout_fitted(text: &str, role: FontRole, size: f32, tracking_em: f32, fit_width: Option<f32>) -> (Vec<FaceData>, ShapedText) {
    let faces = face_chain(role);
    let mut scale = 1.0f32;
    loop {
        let shaped = shape_text(text, &faces, size * scale, tracking_em);
        let fits = fit_width.is_none_or(|fw| shaped.width <= fw + 0.5);
        if fits || scale <= 0.80 {
            return (faces, shaped);
        }
        scale = (scale - 0.025).max(0.80);
    }
}

/// Warm the system font database and the primary faces. Call once off the UI
/// thread so the first optimistic preview does not pay the font scan cost.
pub fn prewarm() {
    for role in [FontRole::Serif, FontRole::SerifItalic, FontRole::Sans, FontRole::SansMedium] {
        let _ = face_chain(role);
    }
}

fn resolve_color(role: ColorRole, colors: &TextColors) -> [u8; 3] {
    match role {
        ColorRole::Ink => colors.ink,
        ColorRole::Muted | ColorRole::Hairline => colors.muted,
        ColorRole::Black => [0, 0, 0],
        ColorRole::White => [255, 255, 255],
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_shaped(
    pixels: &mut [u8],
    canvas_w: u32,
    canvas_h: u32,
    scale_ctx: &mut ScaleContext,
    faces: &[FaceData],
    shaped: &ShapedText,
    start_x: f32,
    baseline: f32,
    color: [u8; 3],
) {
    for glyph in &shaped.glyphs {
        let face = &faces[glyph.face_ix];
        let Some(font_ref) = FontRef::from_index(&face.data, face.index as usize) else {
            continue;
        };
        let mut scaler = scale_ctx.builder(font_ref).size(shaped.size).hint(false).build();
        let mut render = Render::new(&[Source::Outline]);
        render.format(Format::Alpha);
        let Some(image) = render.render(&mut scaler, glyph.glyph_id) else {
            continue;
        };
        if image.data.is_empty() {
            continue;
        }
        let width = image.placement.width as i32;
        let height = image.placement.height as i32;
        if width <= 0 || height <= 0 {
            continue;
        }
        let origin_x = (start_x + glyph.x).round() as i32 + image.placement.left;
        let origin_y = (baseline - glyph.y).round() as i32 - image.placement.top;
        for row in 0..height {
            let cy = origin_y + row;
            if cy < 0 || cy >= canvas_h as i32 {
                continue;
            }
            let src_row = row as usize * width as usize;
            for col in 0..width {
                let alpha = image.data[src_row + col as usize] as u32;
                if alpha == 0 {
                    continue;
                }
                let cx = origin_x + col;
                if cx < 0 || cx >= canvas_w as i32 {
                    continue;
                }
                let at = (cy as usize * canvas_w as usize + cx as usize) * 3;
                let inv = 255 - alpha;
                pixels[at] = ((pixels[at] as u32 * inv + color[0] as u32 * alpha + 127) / 255) as u8;
                pixels[at + 1] = ((pixels[at + 1] as u32 * inv + color[1] as u32 * alpha + 127) / 255) as u8;
                pixels[at + 2] = ((pixels[at + 2] as u32 * inv + color[2] as u32 * alpha + 127) / 255) as u8;
            }
        }
    }
}

/// Rasterize all text runs directly into an interleaved RGB8 canvas. Glyphs are
/// vector outlines rasterized at the exact target resolution by swash.
pub fn draw_runs(pixels: &mut [u8], canvas_w: u32, canvas_h: u32, runs: &[TextRun], colors: &TextColors) -> Result<()> {
    if pixels.len() < canvas_w as usize * canvas_h as usize * 3 {
        return Err(Error::Typography("canvas buffer is smaller than its dimensions".into()));
    }
    let mut scale_ctx = ScaleContext::new();
    for run in runs {
        if run.size <= 0.1 || run.text.is_empty() {
            continue;
        }
        let color = resolve_color(run.color, colors);
        let (faces, shaped) = layout_fitted(&run.text, run.font, run.size, run.tracking_em, run.fit_width);
        let start_x = match run.align {
            TextAlign::Left => run.x,
            TextAlign::Center => run.x - shaped.width * 0.5,
            TextAlign::Right => run.x - shaped.width,
        };
        draw_shaped(pixels, canvas_w, canvas_h, &mut scale_ctx, &faces, &shaped, start_x, run.baseline, color);
    }
    Ok(())
}

/// Rasterize a right-aligned signature block (optional platform mark + handle).
/// Mark and text share one monochrome ink and shrink together to fit.
pub fn draw_signature(pixels: &mut [u8], canvas_w: u32, canvas_h: u32, sig: &SignatureRun, colors: &TextColors) -> Result<()> {
    if pixels.len() < canvas_w as usize * canvas_h as usize * 3 {
        return Err(Error::Typography("canvas buffer is smaller than its dimensions".into()));
    }
    if sig.size <= 0.1 {
        return Ok(());
    }
    let has_handle = !sig.handle.is_empty();
    if sig.platform.is_none() && !has_handle {
        return Ok(());
    }
    let faces = face_chain(FontRole::SansMedium);
    let fit = sig.fit_width.unwrap_or(f32::INFINITY);
    let mut scale = 1.0f32;
    let (shaped, icon_size, gap) = loop {
        let size = sig.size * scale;
        let shaped = shape_text(&sig.handle, &faces, size, 0.02);
        let icon_size = (size * 1.05).round().max(1.0);
        let gap = if sig.platform.is_some() && has_handle { (size * 0.40).round().max(1.0) } else { 0.0 };
        let icon_w = if sig.platform.is_some() { icon_size } else { 0.0 };
        let total = icon_w + gap + shaped.width;
        if total <= fit + 0.5 || scale <= 0.80 {
            break (shaped, icon_size, gap);
        }
        scale = (scale - 0.025).max(0.80);
    };
    let color = resolve_color(sig.color, colors);
    let icon_w = if sig.platform.is_some() { icon_size } else { 0.0 };
    let total = icon_w + gap + shaped.width;
    let left = sig.x - total;
    if let Some(platform) = sig.platform {
        let icon_x = left.round() as i32;
        let icon_y = (sig.baseline - icon_size * 0.80).round() as i32;
        crate::signature_icon::draw_platform(pixels, canvas_w, canvas_h, platform, icon_x, icon_y, icon_size.round().max(1.0) as u32, color);
    }
    if has_handle && !shaped.glyphs.is_empty() {
        let mut scale_ctx = ScaleContext::new();
        let text_x = left + icon_w + gap;
        draw_shaped(pixels, canvas_w, canvas_h, &mut scale_ctx, &faces, &shaped, text_x, sig.baseline, color);
    }
    Ok(())
}
