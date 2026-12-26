//! Window chrome: title bar, filmstrip, canvas, status bar and toasts.

use std::time::Duration;

use gpui_kit::base::box_shadow;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use platen_core::{build_layout, LIGHTBOX_ASPECT, LIGHTBOX_EXPORT_WIDTH};

use super::{PlatenApp, ToastKind, STATUS_H, STRIP_W, TITLEBAR_H};
use crate::paths::display_path;
use crate::theme;
use crate::widgets::{canvas_note, caps, drag_window, screen_button, serif, text, vsep, ButtonKind};

/// Duration of the cross-fade from the optimistic sheet to the final preview.
const PREVIEW_FADE_MS: u64 = 180;

impl PlatenApp {
    pub(super) fn render_titlebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let can_export = !self.photos.is_empty() && !self.export_state.is_running();
        let in_lightbox = self.lightbox.is_some();
        let entry = self.photos.get(self.selected);
        let mut center: Vec<AnyElement> = Vec::new();
        match entry {
            Some(e) => {
                let (w, h) = e.meta.oriented_dimensions();
                center.push(
                    text(e.file_name.clone(), 12.5, theme::INK)
                        .font_weight(FontWeight::MEDIUM)
                        .truncate()
                        .min_w_0()
                        .into_any_element(),
                );
                center.push(vsep(12.));
                center.push(
                    text(
                        format!("{w} × {h}  ·  {}  ·  {:.1} MP", e.meta.aspect_label(), e.meta.megapixels()),
                        10.5,
                        theme::MUTED,
                    )
                    .flex_none()
                    .into_any_element(),
                );
            }
            None => center.push(text("未装入照片", 12.0, theme::FAINT).into_any_element()),
        }

        div()
            .h(px(TITLEBAR_H))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .bg(rgb(theme::SHELL))
            .border_b_1()
            .border_color(rgb(theme::LINE))
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .pl(px(84.))
                    .pr(px(12.))
                    .gap(px(10.))
                    .on_mouse_down(MouseButton::Left, drag_window)
                    .child(serif("Platen", 17.5, theme::INK))
                    .child(vsep(12.))
                    .child(text("装裱台", 10.5, theme::FAINT)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(10.))
                    .on_mouse_down(MouseButton::Left, drag_window)
                    .children(center),
            )
            .child(
                div()
                    .h_full()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap(px(8.))
                    .pl(px(12.))
                    .pr(px(16.))
                    .child(screen_button(
                        "open-any",
                        "打开…",
                        Some("⌘O"),
                        ButtonKind::Ghost,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_any(cx)),
                    ))
                    .child(screen_button(
                        "toggle-lightbox",
                        if in_lightbox { "返回装裱" } else { "灯箱" },
                        Some("L"),
                        ButtonKind::Ghost,
                        !self.photos.is_empty(),
                        cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_lightbox(cx)),
                    ))
                    .when(!in_lightbox, |row| {
                        row.child(screen_button(
                            "export-all",
                            "导出全部",
                            Some("⇧⌘E"),
                            ButtonKind::Outline,
                            can_export,
                            cx.listener(|this, _: &ClickEvent, _, cx| this.start_export_all(cx)),
                        ))
                    })
                    .child(screen_button(
                        "export-current",
                        if in_lightbox { "导出灯箱" } else { "导出当前" },
                        Some("⌘E"),
                        ButtonKind::Primary,
                        can_export,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.start_export_current(cx)),
                    )),
            )
            .into_any_element()
    }

    pub(super) fn render_filmstrip(&self, cx: &mut Context<Self>) -> AnyElement {
        let len = self.photos.len();
        let mut items: Vec<AnyElement> = Vec::with_capacity(len);
        for (idx, entry) in self.photos.iter().enumerate() {
            let selected = idx == self.selected;
            let thumb: AnyElement = match &entry.thumb {
                Some(image) => img(image.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element(),
                None => div().size_full().into_any_element(),
            };
            let tile = div()
                .w_full()
                .h(px(66.))
                .rounded(px(3.))
                .overflow_hidden()
                .bg(rgb(theme::TILE))
                .border_1()
                .border_color(if selected { rgb(theme::ACCENT) } else { rgb(theme::LINE) })
                .child(div().size_full().p(px(2.)).child(thumb));
            let number_color = if selected { theme::ACCENT } else { theme::FAINT };
            let mut left = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(5.))
                .child(text(format!("{:02}", idx + 1), 9.5, number_color).font_weight(FontWeight::MEDIUM));
            if !entry.title.trim().is_empty() {
                // Serif "T": this photo carries its own work title.
                left = left.child(serif("T", 9.5, if selected { theme::ACCENT } else { theme::MUTED }));
            }
            let caption_row = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(1.))
                .child(left)
                .child(text(entry.meta.aspect_label(), 9.0, if selected { theme::MUTED } else { theme::FAINT }));
            let aria = if entry.title.trim().is_empty() {
                format!("选择 {}", entry.file_name)
            } else {
                format!("选择 {}（{}）", entry.file_name, entry.title.trim())
            };
            items.push(
                div()
                    .id(("photo", idx))
                    .role(Role::Button)
                    .aria_label(aria)
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .opacity(if selected { 1.0 } else { 0.8 })
                    .cursor_pointer()
                    .hover(|s| s.opacity(1.0))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.focus_root(window, cx);
                        this.select_index(idx, window, cx)
                    }))
                    .child(tile)
                    .child(caption_row)
                    .test_support()
                    .into_any_element(),
            );
        }
        if items.is_empty() {
            items.push(div().child(text("暂无底片", 10.5, theme::FAINT)).into_any_element());
        }

        div()
            .w(px(STRIP_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(theme::SHELL))
            .border_r_1()
            .border_color(rgb(theme::LINE))
            .child(
                div()
                    .h(px(34.))
                    .flex_none()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .child(caps("底片", 8.5, theme::FAINT))
                    .child(text(format!("{len:02}"), 9.5, theme::FAINT).font_weight(FontWeight::MEDIUM)),
            )
            .child(
                div()
                    .id("filmstrip")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(14.))
                    .px(px(14.))
                    .pt(px(4.))
                    .pb(px(20.))
                    .overflow_y_scroll()
                    .track_scroll(&self.strip_scroll)
                    .children(items),
            )
            .into_any_element()
    }

    pub(super) fn render_canvas(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let (avail_w, avail_h) = self.canvas_avail(window);
        let key = self.preview_key(self.selected);
        let final_img = key.as_ref().and_then(|k| self.preview.as_ref().filter(|p| &p.key == k));
        let opt_img = key.as_ref().and_then(|k| self.optimistic.as_ref().filter(|p| &p.key == k));

        let body: AnyElement = if let Some(state) = &self.lightbox {
            self.render_lightbox_table(state, window, cx)
        } else if let Some(base) = final_img.or(opt_img) {
            let (iw, ih) = (base.width as f32, base.height as f32);
            let scale = (avail_w / iw).min(avail_h / ih).max(0.01);
            let dw = (iw * scale).floor().max(1.0);
            let dh = (ih * scale).floor().max(1.0);
            let mut layers: Vec<AnyElement> = Vec::new();
            if let Some(opt) = opt_img {
                layers.push(
                    img(opt.image.clone())
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(px(dw))
                        .h(px(dh))
                        .object_fit(ObjectFit::Fill)
                        .into_any_element(),
                );
            }
            if let Some(fin) = final_img {
                let layer = div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .w(px(dw))
                    .h(px(dh))
                    .child(img(fin.image.clone()).w(px(dw)).h(px(dh)).object_fit(ObjectFit::Fill));
                layers.push(if opt_img.is_some() {
                    layer
                        .with_animation(
                            ("preview-fade", self.preview_fade_seq),
                            Animation::new(Duration::from_millis(PREVIEW_FADE_MS)).with_easing(ease_out_quint()),
                            |el, delta| el.opacity(delta),
                        )
                        .into_any_element()
                } else {
                    layer.into_any_element()
                });
            }
            div()
                .relative()
                .w(px(dw))
                .h(px(dh))
                .shadow(vec![
                    // Hairline ring: keeps the darkroom mat's edge visible on the near-black canvas.
                    box_shadow(px(0.), px(0.), px(0.), px(1.), hsla(0., 0., 1., 0.07)),
                    box_shadow(px(0.), px(2.), px(6.), px(0.), hsla(0., 0., 0., 0.45)),
                    box_shadow(px(0.), px(22.), px(56.), px(-6.), hsla(0., 0., 0., 0.55)),
                ])
                .children(layers)
                .into_any_element()
        } else if let Some(err) = &self.folder_error {
            self.render_empty_state("尚未装入底片", err, cx)
        } else if self.photos.is_empty() {
            // No photos and no error: the first open is still reading headers.
            canvas_note("正在装片", &display_path(&self.folder), theme::INK_SOFT, theme::FAINT)
        } else if let Some(err) = &self.preview_error {
            canvas_note("无法显影", err, theme::INK_SOFT, theme::FAINT)
        } else {
            let name = self.photos.get(self.selected).map(|e| e.file_name.clone()).unwrap_or_default();
            canvas_note("正在显影", &name, theme::INK_SOFT, theme::FAINT)
        };

        let mut root = div()
            .id("canvas-area")
            .relative()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(rgb(theme::CANVAS))
            .flex()
            .items_center()
            .justify_center()
            .drag_over::<ExternalPaths>(|style, _, _, _| style.bg(rgb(theme::CANVAS_DROP)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus_root(window, cx);
                    if event.click_count >= 2 {
                        this.open_viewer(window, cx);
                    }
                }),
            )
            .child(body);
        if !self.photos.is_empty() {
            root = root.child(
                div()
                    .absolute()
                    .bottom(px(14.))
                    .right(px(18.))
                    .child(text("双击或 Space 查看原图", 10.0, theme::FAINT)),
            );
            if self.lightbox.as_ref().map_or(self.preview_loading && self.preview_error.is_none(), |l| l.loading) {
                root = root.child(
                    div()
                        .absolute()
                        .bottom(px(14.))
                        .left(px(18.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            div()
                                .w(px(5.))
                                .h(px(5.))
                                .rounded_full()
                                .bg(rgb(theme::ACCENT))
                                .with_animation(
                                    "developing-pulse",
                                    Animation::new(Duration::from_millis(900)).repeat(),
                                    |el, delta| el.opacity(0.35 + 0.65 * (1.0 - (delta * 2.0 - 1.0).abs())),
                                ),
                        )
                        .child(text("显影中", 10.0, theme::FAINT)),
                );
            }
        }
        root.test_support().into_any_element()
    }

    fn render_empty_state(&self, heading: &str, detail: &str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .px(px(32.))
            .child(serif(heading.to_string(), 18.0, theme::INK_SOFT))
            .child(text(detail.to_string(), 11.0, theme::MUTED).text_align(TextAlign::Center))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .mt(px(4.))
                    .child(screen_button(
                        "empty-open-any",
                        "打开照片或文件夹…",
                        Some("⌘O"),
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_any(cx)),
                    ))
                    .child(screen_button(
                        "empty-open-folder",
                        "打开文件夹…",
                        Some("⇧⌘O"),
                        ButtonKind::Outline,
                        true,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_folder(cx)),
                    )),
            )
            .child(text("也可以把照片或文件夹直接拖进窗口", 10.0, theme::FAINT))
            .into_any_element()
    }

    pub(super) fn render_statusbar(&self) -> AnyElement {
        const LIGHTBOX_HINTS: &[(&str, &str)] = &[("← →", "切换"), ("Space", "原图"), ("L", "返回装裱"), ("Tab", "专注")];
        const HINTS: &[(&str, &str)] = &[
            ("← →", "切换"),
            ("Space", "原图"),
            ("1 2 3", "底纸"),
            ("B", "版式"),
            ("H", "细线"),
            ("C", "题注"),
            ("L", "灯箱"),
            ("Tab", "专注"),
        ];
        let left: Vec<AnyElement> = if self.lightbox.is_some() { LIGHTBOX_HINTS } else { HINTS }
            .iter()
            .map(|(key, action)| {
                div()
                    .flex()
                    .flex_row()
                    .flex_none()
                    .items_center()
                    .gap(px(5.))
                    .child(text(*key, 9.5, theme::MUTED).font_weight(FontWeight::MEDIUM))
                    .child(text(*action, 9.5, theme::FAINT))
                    .into_any_element()
            })
            .collect();

        let mut right: Vec<AnyElement> = Vec::new();
        if let super::export::ExportState::Running { done, total, .. } = &self.export_state {
            let label = if self.export_state.is_cancelling() {
                "正在取消导出…".to_string()
            } else {
                format!("导出中 {done} / {total}")
            };
            right.push(text(label, 9.5, theme::ACCENT).font_weight(FontWeight::MEDIUM).into_any_element());
            right.push(vsep(10.));
        }
        if let Some(entry) = self.photos.get(self.selected) {
            let layout = build_layout(&entry.meta, &self.frame_options(self.selected));
            let mp = layout.canvas_w as f64 * layout.canvas_h as f64 / 1_000_000.0;
            let icc = entry.icc_desc.clone().unwrap_or_else(|| if entry.has_icc { "ICC".into() } else { "无 ICC".into() });
            right.push(
                text(format!("{:02} / {:02}", self.selected + 1, self.photos.len()), 9.5, theme::MUTED)
                    .font_weight(FontWeight::MEDIUM)
                    .into_any_element(),
            );
            right.push(vsep(10.));
            let size = match &self.lightbox {
                Some(_) => format!("灯箱 {LIGHTBOX_EXPORT_WIDTH} × {:.0}", LIGHTBOX_EXPORT_WIDTH as f32 / LIGHTBOX_ASPECT),
                None => format!("成片 {} × {}  ·  {mp:.0} MP", layout.canvas_w, layout.canvas_h),
            };
            right.push(text(size, 9.5, theme::FAINT).into_any_element());
            right.push(vsep(10.));
            right.push(text(icc, 9.5, theme::FAINT).truncate().into_any_element());
        }

        div()
            .h(px(STATUS_H))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(16.))
            .px(px(16.))
            .bg(rgb(theme::SHELL))
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .child(div().flex().flex_row().items_center().gap(px(16.)).overflow_hidden().min_w_0().children(left))
            .child(div().flex().flex_row().flex_none().items_center().gap(px(9.)).children(right))
            .into_any_element()
    }

    /// Floating message above the status bar; click to dismiss.
    pub(super) fn render_toast(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let toast = self.toast.as_ref()?;
        let (dot, fg) = match toast.kind {
            ToastKind::Info => (theme::ACCENT, theme::INK_SOFT),
            ToastKind::Error => (theme::DANGER, theme::INK),
        };
        let bottom = if self.viewer.is_some() { 44.0 } else { STATUS_H + 16.0 };
        Some(
            div()
                .absolute()
                .bottom(px(bottom))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(
                    div()
                        .id(("toast", toast.seq))
                        .role(Role::Alert)
                        .aria_label(toast.text.clone())
                        .max_w(px(620.))
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(9.))
                        .px(px(14.))
                        .py(px(8.))
                        .rounded(px(7.))
                        .bg(rgb(theme::RAISED_STRONG))
                        .border_1()
                        .border_color(rgb(theme::LINE_STRONG))
                        .shadow(vec![box_shadow(px(0.), px(8.), px(24.), px(-4.), hsla(0., 0., 0., 0.6))])
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.dismiss_toast(cx)))
                        .child(div().w(px(6.)).h(px(6.)).flex_none().rounded_full().bg(rgb(dot)))
                        .child(text(toast.text.clone(), 11.0, fg).min_w_0())
                        .test_support()
                        .with_animation(
                            ("toast-in", toast.seq),
                            Animation::new(Duration::from_millis(160)).with_easing(ease_out_quint()),
                            |el, delta| el.opacity(delta),
                        ),
                )
                .into_any_element(),
        )
    }
}
