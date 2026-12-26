//! Right-hand inspector: frame choices, work title & signature, capture info
//! and the export footer.

use gpui_kit::*;
use platen_core::exif_meta::format_number;
use platen_core::{FilmFormat, FrameStyle, MatSurface, SignaturePlatform, SignatureTone};

use super::export::{ExportState, ExportTarget};
use super::{PlatenApp, INSPECTOR_W};
use crate::paths::display_path;
use crate::theme;
use crate::widgets::{
    caps, choice_chip, compact_button, field_label, link_button, meta_row, section_header, segmented, switch_track,
    text, text_field, Segment,
};

/// One-line description of each layout family.
fn style_blurb(style: FrameStyle) -> &'static str {
    match style {
        FrameStyle::Colophon => "下沉留白 · 衬线版号与左右两栏参数",
        FrameStyle::Folio => "紧凑编辑版 · 细线分隔与单行题注",
        FrameStyle::Museum => "居中装裱 · 居中堆叠的展签",
    }
}

fn surface_key(surface: MatSurface) -> &'static str {
    match surface {
        MatSurface::ArchivalPaper => "1",
        MatSurface::CottonRag => "2",
        MatSurface::DarkroomCharcoal => "3",
    }
}

fn section(header: Div, body: impl IntoElement, last: bool) -> AnyElement {
    let el = div().flex().flex_col().w_full().child(header).child(body);
    if last {
        el.into_any_element()
    } else {
        el.pb(px(12.)).mb(px(12.)).border_b_1().border_color(rgb(theme::LINE_SOFT)).into_any_element()
    }
}

impl PlatenApp {
    /// Mat swatch card: the mat colour with a small photo-shaped window.
    fn surface_card(&self, surface: MatSurface, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.surface == surface;
        let pal = surface.palette();
        div()
            .id(format!("surface-{}", surface.slug()))
            .role(Role::Button)
            .aria_label(format!("底纸 {}", surface.label()))
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(5.))
            .rounded(px(6.))
            .border_1()
            .border_color(if selected { rgb(theme::ACCENT) } else { rgb(theme::LINE) })
            .bg(if selected { rgb(theme::RAISED) } else { rgba(0x00000000) })
            .cursor_pointer()
            .hover(move |s| if selected { s } else { s.bg(rgb(theme::ROW_HOVER)).border_color(rgb(theme::LINE_STRONG)) })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.set_surface(surface, cx);
                this.focus_root(window, cx);
            }))
            .child(
                div()
                    .w_full()
                    .h(px(38.))
                    .rounded(px(3.))
                    .bg(rgb(theme::hex(pal.background)))
                    .border_1()
                    .border_color(rgb(theme::hex(pal.hairline)))
                    .flex()
                    .flex_col()
                    .items_center()
                    .pt(px(6.))
                    .gap(px(4.))
                    .child(div().w(px(34.)).h(px(17.)).bg(rgb(theme::hex(pal.muted))))
                    .child(div().w(px(18.)).h(px(2.)).bg(rgb(theme::hex(pal.ink)))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .px(px(2.))
                    .child(
                        text(surface.label(), 10.5, if selected { theme::INK } else { theme::INK_SOFT })
                            .font_weight(if selected { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                            .truncate(),
                    )
                    .child(text(surface_key(surface), 9.0, theme::FAINT)),
            )
            .test_support()
            .into_any_element()
    }

    /// Toggle cell used side by side for 细线 / 题注.
    fn toggle_cell(
        &self,
        id: &'static str,
        title: &'static str,
        key: &'static str,
        value: bool,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(format!("切换{title}"))
            .flex_1()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(32.))
            .px(px(9.))
            .rounded(px(5.))
            .border_1()
            .border_color(rgb(theme::LINE))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(theme::ROW_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                on_toggle(this, cx);
                this.focus_root(window, cx);
            }))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_baseline()
                    .gap(px(5.))
                    .child(text(title, 11.5, if value { theme::INK } else { theme::MUTED }))
                    .child(text(key, 9.0, theme::FAINT)),
            )
            .child(switch_track(value))
            .test_support()
            .into_any_element()
    }

    fn render_frame_sections(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let cards: Vec<AnyElement> = MatSurface::ALL.iter().map(|s| self.surface_card(*s, cx)).collect();
        let surface = section(
            section_header("底纸", "SURFACE"),
            div().flex().flex_row().gap(px(6.)).children(cards),
            false,
        );

        let segments = FrameStyle::ALL
            .iter()
            .map(|&style| Segment {
                id: format!("style-{}", style.slug()).into(),
                label: style.label().into(),
                aria: format!("版式 {}", style.label()).into(),
                selected: self.style == style,
                on_click: Box::new(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_style(style, cx);
                    this.focus_root(window, cx);
                })),
            })
            .collect();
        let layout = section(
            section_header("版式", "LAYOUT · B"),
            div()
                .flex()
                .flex_col()
                .gap(px(7.))
                .child(segmented(segments))
                .child(text(style_blurb(self.style), 9.5, theme::FAINT).px(px(2.))),
            false,
        );

        let details = section(
            section_header("细节", "DETAILS"),
            div()
                .flex()
                .flex_row()
                .gap(px(6.))
                .child(self.toggle_cell("toggle-hairline", "细线", "H", self.hairline, |this, cx| this.toggle_hairline(cx), cx))
                .child(self.toggle_cell("toggle-caption", "题注", "C", self.caption, |this, cx| this.toggle_caption(cx), cx)),
            false,
        );
        vec![surface, layout, details]
    }

    fn render_work_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut platform_chips: Vec<AnyElement> = vec![choice_chip(
            "sig-platform-none",
            "无",
            "署名平台 无",
            self.signature_platform.is_none(),
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.set_signature_platform(None, cx);
                this.focus_root(window, cx);
            }),
        )];
        for platform in SignaturePlatform::ALL {
            platform_chips.push(choice_chip(
                format!("sig-platform-{}", platform.slug()),
                platform.label(),
                format!("署名平台 {}", platform.english_label()),
                self.signature_platform == Some(platform),
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_signature_platform(Some(platform), cx);
                    this.focus_root(window, cx);
                }),
            ));
        }
        let tone_chips: Vec<AnyElement> = SignatureTone::ALL
            .into_iter()
            .map(|tone| {
                choice_chip(
                    format!("sig-tone-{}", tone.slug()),
                    tone.label(),
                    format!("署名色调 {}", tone.english_label()),
                    self.signature_tone == tone,
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_signature_tone(tone, cx);
                        this.focus_root(window, cx);
                    }),
                )
            })
            .collect();

        let has_signature = self.signature_platform.is_some() || !self.signature_handle.trim().is_empty();
        let title_note = self
            .photos
            .get(self.selected)
            .map(|_| format!("仅第 {:02} 张", self.selected + 1));

        let mut signature_block = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(field_label("署名", Some("画面右下 · 所有照片".into())))
            .child(div().flex().flex_row().flex_wrap().gap(px(5.)).children(platform_chips))
            .child(text_field(&self.handle_input, "署名账号"));
        if has_signature {
            signature_block = signature_block.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(text("色调", 9.5, theme::FAINT))
                    .child(div().flex().flex_row().gap(px(5.)).children(tone_chips)),
            );
        }

        section(
            section_header("作品", "WORK"),
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(field_label("作品名", title_note))
                        .child(text_field(&self.title_input, "作品名")),
                )
                .child(signature_block),
            false,
        )
    }

    /// Light table: which film the selected photo lies on.
    fn render_film_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let chosen = self.photos.get(self.selected).and_then(|e| e.format);
        let options = std::iter::once(None).chain(FilmFormat::ALL.map(Some));
        let chips: Vec<AnyElement> = options
            .map(|format| {
                let label = format.map_or("自动", FilmFormat::label);
                choice_chip(
                    format!("film-{}", format.map_or("auto", FilmFormat::slug)),
                    label,
                    format!("画幅 {label}"),
                    chosen == format,
                    cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.set_film_format(format, cx);
                        this.focus_root(window, cx);
                    }),
                )
            })
            .collect();
        let frame = self.lightbox.as_ref().and_then(|l| l.table.as_ref()).and_then(|(plan, _)| plan.frames.get(self.selected));
        let note = frame.map(|f| {
            let crop = if f.is_cropped() { "围绕人脸与主体裁切" } else { "完整画面" };
            format!("{} · {:.0} × {:.0} mm · {crop}", f.format.label(), f.mm.0, f.mm.1)
        });
        section(
            section_header("画幅", "FILM"),
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(field_label("所有底片同一比例尺", Some(format!("仅第 {:02} 张", self.selected + 1))))
                .child(div().flex().flex_row().flex_wrap().gap(px(5.)).children(chips))
                .child(text(note.unwrap_or_default(), 9.5, theme::FAINT).px(px(2.))),
            false,
        )
    }

    fn render_capture_section(&self) -> AnyElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        if let Some(entry) = self.photos.get(self.selected) {
            let m = &entry.meta;
            if let Some(camera) = m.camera_line() {
                rows.push(meta_row("机身", camera));
            }
            if let Some(lens) = m.lens_line() {
                rows.push(meta_row("镜头", lens));
            }
            let mut expo: Vec<String> = Vec::new();
            if let Some(f) = m.f_number {
                expo.push(format!("f/{}", format_number(f)));
            }
            if let Some(t) = m.exposure_time.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                expo.push(format!("{t} s"));
            }
            if let Some(iso) = m.iso {
                expo.push(format!("ISO {iso}"));
            }
            if !expo.is_empty() {
                rows.push(meta_row("曝光", expo.join(" · ")));
            }
            if let Some(film) = m.film_simulation.as_deref() {
                rows.push(meta_row("胶片", film.to_uppercase()));
            }
            if let Some(date) = m.date_time_original.as_deref().and_then(ui_date) {
                rows.push(meta_row("日期", date));
            }
            let icc = entry.icc_desc.clone().unwrap_or_else(|| {
                if entry.has_icc { "未命名 ICC".to_string() } else { "未嵌入（按 sRGB）".to_string() }
            });
            rows.push(meta_row("色彩", icc));
            let (w, h) = m.oriented_dimensions();
            rows.push(meta_row("尺寸", format!("{w} × {h}  ·  {:.1} MP", m.megapixels())));
        } else {
            rows.push(text("选择一张照片以查看拍摄信息", 10.5, theme::FAINT).py(px(4.)).into_any_element());
        }
        section(section_header("拍摄", "CAPTURE"), div().flex().flex_col().children(rows), true)
    }

    pub(super) fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut blocks = if self.lightbox.is_some() {
            vec![self.render_film_section(cx)]
        } else {
            let mut blocks = self.render_frame_sections(cx);
            blocks.push(self.render_work_section(cx));
            blocks
        };
        blocks.push(self.render_capture_section());

        div()
            .w(px(INSPECTOR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(theme::SHELL))
            .border_l_1()
            .border_color(rgb(theme::LINE))
            .child(
                div()
                    .id("inspector-scroll")
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_y_scroll()
                    .px(px(20.))
                    .pt(px(16.))
                    .pb(px(12.))
                    .child(div().flex().flex_col().children(blocks)),
            )
            .child(self.render_inspector_footer(cx))
            .into_any_element()
    }

    fn render_export_status(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.export_state {
            ExportState::Running { done, total, label, started, cancel } => {
                let pct = if *total > 0 { (*done as f32 / *total as f32).clamp(0.0, 1.0) } else { 0.0 };
                let cancelling = self.export_state.is_cancelling();
                let mut head = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .w_full()
                    .child(
                        text(
                            if cancelling { "正在取消…".to_string() } else { format!("正在导出 {done} / {total}") },
                            10.5,
                            theme::ACCENT,
                        )
                        .font_weight(FontWeight::MEDIUM)
                        .flex_1(),
                    )
                    .child(text(format!("{:.1}s", started.elapsed().as_secs_f32()), 10.0, theme::MUTED));
                if cancel.is_some() && !cancelling {
                    head = head.child(link_button(
                        "export-cancel",
                        "取消",
                        theme::INK_SOFT,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_export(cx)),
                    ));
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(7.))
                    .child(head)
                    .child(
                        div()
                            .w_full()
                            .h(px(2.))
                            .rounded_full()
                            .bg(rgb(theme::LINE_STRONG))
                            .child(div().h_full().w(relative(pct)).rounded_full().bg(rgb(theme::ACCENT))),
                    )
                    .child(text(label.clone(), 9.5, theme::FAINT).truncate())
                    .into_any_element()
            }
            ExportState::Finished { ok, message, detail, reveal } => {
                let mut head = div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(6.)).h(px(6.)).flex_none().rounded_full().bg(rgb(if *ok {
                        theme::ACCENT
                    } else {
                        theme::DANGER
                    })))
                    .child(text(message.clone(), 10.5, theme::INK_SOFT).font_weight(FontWeight::MEDIUM).flex_1().truncate());
                if reveal.is_some() {
                    head = head.child(link_button(
                        "export-reveal",
                        "在访达中显示",
                        theme::ACCENT,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.reveal_last_export(cx)),
                    ));
                }
                let mut col = div().flex().flex_col().gap(px(4.)).child(head);
                if let Some(detail) = detail {
                    col = col.child(
                        text(detail.clone(), 9.5, if *ok { theme::FAINT } else { theme::DANGER })
                            .pl(px(14.))
                            .line_clamp(2),
                    );
                }
                col.into_any_element()
            }
            ExportState::Idle => {
                let note = if self.lightbox.is_some() { "JPEG 96 · 300 dpi · 统一转为 sRGB" } else { "JPEG 96 · 300 dpi · ICC 与 EXIF 原样保留" };
                text(note, 9.5, theme::FAINT).into_any_element()
            }
        }
    }

    fn render_inspector_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let fixed = matches!(self.export_target, ExportTarget::Fixed(_));
        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .px(px(20.))
            .py(px(12.))
            .flex()
            .flex_col()
            .gap(px(9.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(caps("输出", 8.0, theme::FAINT).flex_none())
                    .child(
                        text(display_path(&self.export_dir()), 9.5, theme::MUTED)
                            .text_ellipsis_start()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .min_w_0(),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(compact_button(
                        "export-follow",
                        "跟随项目",
                        "跟随项目导出",
                        !fixed,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.follow_project_export(cx);
                            this.focus_root(window, cx);
                        }),
                    ))
                    .child(compact_button(
                        "export-choose-dir",
                        if fixed { "固定目录…" } else { "选择目录…" },
                        "选择导出目录",
                        fixed,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.focus_root(window, cx);
                            this.choose_export_dir(cx);
                        }),
                    ))
                    .child(div().flex_1())
                    .child(link_button(
                        "export-open-dir",
                        "打开",
                        theme::MUTED,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.open_export_dir(cx)),
                    )),
            )
            .child(self.render_export_status(cx))
            .into_any_element()
    }
}

/// `YYYY:MM:DD HH:MM:SS` → `YYYY-MM-DD HH:MM`.
fn ui_date(raw: &str) -> Option<String> {
    if raw.len() < 16 || !raw.is_ascii() {
        return None;
    }
    Some(format!("{}-{}-{} {}", &raw[0..4], &raw[5..7], &raw[8..10], &raw[11..16]))
}
