//! Light table view: every open photo at one physical scale. The table is
//! drawn from thumbnails first, then again from the files.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use gpui_kit::*;
use platen_core::{
    compose_lightbox, develop, plan_lightbox, print_centered, render_lightbox, FilmFormat, LightboxPlan, PhotoMetadata, RgbImage,
    LIGHTBOX_ASPECT, LIGHTBOX_EXPORT_WIDTH,
};
use rayon::prelude::*;

use super::export::{SingleExport, QUALITY};
use super::{PlatenApp, ToastKind};
use crate::paths::file_name;
use crate::theme;
use crate::widgets::{canvas_note, render_image_from_rgb};

const LIGHTBOX_PREVIEW_WIDTH: u32 = 2400;

#[derive(Default)]
pub(super) struct LightboxState {
    /// The table on screen: its plan and its picture.
    pub(super) table: Option<(LightboxPlan, Arc<RenderImage>)>,
    pub(super) loading: bool,
    error: Option<String>,
}

struct TablePhoto {
    path: PathBuf,
    meta: PhotoMetadata,
    format: Option<FilmFormat>,
    thumb: Option<Arc<RgbImage>>,
}

fn plan(photos: &[TablePhoto]) -> Result<LightboxPlan, String> {
    let specs: Vec<_> = photos.iter().map(|p| (&p.meta, p.format)).collect();
    plan_lightbox(&specs, LIGHTBOX_ASPECT, LIGHTBOX_PREVIEW_WIDTH).map_err(|e| e.to_string())
}

/// First paint: whatever thumbnails exist, cropped round their centres.
fn draft(photos: &[TablePhoto]) -> Result<(LightboxPlan, RgbImage), String> {
    let plan = plan(photos)?;
    let prints: Vec<_> = photos.par_iter().zip(&plan.frames).map(|(p, f)| print_centered(p.thumb.as_ref()?, f).ok()).collect();
    let image = compose_lightbox(&plan, &prints).map_err(|e| e.to_string())?;
    Ok((plan, image))
}

/// Final paint. Reads only the files whose thumbnail is too small for the
/// gate or that need a crop placed; `None` once `current` turns false.
fn finish(photos: &[TablePhoto], plan: &LightboxPlan, current: impl Fn() -> bool + Sync) -> Option<Result<RgbImage, String>> {
    let prints: Vec<_> = photos
        .par_iter()
        .zip(&plan.frames)
        .map(|(p, f)| {
            if !current() {
                return None;
            }
            let (w, h) = p.meta.oriented_dimensions();
            match &p.thumb {
                Some(thumb) if !f.is_cropped() && thumb.long_edge() >= f.needed_long_edge(w as f32 / h as f32) => print_centered(thumb, f).ok(),
                _ => develop(&p.path, f).ok().map(|(print, _)| print),
            }
        })
        .collect();
    current().then(|| compose_lightbox(plan, &prints).map_err(|e| e.to_string()))
}

impl PlatenApp {
    pub(super) fn toggle_lightbox(&mut self, cx: &mut Context<Self>) {
        if self.lightbox.take().is_some() {
            self.bump_lightbox_seq();
        } else if !self.photos.is_empty() {
            self.lightbox = Some(LightboxState::default());
            self.request_lightbox(cx);
        }
        cx.notify();
    }

    /// Invalidate every in-flight table; returns the new sequence.
    fn bump_lightbox_seq(&mut self) -> u64 {
        self.lightbox_seq += 1;
        self.lightbox_latest.store(self.lightbox_seq, Ordering::SeqCst);
        self.lightbox_seq
    }

    /// Clear the table of an outgoing folder but stay in the light table view.
    pub(super) fn reset_lightbox(&mut self) {
        if self.lightbox.is_some() {
            self.bump_lightbox_seq();
            self.lightbox = Some(LightboxState { loading: true, ..Default::default() });
        }
    }

    /// Lay the table again. While a folder is still being read this waits for
    /// the scan to end, which calls it.
    pub(super) fn request_lightbox(&mut self, cx: &mut Context<Self>) {
        let Some(state) = &mut self.lightbox else { return };
        state.loading = true;
        state.error = None;
        if self.scanning {
            return;
        }
        let seq = self.bump_lightbox_seq();
        let latest = self.lightbox_latest.clone();
        let photos: Arc<Vec<TablePhoto>> = Arc::new(
            self.photos
                .iter()
                .map(|p| TablePhoto { path: p.path.clone(), meta: p.meta.clone(), format: p.format, thumb: p.thumb_rgb.clone() })
                .collect(),
        );
        cx.spawn(async move |this, cx| {
            let task_photos = photos.clone();
            let drafted = cx.background_spawn(async move { draft(&task_photos) }).await;
            let plan = drafted.as_ref().ok().map(|(plan, _)| plan.clone());
            let shown = this.update(cx, |app, cx| app.show_table(seq, drafted, false, cx)).unwrap_or(false);
            let Some(plan) = plan.filter(|_| shown) else { return };
            let finished = cx
                .background_spawn(async move {
                    let image = finish(&photos, &plan, || latest.load(Ordering::SeqCst) == seq)?;
                    Some(image.map(|image| (plan, image)))
                })
                .await;
            if let Some(finished) = finished {
                let _ = this.update(cx, |app, cx| app.show_table(seq, finished, true, cx));
            }
        })
        .detach();
    }

    /// Put a painted table on screen; false when it is no longer wanted.
    fn show_table(&mut self, seq: u64, table: Result<(LightboxPlan, RgbImage), String>, last: bool, cx: &mut Context<Self>) -> bool {
        let Some(state) = self.lightbox.as_mut().filter(|_| self.lightbox_seq == seq) else {
            return false;
        };
        match table {
            Ok((plan, image)) => {
                state.table = render_image_from_rgb(&image).map(|image| (plan, image));
                state.loading = !last;
            }
            Err(err) => {
                state.loading = false;
                state.error = Some(err);
            }
        }
        cx.notify();
        true
    }

    /// Put the selected photo on `format`, or back on the one of its shape.
    pub(super) fn set_film_format(&mut self, format: Option<FilmFormat>, cx: &mut Context<Self>) {
        if let Some(entry) = self.photos.get_mut(self.selected).filter(|e| e.format != format) {
            entry.format = format;
            self.request_lightbox(cx);
            cx.notify();
        }
    }

    pub(super) fn render_lightbox_table(&self, state: &LightboxState, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(err) = &state.error {
            return canvas_note("无法铺开灯箱", err, theme::INK_SOFT, theme::FAINT);
        }
        let Some((plan, image)) = &state.table else {
            return canvas_note("正在铺开灯箱", &format!("{} 张", self.photos.len()), theme::INK_SOFT, theme::FAINT);
        };
        let (avail_w, avail_h) = self.canvas_avail(window);
        let scale = (avail_w / plan.width as f32).min(avail_h / plan.height as f32);
        let (w, h) = (plan.width as f32 * scale, plan.height as f32 * scale);
        let frames = plan.frames.iter().zip(&self.photos).enumerate().map(|(idx, (frame, entry))| {
            let r = frame.rect;
            let selected = idx == self.selected;
            div()
                .id(("lightbox-frame", idx))
                .role(Role::Button)
                .aria_label(format!("灯箱 {}", entry.file_name))
                .absolute()
                .left(px(r.x as f32 * scale - 2.0))
                .top(px(r.y as f32 * scale - 2.0))
                .w(px(r.w as f32 * scale + 4.0))
                .h(px(r.h as f32 * scale + 4.0))
                .border_2()
                .border_color(if selected { rgb(theme::ACCENT) } else { rgba(0x00000000) })
                .cursor_pointer()
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.select_index(idx, window, cx)))
                .test_support()
                .into_any_element()
        });
        let frames: Vec<AnyElement> = frames.collect();
        div()
            .relative()
            .w(px(w))
            .h(px(h))
            .child(img(image.clone()).w(px(w)).h(px(h)).object_fit(ObjectFit::Fill))
            .children(frames)
            .into_any_element()
    }

    pub(super) fn start_export_lightbox(&mut self, cx: &mut Context<Self>) {
        if !self.can_start_export(cx) {
            return;
        }
        if self.scanning {
            return self.toast("仍在读取照片，请稍候…", ToastKind::Info, cx);
        }
        let photos: Vec<_> = self.photos.iter().map(|p| (p.path.clone(), p.format)).collect();
        let output = self.export_dir().join(format!("{}__lightbox.jpg", file_name(&self.folder)));
        self.run_single_export(format!("灯箱 {} 张", photos.len()), cx, move || {
            let report = render_lightbox(&photos, &output, LIGHTBOX_ASPECT, LIGHTBOX_EXPORT_WIDTH, QUALITY)?;
            Ok(SingleExport { width: report.width, height: report.height, bytes: report.output_bytes, path: output })
        });
    }
}
