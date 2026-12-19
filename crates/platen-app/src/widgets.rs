//! Small stateless view builders shared by the app's panels.

use std::sync::Arc;

use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::Sizable as _;
use gpui_kit::*;
use image::{Frame as ImageFrame, RgbaImage};
use platen_core::RgbImage;

use crate::theme;

pub type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

pub fn text(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(theme::UI_FONT)
        .text_size(px(size))
        .text_color(rgb(color))
        .child(content.into())
}

pub fn serif(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(theme::SERIF_FONT)
        .text_size(px(size))
        .text_color(rgb(color))
        .child(content.into())
}

/// Small tracked uppercase label.
pub fn caps(content: &str, size: f32, color: u32) -> Div {
    div()
        .font_family(theme::UI_FONT)
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(theme::tracked(&content.to_uppercase()))
}

pub fn vsep(height: f32) -> AnyElement {
    div().w(px(1.)).h(px(height)).flex_none().bg(rgb(theme::LINE_STRONG)).into_any_element()
}

/// Window-drag region behaviour for the custom title bar.
pub fn drag_window(event: &MouseDownEvent, window: &mut Window, _cx: &mut App) {
    if event.click_count >= 2 {
        window.titlebar_double_click();
    } else {
        window.start_window_move();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Outline,
    Ghost,
}

/// Title-bar / empty-state button with an optional shortcut hint.
pub fn screen_button(
    id: &'static str,
    caption: &'static str,
    hint: Option<&'static str>,
    kind: ButtonKind,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let (fg, hint_fg, bg, hover_bg, border) = match (kind, enabled) {
        (_, false) => (theme::FAINT, theme::FAINT, rgba(0x00000000), None, rgb(theme::LINE)),
        (ButtonKind::Primary, true) => (
            theme::PAPER_INK,
            theme::PAPER_INK_SOFT,
            rgb(theme::PAPER),
            Some(theme::PAPER_HOVER),
            rgb(theme::PAPER),
        ),
        (ButtonKind::Outline, true) => (theme::INK_SOFT, theme::FAINT, rgba(0x00000000), Some(theme::RAISED), rgb(theme::LINE_STRONG)),
        (ButtonKind::Ghost, true) => (theme::INK_SOFT, theme::FAINT, rgba(0x00000000), Some(theme::RAISED), rgba(0x00000000)),
    };
    let mut button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(caption)
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(28.))
        .px(px(12.))
        .rounded(px(5.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .child(text(caption, 11.5, fg).font_weight(FontWeight::MEDIUM));
    if let Some(hint) = hint {
        button = button.child(text(hint, 9.5, hint_fg).font_weight(FontWeight::MEDIUM));
    }
    if enabled {
        button = button.cursor_pointer().on_click(on_click);
        if let Some(hover) = hover_bg {
            button = button.hover(move |s| s.bg(rgb(hover)));
        }
    }
    button.test_support().into_any_element()
}

/// Section heading: Chinese label left, tracked English (and optional key) right.
pub fn section_header(zh: &str, en: &str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .mb(px(8.))
        .child(text(zh, 10.5, theme::MUTED).font_weight(FontWeight::MEDIUM))
        .child(caps(en, 8.0, theme::FAINT))
}

/// Faint field label with optional right-aligned note.
pub fn field_label(label: &str, note: Option<String>) -> AnyElement {
    let mut row = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(text(label.to_string(), 9.5, theme::FAINT).flex_none());
    if let Some(note) = note {
        row = row.child(text(note, 9.0, theme::FAINT).truncate().min_w_0());
    }
    row.into_any_element()
}

pub fn meta_row(key: &str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .py(px(3.))
        .child(div().w(px(28.)).flex_none().child(text(key.to_string(), 10.0, theme::FAINT)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .justify_end()
                .child(text(value, 10.5, theme::INK_SOFT).text_align(TextAlign::Right)),
        )
        .into_any_element()
}

pub fn canvas_note(title: &str, detail: &str, title_color: u32, detail_color: u32) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(9.))
        .px(px(24.))
        .child(serif(title.to_string(), 17.0, title_color))
        .child(text(detail.to_string(), 11.0, detail_color).text_align(TextAlign::Center))
        .into_any_element()
}

pub fn text_field(state: &Entity<InputState>, label: &'static str) -> AnyElement {
    div()
        .w_full()
        .h(px(30.))
        .flex()
        .items_center()
        .px(px(6.))
        .rounded(px(5.))
        .bg(rgb(theme::RAISED))
        .border_1()
        .border_color(rgb(theme::LINE_STRONG))
        .child(
            Input::new(state)
                .appearance(false)
                .bordered(false)
                .focus_bordered(false)
                .small()
                .w_full()
                .aria_label(label),
        )
        .into_any_element()
}

/// Bordered chip used for signature platform / tone choices.
pub fn choice_chip(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    aria: impl Into<SharedString>,
    selected: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(aria)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(24.))
        .px(px(8.))
        .rounded(px(4.))
        .bg(if selected { rgb(theme::RAISED) } else { rgba(0x00000000) })
        .border_1()
        .border_color(if selected { rgb(theme::ACCENT) } else { rgb(theme::LINE_STRONG) })
        .cursor_pointer()
        .hover(move |s| if selected { s } else { s.bg(rgb(theme::ROW_HOVER)) })
        .on_click(on_click)
        .child(
            text(label, 10.0, if selected { theme::INK } else { theme::MUTED })
                .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL }),
        )
        .test_support()
        .into_any_element()
}

/// One option of a segmented control.
pub struct Segment {
    pub id: ElementId,
    pub label: SharedString,
    pub aria: SharedString,
    pub selected: bool,
    pub on_click: ClickHandler,
}

/// Equal-width segmented control; the selected segment is raised and accented.
pub fn segmented(segments: Vec<Segment>) -> AnyElement {
    let children: Vec<AnyElement> = segments
        .into_iter()
        .map(|seg| {
            let selected = seg.selected;
            let on_click = seg.on_click;
            let mut cell = div()
                .id(seg.id)
                .role(Role::Button)
                .aria_label(seg.aria)
                .flex_1()
                .h_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .on_click(move |e, w, cx| on_click(e, w, cx))
                .child(
                    text(seg.label, 11.0, if selected { theme::INK } else { theme::MUTED })
                        .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL }),
                );
            cell = if selected {
                cell.bg(rgb(theme::RAISED_STRONG)).border_1().border_color(rgb(theme::LINE_STRONG))
            } else {
                cell.hover(|s| s.bg(rgb(theme::ROW_HOVER)))
            };
            cell.test_support().into_any_element()
        })
        .collect();
    div()
        .w_full()
        .h(px(32.))
        .flex()
        .flex_row()
        .gap(px(2.))
        .p(px(2.))
        .rounded(px(6.))
        .bg(rgb(theme::CANVAS))
        .border_1()
        .border_color(rgb(theme::LINE))
        .children(children)
        .into_any_element()
}

/// The on/off pill drawn inside a toggle row.
pub fn switch_track(value: bool) -> AnyElement {
    let track = div()
        .w(px(28.))
        .h(px(16.))
        .flex_none()
        .rounded_full()
        .bg(if value { rgb(theme::ACCENT) } else { rgb(theme::SWITCH_OFF) })
        .flex()
        .flex_row()
        .items_center()
        .px(px(2.));
    let track = if value { track.justify_end() } else { track.justify_start() };
    track
        .child(div().w(px(12.)).h(px(12.)).rounded_full().bg(if value {
            rgb(theme::PAPER_INK)
        } else {
            rgb(theme::MUTED)
        }))
        .into_any_element()
}

/// Small bordered button for the inspector footer; `active` marks the current mode.
pub fn compact_button(
    id: &'static str,
    caption: &'static str,
    aria: &'static str,
    active: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(aria)
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(24.))
        .px(px(9.))
        .rounded(px(5.))
        .bg(if active { rgb(theme::RAISED) } else { rgba(0x00000000) })
        .border_1()
        .border_color(if active { rgb(theme::ACCENT) } else { rgb(theme::LINE_STRONG) })
        .cursor_pointer()
        .hover(move |s| if active { s } else { s.bg(rgb(theme::ROW_HOVER)) })
        .on_click(on_click)
        .child(text(caption, 10.0, if active { theme::ACCENT } else { theme::INK_SOFT }).font_weight(FontWeight::MEDIUM))
        .test_support()
        .into_any_element()
}

/// Borderless accent text action ("在访达中显示", "取消").
pub fn link_button(
    id: &'static str,
    caption: &'static str,
    color: u32,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(caption)
        .flex_none()
        .px(px(4.))
        .py(px(1.))
        .rounded(px(3.))
        .cursor_pointer()
        .hover(|s| s.bg(rgb(theme::RAISED)))
        .on_click(on_click)
        .child(text(caption, 10.0, color).font_weight(FontWeight::MEDIUM))
        .test_support()
        .into_any_element()
}

/// Viewer toolbar button; `active` is the current zoom preset.
pub fn viewer_button(
    id: impl Into<ElementId>,
    caption: impl Into<SharedString>,
    aria: impl Into<SharedString>,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let selected = active && enabled;
    let fg = if !enabled {
        theme::FAINT
    } else if selected {
        theme::PAPER_INK
    } else {
        theme::INK_SOFT
    };
    let mut button = div()
        .id(id)
        .role(Role::Button)
        .aria_label(aria)
        .flex()
        .flex_row()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(10.))
        .rounded(px(5.))
        .bg(if selected { rgb(theme::PAPER) } else { rgba(0x00000000) })
        .border_1()
        .border_color(if selected {
            rgb(theme::PAPER)
        } else if enabled {
            rgb(theme::LINE_STRONG)
        } else {
            rgb(theme::LINE)
        })
        .child(text(caption, 10.5, fg).font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL }));
    if enabled {
        button = button.cursor_pointer().on_click(on_click);
        if !selected {
            button = button.hover(|s| s.bg(rgb(theme::RAISED)));
        }
    }
    button.test_support().into_any_element()
}

pub fn render_image_from_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(smallvec::SmallVec::from_buf([ImageFrame::new(buffer)]))))
}

pub fn render_image_from_rgb(img: &RgbImage) -> Option<Arc<RenderImage>> {
    render_image_from_bgra(img.width, img.height, img.to_bgra())
}
