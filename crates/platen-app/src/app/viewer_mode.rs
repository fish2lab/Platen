//! Original-pixel viewer: decode on demand, zoom presets, pan and its view.

use std::sync::atomic::Ordering;

use gpui_kit::base::box_shadow;
use gpui_kit::*;
use platen_core::{display_image_from_bytes, PhotoSource};

use super::PlatenApp;
use crate::theme;
use crate::viewer::{
    clamp_pan, display_size, framed_photo_width, needed_long_edge, stage_size, ViewerImage, ViewerState, ViewerZoom,
    VIEWER_BAR_H, VIEWER_HINT_H,
};
use crate::widgets::{canvas_note, drag_window, render_image_from_bgra, text, viewer_button, vsep};

const SUPERSEDED: &str = "superseded";

impl PlatenApp {
    pub(super) fn open_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            return;
        };
        let (orig_w, orig_h) = entry.meta.oriented_dimensions();
        self.viewer = Some(ViewerState {
            path: entry.path.clone(),
            file_name: entry.file_name.clone(),
            orig_w,
            orig_h,
            zoom: ViewerZoom::Framed,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging: false,
            drag_last: None,
            image: None,
            loading: false,
            error: None,
        });
        self.focus_root(window, cx);
        self.request_viewer_decode(window, cx);
        cx.notify();
    }

    /// Drop viewer state and invalidate its in-flight decode.
    pub(super) fn close_viewer_state(&mut self) -> bool {
        if self.viewer.take().is_none() {
            return false;
        }
        self.viewer_seq += 1;
        self.viewer_latest.store(self.viewer_seq, Ordering::SeqCst);
        true
    }

    pub(super) fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_viewer_state() {
            self.focus_root(window, cx);
        }
    }

    fn viewer_display_size(&self, window: &Window) -> Option<(f32, f32)> {
        let v = self.viewer.as_ref()?;
        let framed = self.viewer_framed_width(v.zoom, window)?;
        Some(display_size(v.orig_w, v.orig_h, v.zoom, window.scale_factor(), framed))
    }

    /// On-screen width of the photo inside the framed preview (0 for percent zooms).
    fn viewer_framed_width(&self, zoom: ViewerZoom, window: &Window) -> Option<f32> {
        let entry = self.photos.get(self.selected)?;
        if zoom != ViewerZoom::Framed {
            return Some(0.0);
        }
        let (avail_w, avail_h) = self.canvas_avail(window);
        Some(framed_photo_width(&entry.meta, &self.frame_options(self.selected), avail_w, avail_h))
    }

    fn request_viewer_decode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(entry), Some(v)) = (self.photos.get(self.selected), self.viewer.as_ref()) else {
            return;
        };
        let Some(framed) = self.viewer_framed_width(v.zoom, window) else {
            return;
        };
        let needed = needed_long_edge(v.orig_w, v.orig_h, v.zoom, window.scale_factor(), framed);
        if v.image.as_ref().is_some_and(|img| img.long_edge >= needed) {
            if let Some(v) = &mut self.viewer {
                v.loading = false;
            }
            return;
        }
        let path = entry.path.clone();
        let cached_base = self.cached_base(&path).filter(|b| b.long_edge() >= needed);
        self.viewer_seq += 1;
        let seq = self.viewer_seq;
        self.viewer_latest.store(seq, Ordering::SeqCst);
        if let Some(v) = &mut self.viewer {
            v.loading = true;
            v.error = None;
        }
        let latest = self.viewer_latest.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let current = || latest.load(Ordering::SeqCst) == seq;
                    if !current() {
                        return Err(SUPERSEDED.to_string());
                    }
                    let decoded = match cached_base {
                        Some(base) => (base.to_bgra(), base.width, base.height, base.long_edge()),
                        None => {
                            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                            if !current() {
                                return Err(SUPERSEDED.to_string());
                            }
                            let source = PhotoSource::from_bytes(&path, &bytes).map_err(|e| e.to_string())?;
                            let img = display_image_from_bytes(&bytes, source.icc.as_ref(), source.metadata.orientation, needed)
                                .map_err(|e| e.to_string())?;
                            let (w, h, long) = (img.width, img.height, img.long_edge());
                            (img.into_bgra(), w, h, long)
                        }
                    };
                    if !current() {
                        return Err(SUPERSEDED.to_string());
                    }
                    Ok::<_, String>(decoded)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.viewer_seq != seq {
                    return;
                }
                let Some(v) = &mut app.viewer else {
                    return;
                };
                match result {
                    Err(err) if err == SUPERSEDED => return,
                    Err(err) => {
                        v.loading = false;
                        v.error = Some(format!("无法解析原图：{err}"));
                    }
                    Ok((bgra, w, h, long)) => {
                        v.loading = false;
                        match render_image_from_bgra(w, h, bgra) {
                            Some(image) => {
                                v.image = Some(ViewerImage { image, long_edge: long });
                                v.error = None;
                            }
                            None => v.error = Some("无法创建预览纹理".into()),
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn set_viewer_zoom(&mut self, zoom: ViewerZoom, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &mut self.viewer else {
            return;
        };
        if v.zoom == zoom {
            return;
        }
        v.zoom = zoom;
        v.reset_pan();
        self.request_viewer_decode(window, cx);
        cx.notify();
    }

    /// Point the open viewer at the newly selected photo.
    pub(super) fn sync_viewer_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            self.close_viewer_state();
            cx.notify();
            return;
        };
        let (orig_w, orig_h) = entry.meta.oriented_dimensions();
        if let Some(v) = &mut self.viewer {
            v.path = entry.path.clone();
            v.file_name = entry.file_name.clone();
            v.orig_w = orig_w;
            v.orig_h = orig_h;
            v.reset_pan();
            v.image = None;
            v.loading = false;
            v.error = None;
        }
        self.request_viewer_decode(window, cx);
        cx.notify();
    }

    fn viewer_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(zoom) = self.viewer.as_ref().map(|v| v.zoom) else {
            return;
        };
        if event.click_count >= 2 {
            let next = if zoom == ViewerZoom::Framed { ViewerZoom::Pct100 } else { ViewerZoom::Framed };
            self.set_viewer_zoom(next, window, cx);
            return;
        }
        let Some(v) = &mut self.viewer else {
            return;
        };
        v.dragging = true;
        v.drag_last = Some((f32::from(event.position.x), f32::from(event.position.y)));
        cx.notify();
    }

    fn viewer_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &mut self.viewer else {
            return;
        };
        if !v.dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            v.dragging = false;
            v.drag_last = None;
            cx.notify();
            return;
        }
        let pos = (f32::from(event.position.x), f32::from(event.position.y));
        let last = v.drag_last.replace(pos).unwrap_or(pos);
        self.pan_viewer(pos.0 - last.0, pos.1 - last.1, window, cx);
    }

    fn viewer_mouse_up(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.viewer {
            v.dragging = false;
            v.drag_last = None;
        }
        cx.notify();
    }

    fn viewer_scroll(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => (l.x * 24.0, l.y * 24.0),
        };
        self.pan_viewer(-dx, -dy, window, cx);
    }

    fn pan_viewer(&mut self, dx: f32, dy: f32, window: &Window, cx: &mut Context<Self>) {
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let Some((disp_w, disp_h)) = self.viewer_display_size(window) else {
            return;
        };
        let vp = window.viewport_size();
        let (stage_w, stage_h) = stage_size(f32::from(vp.width), f32::from(vp.height));
        if let Some(v) = &mut self.viewer {
            (v.pan_x, v.pan_y) = clamp_pan(v.pan_x + dx, v.pan_y + dy, disp_w, disp_h, stage_w, stage_h);
        }
        cx.notify();
    }

    pub(super) fn render_viewer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(viewer) = self.viewer.as_ref() else {
            return div().into_any_element();
        };
        let zoom = viewer.zoom;
        let can_step = self.photos.len() > 1;
        let viewport = window.viewport_size();
        let (stage_w, stage_h) = stage_size(f32::from(viewport.width), f32::from(viewport.height));

        let mut zoom_buttons: Vec<AnyElement> = Vec::new();
        for preset in ViewerZoom::ALL {
            zoom_buttons.push(viewer_button(
                format!("viewer-zoom-{}", preset.slug()),
                preset.label(),
                format!("原图缩放 {}", preset.label()),
                zoom == preset,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| this.set_viewer_zoom(preset, window, cx)),
            ));
        }

        let position = format!("{:02} / {:02}", self.selected + 1, self.photos.len());
        let mut detail = vec![
            text(format!("{} × {}", viewer.orig_w, viewer.orig_h), 10.0, theme::MUTED).into_any_element(),
            text(position, 10.0, theme::FAINT).into_any_element(),
        ];
        if viewer.loading {
            detail.push(text("正在解析原图…", 10.0, theme::ACCENT).into_any_element());
        }
        let info = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(text(viewer.file_name.clone(), 12.5, theme::INK).font_weight(FontWeight::MEDIUM).truncate())
            .child(div().flex().flex_row().items_center().gap(px(10.)).children(detail));

        let bar = div()
            .flex_none()
            .w_full()
            .h(px(VIEWER_BAR_H))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.))
            .pl(px(84.))
            .pr(px(16.))
            .bg(rgb(theme::SHELL))
            .border_b_1()
            .border_color(rgb(theme::LINE))
            .child(viewer_button(
                "viewer-back",
                "← 返回装裱",
                "返回装裱",
                false,
                true,
                cx.listener(|this, _: &ClickEvent, window, cx| this.close_viewer(window, cx)),
            ))
            .child(vsep(18.))
            .child(info)
            .child(div().flex_1().min_w(px(24.)).h_full().on_mouse_down(MouseButton::Left, drag_window))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .child(viewer_button(
                        "viewer-prev",
                        "上一张",
                        "原图上一张",
                        false,
                        can_step,
                        cx.listener(|this, _: &ClickEvent, window, cx| this.step(-1, window, cx)),
                    ))
                    .child(viewer_button(
                        "viewer-next",
                        "下一张",
                        "原图下一张",
                        false,
                        can_step,
                        cx.listener(|this, _: &ClickEvent, window, cx| this.step(1, window, cx)),
                    ))
                    .child(vsep(18.))
                    .child(div().flex().flex_row().items_center().gap(px(4.)).children(zoom_buttons)),
            );

        let stage_child = match (viewer.image.as_ref(), self.viewer_display_size(window)) {
            (Some(image), Some((disp_w, disp_h))) => {
                let (pan_x, pan_y) = clamp_pan(viewer.pan_x, viewer.pan_y, disp_w, disp_h, stage_w, stage_h);
                div()
                    .absolute()
                    .left(px((stage_w - disp_w) * 0.5 + pan_x))
                    .top(px((stage_h - disp_h) * 0.5 + pan_y))
                    .w(px(disp_w))
                    .h(px(disp_h))
                    .bg(rgb(theme::PAPER))
                    .border_1()
                    .border_color(rgb(theme::PAPER_LINE))
                    .shadow(vec![
                        box_shadow(px(0.), px(2.), px(8.), px(0.), hsla(0., 0., 0., 0.22)),
                        box_shadow(px(0.), px(18.), px(44.), px(-8.), hsla(0., 0., 0., 0.32)),
                    ])
                    .child(img(image.image.clone()).w(px(disp_w)).h(px(disp_h)).object_fit(ObjectFit::Fill))
                    .into_any_element()
            }
            _ => match &viewer.error {
                Some(err) => canvas_note("无法打开原图", err, theme::PAPER_INK, theme::PAPER_INK_SOFT),
                None => canvas_note(
                    "正在解析原图",
                    &format!("{} · {} × {}", viewer.file_name, viewer.orig_w, viewer.orig_h),
                    theme::PAPER_INK,
                    theme::PAPER_INK_SOFT,
                ),
            },
        };
        let grab = viewer.dragging;
        let mut stage = div()
            .id("viewer-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(theme::PAPER));
        if zoom != ViewerZoom::Framed {
            stage = if grab { stage.cursor_grabbing() } else { stage.cursor_grab() };
        }
        let stage = stage
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus_root(window, cx);
                    this.viewer_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| this.viewer_mouse_move(event, window, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.viewer_mouse_up(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _: &MouseUpEvent, _, cx| this.viewer_mouse_up(cx)))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| this.viewer_scroll(event, window, cx)))
            .child(stage_child)
            .test_support()
            .into_any_element();

        let hint = div()
            .flex_none()
            .w_full()
            .h(px(VIEWER_HINT_H))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(theme::SHELL))
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .child(text(
                "← → 切换  ·  0 装裱大小 · 1–4 缩放  ·  滚轮 / 拖动 平移  ·  双击 100% ↔ 装裱  ·  Esc / Space 关闭",
                10.0,
                theme::MUTED,
            ));

        div()
            .id("viewer-root")
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::SHELL))
            .child(bar)
            .child(stage)
            .child(hint)
            .into_any_element()
    }
}
