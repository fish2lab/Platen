use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::base::box_shadow;
use gpui_kit::*;
use image::{Frame as ImageFrame, RgbaImage};
use platen_core::exif_meta::format_number;
use platen_core::{
    build_layout, display_image_from_bytes, list_photos, plan_jobs, render_file, render_preview,
    render_thumbnail, run_batch, BatchProgress, FrameOptions, FrameStyle, MatSurface,
    PhotoMetadata, PhotoSource, RgbImage, DISPLAY_BASE_LONG_EDGE, PREVIEW_SHEET_WIDTH,
};

use crate::theme;
use crate::{
    CycleStyle, ExitFocus, ExportAll, ExportCurrent, NextPhoto, OpenFolder, PrevPhoto, QuitApp,
    SetDarkroom,
    SetPaper, SetRag, ToggleCaption, ToggleFocus, ToggleHairline,
};

const TITLEBAR_H: f32 = 50.0;
const STATUS_H: f32 = 30.0;
const STRIP_W: f32 = 124.0;
const INSPECTOR_W: f32 = 302.0;
const CANVAS_PAD: f32 = 44.0;
const QUALITY: u8 = 96;
const BASE_CACHE_CAP: usize = 3;
/// Concurrent filmstrip decodes. Each reads a whole JPEG (≈60 MB for 100 MP),
/// so a fixed pool keeps a 300-photo folder from fanning out across every
/// executor thread at once.
const THUMB_WORKERS: usize = 4;
/// Export subfolder used when no `--out` directory is given.
pub const EXPORT_SUBDIR: &str = "Platen Exports";

/// Where exports go.
#[derive(Clone, Debug)]
pub enum ExportTarget {
    /// `--out <dir>`: one fixed directory for every folder.
    Fixed(PathBuf),
    /// `<current folder>/Platen Exports`, following ⌘O.
    BesideFolder,
}

struct PhotoEntry {
    path: PathBuf,
    file_name: String,
    meta: PhotoMetadata,
    icc_desc: Option<String>,
    has_icc: bool,
    thumb: Option<Arc<RenderImage>>,
}

#[derive(Clone, PartialEq, Eq)]
struct PreviewKey {
    path: PathBuf,
    surface: MatSurface,
    style: FrameStyle,
    hairline: bool,
    caption: bool,
    plate: u32,
}

struct PreviewImage {
    image: Arc<RenderImage>,
    width: u32,
    height: u32,
    key: PreviewKey,
}

enum ExportState {
    Idle,
    Running {
        done: usize,
        total: usize,
        label: String,
        started: Instant,
    },
    Finished {
        ok: bool,
        message: String,
    },
}

pub struct PlatenApp {
    folder: PathBuf,
    export_target: ExportTarget,
    photos: Vec<PhotoEntry>,
    selected: usize,
    surface: MatSurface,
    style: FrameStyle,
    hairline: bool,
    caption: bool,
    focus_mode: bool,
    focus_handle: FocusHandle,
    strip_scroll: ScrollHandle,
    preview: Option<PreviewImage>,
    preview_seq: u64,
    /// Mirror of `preview_seq` readable from background tasks, so queued
    /// decodes for a superseded request bail out before reading the file.
    preview_latest: Arc<AtomicU64>,
    preview_loading: bool,
    preview_error: Option<String>,
    folder_seq: u64,
    base_cache: VecDeque<(PathBuf, Arc<RgbImage>)>,
    export_state: ExportState,
    export_seq: u64,
    /// True while any export worker (including one from a previous folder) is
    /// still running; prevents overlapping batches from doubling peak memory.
    export_inflight: Arc<AtomicBool>,
    notice: Option<String>,
    folder_error: Option<String>,
}

impl PlatenApp {
    pub fn new(
        folder: PathBuf,
        export_target: ExportTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let mut this = Self {
            folder: folder.clone(),
            export_target,
            photos: Vec::new(),
            selected: 0,
            surface: MatSurface::ArchivalPaper,
            style: FrameStyle::Colophon,
            hairline: true,
            caption: true,
            focus_mode: false,
            focus_handle,
            strip_scroll: ScrollHandle::new(),
            preview: None,
            preview_seq: 0,
            preview_latest: Arc::new(AtomicU64::new(0)),
            preview_loading: false,
            preview_error: None,
            folder_seq: 0,
            base_cache: VecDeque::new(),
            export_state: ExportState::Idle,
            export_seq: 0,
            export_inflight: Arc::new(AtomicBool::new(false)),
            notice: None,
            folder_error: None,
        };
        this.load_folder(folder, cx);
        this.focus_handle.focus(window, cx);
        this
    }

    fn export_dir(&self) -> PathBuf {
        match &self.export_target {
            ExportTarget::Fixed(dir) => dir.clone(),
            ExportTarget::BesideFolder => self.folder.join(EXPORT_SUBDIR),
        }
    }

    /// Invalidate every in-flight preview request; returns the new sequence.
    fn bump_preview_seq(&mut self) -> u64 {
        self.preview_seq += 1;
        self.preview_latest.store(self.preview_seq, Ordering::SeqCst);
        self.preview_seq
    }

    fn frame_options(&self, idx: usize) -> FrameOptions {
        FrameOptions {
            surface: self.surface,
            style: self.style,
            hairline: self.hairline,
            caption: self.caption,
            plate: (idx + 1) as u32,
        }
        .sanitized()
    }

    fn load_folder(&mut self, folder: PathBuf, cx: &mut Context<Self>) {
        self.folder_seq += 1;
        self.bump_preview_seq();
        self.export_seq += 1;
        self.folder = folder.clone();
        self.photos.clear();
        self.selected = 0;
        self.preview = None;
        self.preview_loading = false;
        self.preview_error = None;
        self.base_cache.clear();
        self.strip_scroll = ScrollHandle::new();
        self.folder_error = None;
        self.notice = None;
        self.export_state = ExportState::Idle;

        match list_photos(&folder) {
            Ok(paths) => {
                for path in paths {
                    if let Ok(src) = PhotoSource::from_path(&path) {
                        let file_name = path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("photo.jpg")
                            .to_string();
                        let icc_desc = src
                            .icc
                            .as_ref()
                            .map(|i| i.description().to_string())
                            .filter(|s| !s.trim().is_empty());
                        self.photos.push(PhotoEntry {
                            path,
                            file_name,
                            meta: src.metadata,
                            icc_desc,
                            has_icc: src.icc.is_some(),
                            thumb: None,
                        });
                    }
                }
                if self.photos.is_empty() {
                    self.folder_error =
                        Some(format!("{} 里没有可读取的 JPEG 照片", folder.display()));
                } else {
                    self.spawn_thumbnails(cx);
                    self.request_preview(cx);
                }
            }
            Err(err) => {
                self.folder_error = Some(format!("无法读取文件夹：{err}"));
            }
        }
        cx.notify();
    }

    fn spawn_thumbnails(&self, cx: &mut Context<Self>) {
        let folder_seq = self.folder_seq;
        let paths: Arc<Vec<PathBuf>> = Arc::new(self.photos.iter().map(|e| e.path.clone()).collect());
        let next = Arc::new(AtomicUsize::new(0));
        for _ in 0..THUMB_WORKERS.min(paths.len()) {
            let (paths, next) = (paths.clone(), next.clone());
            cx.spawn(async move |this, cx| loop {
                let idx = next.fetch_add(1, Ordering::Relaxed);
                let Some(path) = paths.get(idx).cloned() else { break };
                let current = this.update(cx, |app, _| app.folder_seq == folder_seq).unwrap_or(false);
                if !current {
                    break;
                }
                let task_path = path.clone();
                let thumb = cx
                    .background_spawn(async move {
                        let bytes = std::fs::read(&task_path).map_err(|e| e.to_string())?;
                        let source = PhotoSource::from_bytes(&task_path, &bytes).map_err(|e| e.to_string())?;
                        render_thumbnail(&bytes, source.icc.as_ref(), source.metadata.orientation).map_err(|e| e.to_string())
                    })
                    .await;
                let Some(image) = thumb.ok().as_ref().and_then(render_image_from_rgb) else { continue };
                let _ = this.update(cx, |app, cx| {
                    if app.folder_seq != folder_seq {
                        return;
                    }
                    if let Some(entry) = app.photos.get_mut(idx).filter(|e| e.path == path) {
                        entry.thumb = Some(image);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    fn cache_base(&mut self, path: PathBuf, base: Arc<RgbImage>) {
        if let Some(pos) = self.base_cache.iter().position(|(p, _)| p == &path) {
            self.base_cache.remove(pos);
        }
        self.base_cache.push_back((path, base));
        while self.base_cache.len() > BASE_CACHE_CAP {
            self.base_cache.pop_front();
        }
    }

    fn request_preview(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            self.preview = None;
            return;
        };
        let path = entry.path.clone();
        let meta = entry.meta.clone();
        let key = PreviewKey {
            path: path.clone(),
            surface: self.surface,
            style: self.style,
            hairline: self.hairline,
            caption: self.caption,
            plate: (self.selected + 1) as u32,
        };
        if self.preview.as_ref().is_some_and(|p| p.key == key) {
            // The displayed preview already matches: invalidate any in-flight
            // request so a stale sheet cannot overwrite it when it resolves.
            self.bump_preview_seq();
            self.preview_loading = false;
            return;
        }
        let seq = self.bump_preview_seq();
        let latest = self.preview_latest.clone();
        let folder_seq = self.folder_seq;
        self.preview_loading = true;
        self.preview_error = None;
        let opts = self.frame_options(self.selected);
        let cached = self
            .base_cache
            .iter()
            .find(|(p, _)| p == &path)
            .map(|(_, b)| b.clone());
        let key_for_task = key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    if latest.load(Ordering::SeqCst) != seq {
                        return Err("superseded".to_string());
                    }
                    let (base, fresh) = match cached {
                        Some(base) => (base, false),
                        None => {
                            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                            let source =
                                PhotoSource::from_bytes(&path, &bytes).map_err(|e| e.to_string())?;
                            let base = display_image_from_bytes(
                                &bytes,
                                source.icc.as_ref(),
                                source.metadata.orientation,
                                DISPLAY_BASE_LONG_EDGE,
                            )
                            .map_err(|e| e.to_string())?;
                            (Arc::new(base), true)
                        }
                    };
                    let sheet = render_preview(&base, &meta, &opts, PREVIEW_SHEET_WIDTH)
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>((sheet, if fresh { Some(base) } else { None }, key_for_task))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.folder_seq != folder_seq {
                    return;
                }
                match result {
                    Ok((sheet, fresh_base, key)) => {
                        if let Some(base) = fresh_base {
                            app.cache_base(key.path.clone(), base);
                        }
                        if app.preview_seq != seq {
                            return;
                        }
                        app.preview_loading = false;
                        if let Some(image) = render_image_from_rgb(&sheet) {
                            app.preview = Some(PreviewImage {
                                image,
                                width: sheet.width,
                                height: sheet.height,
                                key,
                            });
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        if app.preview_seq != seq {
                            return;
                        }
                        app.preview_loading = false;
                        app.preview_error = Some(format!("预览生成失败：{err}"));
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn select_index(&mut self, idx: usize, cx: &mut Context<Self>) {
        let Some(last) = self.photos.len().checked_sub(1) else {
            return;
        };
        let idx = idx.min(last);
        if idx == self.selected {
            return;
        }
        self.selected = idx;
        self.preview_loading = true;
        self.preview_error = None;
        self.strip_scroll.scroll_to_item(idx);
        self.request_preview(cx);
        cx.notify();
    }

    fn prev(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.photos.len().checked_sub(1) else {
            return;
        };
        let idx = if self.selected == 0 { last } else { self.selected - 1 };
        self.select_index(idx, cx);
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let len = self.photos.len();
        if len == 0 {
            return;
        }
        let idx = (self.selected + 1) % len;
        self.select_index(idx, cx);
    }

    fn set_surface(&mut self, surface: MatSurface, cx: &mut Context<Self>) {
        if self.surface == surface {
            return;
        }
        self.surface = surface;
        self.request_preview(cx);
        cx.notify();
    }

    fn set_style(&mut self, style: FrameStyle, cx: &mut Context<Self>) {
        if self.style == style {
            return;
        }
        self.style = style;
        self.request_preview(cx);
        cx.notify();
    }

    fn cycle_style(&mut self, cx: &mut Context<Self>) {
        let all = FrameStyle::ALL;
        let current = all.iter().position(|s| *s == self.style).unwrap_or(0);
        self.set_style(all[(current + 1) % all.len()], cx);
    }

    fn toggle_hairline(&mut self, cx: &mut Context<Self>) {
        self.hairline = !self.hairline;
        self.request_preview(cx);
        cx.notify();
    }

    fn toggle_caption(&mut self, cx: &mut Context<Self>) {
        self.caption = !self.caption;
        self.request_preview(cx);
        cx.notify();
    }

    fn toggle_focus(&mut self, cx: &mut Context<Self>) {
        self.focus_mode = !self.focus_mode;
        cx.notify();
    }

    fn exit_focus(&mut self, cx: &mut Context<Self>) {
        if self.focus_mode {
            self.focus_mode = false;
            cx.notify();
        }
    }

    /// One export spec per filmstrip photo, plate = position (input order of `plan_jobs`).
    fn export_specs(&self) -> Vec<(PathBuf, FrameOptions)> {
        self.photos.iter().enumerate().map(|(idx, entry)| (entry.path.clone(), self.frame_options(idx))).collect()
    }

    fn start_export_current(&mut self, cx: &mut Context<Self>) {
        if self.export_inflight.load(Ordering::SeqCst) {
            if !matches!(self.export_state, ExportState::Running { .. }) {
                self.notice = Some("上一个导出仍在收尾，请稍候…".into());
                cx.notify();
            }
            return;
        }
        if self.photos.is_empty() || matches!(self.export_state, ExportState::Running { .. }) {
            return;
        }
        let idx = self.selected;
        let file_label = self.photos[idx].file_name.clone();
        let out_dir = self.export_dir();
        // Name it exactly as "导出全部" would, so `A.jpg` + `A.jpeg` exported
        // one by one get distinct files instead of overwriting each other.
        let Some(job) = plan_jobs(&self.export_specs(), &out_dir).into_iter().nth(idx) else {
            return;
        };
        let (input, out_path, opts) = (job.input, job.output, job.options);
        self.export_seq += 1;
        let seq = self.export_seq;
        self.export_state = ExportState::Running {
            done: 0,
            total: 1,
            label: file_label,
            started: Instant::now(),
        };
        self.export_inflight.store(true, Ordering::SeqCst);
        let inflight = self.export_inflight.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
                    let t0 = Instant::now();
                    let report =
                        render_file(&input, &out_path, &opts, QUALITY).map_err(|e| e.to_string())?;
                    Ok::<_, String>((report, out_path, t0.elapsed().as_millis() as u64))
                })
                .await;
            inflight.store(false, Ordering::SeqCst);
            let _ = this.update(cx, |app, cx| {
                if app.export_seq != seq {
                    return;
                }
                match result {
                    Ok((report, out_path, wall_ms)) => {
                        let name = out_path
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("export.jpg")
                            .to_string();
                        app.export_state = ExportState::Finished {
                            ok: true,
                            message: format!(
                                "{name} · {} × {} · {:.2}s",
                                report.output_width,
                                report.output_height,
                                wall_ms as f64 / 1000.0
                            ),
                        };
                        app.notice = Some(format!("已导出到 {}", out_path.display()));
                    }
                    Err(err) => {
                        app.export_state = ExportState::Finished {
                            ok: false,
                            message: format!("导出失败：{err}"),
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_export_all(&mut self, cx: &mut Context<Self>) {
        if self.export_inflight.load(Ordering::SeqCst) {
            if !matches!(self.export_state, ExportState::Running { .. }) {
                self.notice = Some("上一个导出仍在收尾，请稍候…".into());
                cx.notify();
            }
            return;
        }
        if self.photos.is_empty() || matches!(self.export_state, ExportState::Running { .. }) {
            return;
        }
        let out_dir = self.export_dir();
        // Same collision rules as the CLI: `A.jpg` + `A.jpeg` would otherwise
        // map to one output file and two workers would write it concurrently.
        let jobs = plan_jobs(&self.export_specs(), &out_dir);
        let total = jobs.len();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .clamp(2, 6);
        self.export_seq += 1;
        let seq = self.export_seq;
        self.export_state = ExportState::Running {
            done: 0,
            total,
            label: format!("共 {total} 张"),
            started: Instant::now(),
        };
        self.export_inflight.store(true, Ordering::SeqCst);
        let inflight = self.export_inflight.clone();
        cx.notify();

        let slot: Arc<Mutex<Option<BatchProgress>>> = Arc::new(Mutex::new(None));
        let slot_cb = slot.clone();
        let out_dir_task = out_dir.clone();
        let batch = cx.background_spawn(async move {
            std::fs::create_dir_all(&out_dir_task).map_err(|e| e.to_string())?;
            run_batch(jobs, QUALITY, threads, Some(move |p: BatchProgress| {
                if let Ok(mut guard) = slot_cb.lock() {
                    *guard = Some(p);
                }
            }))
            .map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let result = batch.await;
            inflight.store(false, Ordering::SeqCst);
            let _ = this.update(cx, |app, cx| {
                if app.export_seq != seq {
                    return;
                }
                match result {
                    Ok(summary) => {
                        app.export_state = ExportState::Finished {
                            ok: summary.failed == 0,
                            message: format!(
                                "已导出 {} / {} 张 · {:.2}s · 峰值 {:.0} MB",
                                summary.succeeded,
                                summary.total,
                                summary.wall_ms / 1000.0,
                                summary.peak_rss_mb
                            ),
                        };
                        if summary.failed > 0 {
                            let first = summary
                                .errors
                                .first()
                                .map(|e| e.error.clone())
                                .unwrap_or_default();
                            app.notice = Some(format!("{} 张失败：{}", summary.failed, first));
                        } else {
                            app.notice = Some(format!("已导出到 {}", app.export_dir().display()));
                        }
                    }
                    Err(err) => {
                        app.export_state = ExportState::Finished {
                            ok: false,
                            message: format!("批量导出失败：{err}"),
                        };
                    }
                }
                cx.notify();
            });
        })
        .detach();

        // Foreground progress drainer: keeps the UI updated while the rayon
        // pool renders full-resolution sheets on background threads.
        cx.spawn(async move |this, cx| {
            loop {
                let latest = slot.lock().ok().and_then(|mut guard| guard.take());
                if let Some(p) = latest {
                    let _ = this.update(cx, |app, cx| {
                        if app.export_seq == seq {
                            if let ExportState::Running {
                                done, total, label, ..
                            } = &mut app.export_state
                            {
                                *done = p.done;
                                *total = p.total;
                                *label = p.label.clone();
                            }
                            cx.notify();
                        }
                    });
                }
                let still_running = this
                    .update(cx, |app, _| {
                        app.export_seq == seq
                            && matches!(app.export_state, ExportState::Running { .. })
                    })
                    .unwrap_or(false);
                if !still_running {
                    break;
                }
                cx.background_spawn(async move {
                    std::thread::sleep(Duration::from_millis(90));
                })
                .await;
            }
        })
        .detach();
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择照片文件夹".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            let _ = this.update(cx, |app, cx| match result {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(dir) = paths.pop() {
                        app.load_folder(dir, cx);
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    app.folder_error = Some(format!("无法打开选择器：{err}"));
                    cx.notify();
                }
                Err(_) => {}
            });
        })
        .detach();
    }

    // ---------- rendering ----------

    fn render_titlebar(&self, cx: &mut Context<Self>) -> AnyElement {
        let has_photos = !self.photos.is_empty();
        let exporting = matches!(self.export_state, ExportState::Running { .. });
        let entry = self.photos.get(self.selected);
        let title = entry
            .map(|e| e.file_name.clone())
            .unwrap_or_else(|| "未选择照片".to_string());
        let detail = entry
            .map(|e| {
                let (w, h) = e.meta.oriented_dimensions();
                format!(
                    "{w} × {h}  ·  {}  ·  {:.1} MP",
                    e.meta.aspect_label(),
                    e.meta.megapixels()
                )
            })
            .unwrap_or_default();

        let mut center: Vec<AnyElement> = Vec::new();
        center.push(
            text(title, 12.5, theme::INK)
                .font_weight(FontWeight::MEDIUM)
                .into_any_element(),
        );
        if !detail.is_empty() {
            center.push(
                div()
                    .w(px(1.))
                    .h(px(12.))
                    .bg(rgb(theme::LINE_STRONG))
                    .into_any_element(),
            );
            center.push(text(detail, 10.5, theme::MUTED).into_any_element());
        }

        let actions = vec![
            screen_button(
                "open-folder",
                "打开文件夹",
                Some("⌘O"),
                ButtonKind::Ghost,
                true,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.open_folder(cx)),
            ),
            screen_button(
                "export-all",
                "导出全部",
                Some("⇧⌘E"),
                ButtonKind::Outline,
                has_photos && !exporting,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.start_export_all(cx)),
            ),
            screen_button(
                "export-current",
                "导出当前",
                Some("⌘E"),
                ButtonKind::Primary,
                has_photos && !exporting,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.start_export_current(cx)),
            ),
        ];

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
                    .items_center()
                    .pl(px(84.))
                    .gap(px(10.))
                    .on_mouse_down(MouseButton::Left, drag_window)
                    .child(serif("Platen", 17.5, theme::INK))
                    .child(div().w(px(1.)).h(px(12.)).bg(rgb(theme::LINE_STRONG)))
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
                    .items_center()
                    .gap(px(8.))
                    .pr(px(16.))
                    .children(actions),
            )
            .into_any_element()
    }

    fn render_filmstrip(&self, cx: &mut Context<Self>) -> AnyElement {
        let len = self.photos.len();
        let mut items: Vec<AnyElement> = Vec::with_capacity(len);
        for (idx, entry) in self.photos.iter().enumerate() {
            let selected = idx == self.selected;
            let thumb: AnyElement = match &entry.thumb {
                Some(image) => img(image.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element(),
                None => div().size_full().into_any_element(),
            };
            let tile = div()
                .w_full()
                .h(px(66.))
                .rounded(px(3.))
                .overflow_hidden()
                .bg(rgb(theme::TILE))
                .border_1()
                .border_color(if selected {
                    rgb(theme::ACCENT)
                } else {
                    rgb(theme::LINE)
                })
                .flex()
                .items_center()
                .justify_center()
                .child(div().size_full().p(px(2.)).child(thumb));
            let caption_row = div()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .px(px(1.))
                .child(
                    text(format!("{:02}", idx + 1), 9.5, if selected {
                        theme::ACCENT
                    } else {
                        theme::FAINT
                    })
                    .font_weight(FontWeight::MEDIUM),
                )
                .child(text(entry.meta.aspect_label(), 9.0, if selected {
                    theme::MUTED
                } else {
                    theme::FAINT
                }));
            items.push(
                div()
                    .id(("photo", idx))
                    .role(Role::Button)
                    .aria_label(format!("选择 {}", entry.file_name))
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .opacity(if selected { 1.0 } else { 0.82 })
                    .cursor_pointer()
                    .hover(|s| s.opacity(1.0))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        this.select_index(idx, cx)
                    }))
                    .child(tile)
                    .child(caption_row)
                    .test_support()
                    .into_any_element(),
            );
        }
        let mut scroll_children: Vec<AnyElement> = Vec::new();
        if items.is_empty() {
            scroll_children.push(
                div()
                    .px(px(2.))
                    .child(text("暂无底片", 10.5, theme::FAINT))
                    .into_any_element(),
            );
        } else {
            scroll_children.extend(items);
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
                    .child(
                        text(format!("{len:02}"), 9.5, theme::FAINT)
                            .font_weight(FontWeight::MEDIUM),
                    ),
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
                    .children(scroll_children),
            )
            .into_any_element()
    }

    fn render_canvas(&self, window: &Window, _cx: &mut Context<Self>) -> AnyElement {
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        let side = if self.focus_mode {
            0.0
        } else {
            STRIP_W + INSPECTOR_W
        };
        let avail_w = (vw - side - CANVAS_PAD * 2.0).max(120.0);
        let avail_h = (vh - TITLEBAR_H - STATUS_H - CANVAS_PAD * 2.0).max(120.0);

        let body: AnyElement = if let Some(pv) = &self.preview {
            let iw = pv.width as f32;
            let ih = pv.height as f32;
            let scale = (avail_w / iw).min(avail_h / ih).max(0.01);
            let dw = (iw * scale).floor().max(1.0);
            let dh = (ih * scale).floor().max(1.0);
            let stale = self
                .photos
                .get(self.selected)
                .map(|e| e.path != pv.key.path)
                .unwrap_or(true);
            div()
                .w(px(dw))
                .h(px(dh))
                .shadow(vec![
                    box_shadow(px(0.), px(2.), px(6.), px(0.), hsla(0., 0., 0., 0.45)),
                    box_shadow(px(0.), px(22.), px(56.), px(-6.), hsla(0., 0., 0., 0.55)),
                ])
                .opacity(if stale { 0.32 } else { 1.0 })
                .child(
                    img(pv.image.clone())
                        .w(px(dw))
                        .h(px(dh))
                        .object_fit(ObjectFit::Fill),
                )
                .into_any_element()
        } else if let Some(err) = &self.folder_error {
            canvas_note("尚未装入底片", err)
        } else if self.photos.is_empty() {
            canvas_note(
                "此文件夹没有照片",
                "把 JPEG 放进文件夹，或按 ⌘O 选择另一个文件夹",
            )
        } else {
            let name = self
                .photos
                .get(self.selected)
                .map(|e| e.file_name.clone())
                .unwrap_or_default();
            canvas_note("正在显影", &name)
        };

        div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .h_full()
            .bg(rgb(theme::CANVAS))
            .flex()
            .items_center()
            .justify_center()
            .child(body)
            .into_any_element()
    }

    fn surface_row(&self, surface: MatSurface, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.surface == surface;
        let pal = surface.palette();
        let swatch_bg = rgb(theme::hex(pal.background));
        let swatch_border = rgb(theme::hex(pal.hairline));
        let swatch_ink = rgb(theme::hex(pal.ink));
        div()
            .id(format!("surface-{}", surface.slug()))
            .role(Role::Button)
            .aria_label(format!("底纸 {}", surface.label()))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .h(px(46.))
            .px(px(9.))
            .rounded(px(5.))
            .bg(if selected {
                rgb(theme::RAISED)
            } else {
                rgba(0x00000000)
            })
            .border_1()
            .border_color(if selected {
                rgb(theme::LINE_STRONG)
            } else {
                rgba(0x00000000)
            })
            .cursor_pointer()
            .hover(move |s| {
                if selected {
                    s
                } else {
                    s.bg(rgb(theme::ROW_HOVER))
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.set_surface(surface, cx)
            }))
            .child(
                div()
                    .w(px(22.))
                    .h(px(22.))
                    .flex_none()
                    .rounded(px(3.))
                    .bg(swatch_bg)
                    .border_1()
                    .border_color(swatch_border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .font_family(theme::SERIF_FONT)
                            .text_size(px(11.))
                            .text_color(swatch_ink)
                            .child("A"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        text(surface.label(), 12.0, if selected {
                            theme::INK
                        } else {
                            theme::INK_SOFT
                        })
                        .font_weight(if selected {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        }),
                    )
                    .child(caps(surface.english_label(), 8.0, theme::FAINT)),
            )
            .child(
                div()
                    .w(px(5.))
                    .h(px(5.))
                    .flex_none()
                    .rounded_full()
                    .bg(if selected {
                        rgb(theme::ACCENT)
                    } else {
                        rgba(0x00000000)
                    }),
            )
            .test_support()
            .into_any_element()
    }

    fn style_row(&self, style: FrameStyle, cx: &mut Context<Self>) -> AnyElement {
        let selected = self.style == style;
        div()
            .id(format!("style-{}", style.slug()))
            .role(Role::Button)
            .aria_label(format!("版式 {}", style.label()))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .h(px(40.))
            .px(px(9.))
            .rounded(px(5.))
            .bg(if selected {
                rgb(theme::RAISED)
            } else {
                rgba(0x00000000)
            })
            .border_1()
            .border_color(if selected {
                rgb(theme::LINE_STRONG)
            } else {
                rgba(0x00000000)
            })
            .cursor_pointer()
            .hover(move |s| {
                if selected {
                    s
                } else {
                    s.bg(rgb(theme::ROW_HOVER))
                }
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                this.set_style(style, cx)
            }))
            .child(
                div()
                    .w(px(13.))
                    .h(px(13.))
                    .flex_none()
                    .rounded_full()
                    .border_1()
                    .border_color(if selected {
                        rgb(theme::ACCENT)
                    } else {
                        rgb(theme::LINE_STRONG)
                    })
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(5.))
                            .h(px(5.))
                            .rounded_full()
                            .bg(if selected {
                                rgb(theme::ACCENT)
                            } else {
                                rgba(0x00000000)
                            }),
                    ),
            )
            .child(
                text(style.label(), 12.0, if selected {
                    theme::INK
                } else {
                    theme::INK_SOFT
                })
                .flex_1(),
            )
            .child(caps(style.english_label(), 8.0, if selected {
                theme::MUTED
            } else {
                theme::FAINT
            }))
            .test_support()
            .into_any_element()
    }

    fn toggle_row(
        &self,
        id: &'static str,
        title: &'static str,
        aria: &'static str,
        value: bool,
        on_toggle: impl Fn(&mut Self, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut track = div()
            .w(px(30.))
            .h(px(16.))
            .flex_none()
            .rounded_full()
            .bg(if value {
                rgb(theme::ACCENT)
            } else {
                rgb(theme::SWITCH_OFF)
            })
            .flex()
            .flex_row()
            .items_center()
            .px(px(2.));
        track = if value {
            track.justify_end()
        } else {
            track.justify_start()
        };
        track = track.child(
            div()
                .w(px(12.))
                .h(px(12.))
                .rounded_full()
                .bg(if value {
                    rgb(theme::PAPER_INK)
                } else {
                    rgb(theme::MUTED)
                }),
        );
        div()
            .id(id)
            .role(Role::Button)
            .aria_label(aria)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .h(px(36.))
            .px(px(9.))
            .rounded(px(5.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(theme::ROW_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| on_toggle(this, cx)))
            .child(text(title, 12.0, theme::INK_SOFT))
            .child(track)
            .test_support()
            .into_any_element()
    }

    fn render_inspector(&self, cx: &mut Context<Self>) -> AnyElement {
        let mut blocks: Vec<AnyElement> = Vec::new();

        // Mat surface.
        let surface_rows: Vec<AnyElement> = MatSurface::ALL
            .iter()
            .map(|s| self.surface_row(*s, cx))
            .collect();
        blocks.push(
            div()
                .flex()
                .flex_col()
                .pb(px(16.))
                .mb(px(16.))
                .border_b_1()
                .border_color(rgb(theme::LINE_SOFT))
                .child(section_header("底纸", "SURFACE"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .children(surface_rows),
                )
                .into_any_element(),
        );

        // Layout family.
        let style_rows: Vec<AnyElement> = FrameStyle::ALL
            .iter()
            .map(|s| self.style_row(*s, cx))
            .collect();
        blocks.push(
            div()
                .flex()
                .flex_col()
                .pb(px(16.))
                .mb(px(16.))
                .border_b_1()
                .border_color(rgb(theme::LINE_SOFT))
                .child(section_header("版式", "LAYOUT"))
                .child(div().flex().flex_col().gap(px(4.)).children(style_rows))
                .into_any_element(),
        );

        // Frame details.
        blocks.push(
            div()
                .flex()
                .flex_col()
                .pb(px(14.))
                .mb(px(16.))
                .border_b_1()
                .border_color(rgb(theme::LINE_SOFT))
                .child(section_header("细节", "DETAILS"))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(self.toggle_row(
                            "toggle-hairline",
                            "细线",
                            "切换细线",
                            self.hairline,
                            |this, cx| this.toggle_hairline(cx),
                            cx,
                        ))
                        .child(self.toggle_row(
                            "toggle-caption",
                            "题注",
                            "切换题注",
                            self.caption,
                            |this, cx| this.toggle_caption(cx),
                            cx,
                        )),
                )
                .into_any_element(),
        );

        // Capture metadata.
        let mut meta_rows: Vec<AnyElement> = Vec::new();
        if let Some(entry) = self.photos.get(self.selected) {
            let m = &entry.meta;
            if let Some(camera) = m.camera_line() {
                meta_rows.push(meta_row("机身", camera));
            }
            if let Some(lens) = m.lens_line() {
                meta_rows.push(meta_row("镜头", lens));
            }
            let mut expo: Vec<String> = Vec::new();
            if let Some(f) = m.f_number {
                expo.push(format!("f/{}", format_number(f)));
            }
            if let Some(t) = m.exposure_time.as_deref() {
                let t = t.trim();
                if !t.is_empty() {
                    expo.push(format!("{t} s"));
                }
            }
            if let Some(iso) = m.iso {
                expo.push(format!("ISO {iso}"));
            }
            if !expo.is_empty() {
                meta_rows.push(meta_row("曝光", expo.join(" · ")));
            }
            if let Some(film) = m.film_simulation.as_deref() {
                meta_rows.push(meta_row("胶片", film.to_uppercase()));
            }
            if let Some(raw) = m.date_time_original.as_deref()
                && let Some(date) = ui_date(raw) {
                    meta_rows.push(meta_row("日期", date));
                }
            let icc = entry.icc_desc.clone().unwrap_or_else(|| {
                if entry.has_icc {
                    "未命名 ICC".to_string()
                } else {
                    "未嵌入（按 sRGB）".to_string()
                }
            });
            meta_rows.push(meta_row("色彩", icc));
            let (mw, mh) = m.oriented_dimensions();
            meta_rows.push(meta_row(
                "尺寸",
                format!(
                    "{} × {}  ·  {:.1} MP",
                    mw, mh, m.megapixels()
                ),
            ));
        } else {
            meta_rows.push(
                div()
                    .py(px(4.))
                    .child(text("选择一张照片以查看拍摄信息", 10.5, theme::FAINT))
                    .into_any_element(),
            );
        }
        blocks.push(
            div()
                .flex()
                .flex_col()
                .child(section_header("拍摄", "CAPTURE"))
                .child(div().flex().flex_col().children(meta_rows))
                .into_any_element(),
        );

        let inspector_children: Vec<AnyElement> = vec![
            div()
                .id("inspector-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .px(px(22.))
                .pt(px(16.))
                .pb(px(8.))
                .child(div().flex().flex_col().children(blocks))
                .into_any_element(),
            self.render_inspector_footer(),
        ];

        div()
            .w(px(INSPECTOR_W))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(rgb(theme::SHELL))
            .border_l_1()
            .border_color(rgb(theme::LINE))
            .children(inspector_children)
            .into_any_element()
    }

    fn render_inspector_footer(&self) -> AnyElement {
        let mut status: Vec<AnyElement> = Vec::new();
        match &self.export_state {
            ExportState::Running {
                done,
                total,
                label,
                started,
            } => {
                let pct = if *total > 0 {
                    (*done as f32 / *total as f32).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                status.push(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .child(
                            text(format!("正在导出 {done} / {total}"), 10.5, theme::ACCENT)
                                .font_weight(FontWeight::MEDIUM),
                        )
                        .child(text(
                            format!("{:.1}s", started.elapsed().as_secs_f32()),
                            10.0,
                            theme::MUTED,
                        ))
                        .into_any_element(),
                );
                status.push(
                    div()
                        .w_full()
                        .h(px(2.))
                        .mt(px(8.))
                        .rounded_full()
                        .bg(rgb(theme::LINE_STRONG))
                        .child(
                            div()
                                .h_full()
                                .w(px(256.0 * pct))
                                .rounded_full()
                                .bg(rgb(theme::ACCENT)),
                        )
                        .into_any_element(),
                );
                status.push(
                    div()
                        .mt(px(7.))
                        .child(text(label.clone(), 9.5, theme::FAINT))
                        .into_any_element(),
                );
            }
            ExportState::Finished { ok, message } => {
                status.push(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .gap(px(8.))
                        .child(
                            div()
                                .w(px(5.))
                                .h(px(5.))
                                .mt(px(4.))
                                .flex_none()
                                .rounded_full()
                                .bg(rgb(if *ok { theme::ACCENT } else { theme::DANGER })),
                        )
                        .child(text(message.clone(), 10.0, theme::INK_SOFT).flex_1().min_w_0())
                        .into_any_element(),
                );
            }
            ExportState::Idle => {
                if let Some(err) = &self.preview_error {
                    status.push(text(err.clone(), 10.0, theme::DANGER).into_any_element());
                } else if let Some(note) = &self.notice {
                    status.push(text(note.clone(), 10.0, theme::MUTED).into_any_element());
                } else {
                    status.push(
                        text("JPEG 96 · 300 dpi · ICC 与 EXIF 原样保留", 10.0, theme::FAINT)
                            .into_any_element(),
                    );
                }
            }
        }

        div()
            .flex_none()
            .w_full()
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .px(px(22.))
            .py(px(14.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(caps("输出", 8.0, theme::FAINT))
                    .child(text(display_path(&self.export_dir()), 9.5, theme::MUTED))
                    .into_any_element(),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .children(status)
                    .into_any_element(),
            )
            .into_any_element()
    }

    fn render_statusbar(&self) -> AnyElement {
        let hints: [(&str, &str); 6] = [
            ("← →", "切换"),
            ("1 2 3", "底纸"),
            ("B", "版式"),
            ("H", "细线"),
            ("C", "题注"),
            ("Tab", "专注"),
        ];
        let left: Vec<AnyElement> = hints
            .iter()
            .map(|(key, action)| {
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(5.))
                    .child(text(*key, 9.5, theme::MUTED).font_weight(FontWeight::MEDIUM))
                    .child(text(*action, 9.5, theme::FAINT))
                    .into_any_element()
            })
            .collect();

        let mut right: Vec<AnyElement> = Vec::new();
        if let Some(entry) = self.photos.get(self.selected) {
            let opts = self.frame_options(self.selected);
            let layout = build_layout(&entry.meta, &opts);
            right.push(
                text(
                    format!("{:02} / {:02}", self.selected + 1, self.photos.len()),
                    9.5,
                    theme::MUTED,
                )
                .font_weight(FontWeight::MEDIUM)
                .into_any_element(),
            );
            right.push(status_sep());
            right.push(
                text(
                    format!(
                        "{} × {}  ·  {:.0} MP",
                        layout.canvas_w,
                        layout.canvas_h,
                        (layout.canvas_w as f64 * layout.canvas_h as f64) / 1_000_000.0
                    ),
                    9.5,
                    theme::FAINT,
                )
                .into_any_element(),
            );
            right.push(status_sep());
            let icc = entry
                .icc_desc
                .clone()
                .unwrap_or_else(|| if entry.has_icc { "ICC".into() } else { "无 ICC".into() });
            right.push(text(icc, 9.5, theme::FAINT).into_any_element());
        } else {
            right.push(text("—", 9.5, theme::FAINT).into_any_element());
        }

        div()
            .h(px(STATUS_H))
            .w_full()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .px(px(16.))
            .bg(rgb(theme::SHELL))
            .border_t_1()
            .border_color(rgb(theme::LINE))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(16.))
                    .children(left),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(9.))
                    .children(right),
            )
            .into_any_element()
    }
}

impl Render for PlatenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut row: Vec<AnyElement> = Vec::new();
        if !self.focus_mode {
            row.push(self.render_filmstrip(cx));
        }
        row.push(self.render_canvas(window, cx));
        if !self.focus_mode {
            row.push(self.render_inspector(cx));
        }

        div()
            .id("platen-root")
            .key_context("Platen")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme::SHELL))
            .text_color(rgb(theme::INK))
            .font(Font {
                family: theme::UI_FONT.into(),
                fallbacks: Some(FontFallbacks::from_fonts(vec![
                    "PingFang SC".into(),
                    "Hiragino Sans GB".into(),
                    "Arial Unicode MS".into(),
                    "Apple Symbols".into(),
                    "Helvetica".into(),
                ])),
                ..Default::default()
            })
            .text_size(px(12.))
            .overflow_hidden()
            .on_action(cx.listener(|this, _: &PrevPhoto, _window, cx| this.prev(cx)))
            .on_action(cx.listener(|this, _: &NextPhoto, _window, cx| this.next(cx)))
            .on_action(
                cx.listener(|this, _: &SetPaper, _window, cx| {
                    this.set_surface(MatSurface::ArchivalPaper, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SetRag, _window, cx| {
                    this.set_surface(MatSurface::CottonRag, cx)
                }),
            )
            .on_action(
                cx.listener(|this, _: &SetDarkroom, _window, cx| {
                    this.set_surface(MatSurface::DarkroomCharcoal, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &CycleStyle, _window, cx| this.cycle_style(cx)))
            .on_action(cx.listener(|this, _: &ToggleHairline, _window, cx| this.toggle_hairline(cx)))
            .on_action(cx.listener(|this, _: &ToggleCaption, _window, cx| this.toggle_caption(cx)))
            .on_action(cx.listener(|this, _: &ToggleFocus, _window, cx| this.toggle_focus(cx)))
            .on_action(cx.listener(|this, _: &ExitFocus, _window, cx| this.exit_focus(cx)))
            .on_action(cx.listener(|this, _: &ExportCurrent, _window, cx| this.start_export_current(cx)))
            .on_action(cx.listener(|this, _: &ExportAll, _window, cx| this.start_export_all(cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, _window, cx| this.open_folder(cx)))
            .on_action(cx.listener(|_, _: &QuitApp, _window, cx| cx.quit()))
            .child(self.render_titlebar(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .children(row),
            )
            .child(self.render_statusbar())
    }
}

// ---------- small view helpers ----------

fn drag_window(event: &MouseDownEvent, window: &mut Window, _cx: &mut App) {
    if event.click_count >= 2 {
        window.titlebar_double_click();
    } else {
        window.start_window_move();
    }
}

fn text(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(theme::UI_FONT)
        .text_size(px(size))
        .text_color(rgb(color))
        .child(content.into())
}

fn serif(content: impl Into<SharedString>, size: f32, color: u32) -> Div {
    div()
        .font_family(theme::SERIF_FONT)
        .text_size(px(size))
        .text_color(rgb(color))
        .child(content.into())
}

fn caps(content: &str, size: f32, color: u32) -> Div {
    div()
        .font_family(theme::UI_FONT)
        .text_size(px(size))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(color))
        .child(theme::tracked(&content.to_uppercase()))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ButtonKind {
    Primary,
    Outline,
    Ghost,
}

fn screen_button(
    id: &'static str,
    caption: &'static str,
    hint: Option<&'static str>,
    kind: ButtonKind,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = match kind {
        ButtonKind::Primary => theme::PAPER_INK,
        _ => theme::INK_SOFT,
    };
    let hint_fg = match kind {
        ButtonKind::Primary => theme::PAPER_INK_SOFT,
        _ => theme::FAINT,
    };
    let bg = match kind {
        ButtonKind::Primary => rgb(theme::PAPER),
        _ => rgba(0x00000000),
    };
    let hover_bg = match kind {
        ButtonKind::Primary => theme::PAPER_HOVER,
        _ => theme::RAISED,
    };
    let border = match kind {
        ButtonKind::Primary => rgb(theme::PAPER),
        ButtonKind::Outline => rgb(theme::LINE_STRONG),
        ButtonKind::Ghost => rgba(0x00000000),
    };
    let mut children: Vec<AnyElement> = Vec::new();
    children.push(
        text(
            caption,
            11.5,
            if enabled { fg } else { theme::FAINT },
        )
        .font_weight(FontWeight::MEDIUM)
        .into_any_element(),
    );
    if let Some(hint) = hint {
        children.push(
            text(
                hint,
                9.5,
                if enabled { hint_fg } else { theme::FAINT },
            )
            .font_weight(FontWeight::MEDIUM)
            .into_any_element(),
        );
    }
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(caption)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.))
        .h(px(28.))
        .px(px(12.))
        .rounded(px(5.))
        .bg(bg)
        .border_1()
        .border_color(border)
        .cursor_pointer()
        .hover(move |s| {
            if enabled {
                s.bg(rgb(hover_bg))
            } else {
                s
            }
        })
        .on_click(move |event, window, cx| {
            if enabled {
                on_click(event, window, cx);
            }
        })
        .children(children)
        .test_support()
        .into_any_element()
}

fn section_header(zh: &str, en: &str) -> Div {
    div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .mb(px(8.))
        .px(px(9.))
        .child(text(zh, 10.5, theme::MUTED).font_weight(FontWeight::MEDIUM))
        .child(caps(en, 8.0, theme::FAINT))
}

fn meta_row(key: &str, value: String) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .items_start()
        .gap(px(12.))
        .px(px(9.))
        .py(px(3.))
        .child(
            div()
                .w(px(28.))
                .flex_none()
                .child(text(key, 10.0, theme::FAINT)),
        )
        .child(
            div().flex_1().min_w_0().flex().justify_end().child(
                text(value, 10.5, theme::INK_SOFT).text_align(TextAlign::Right),
            ),
        )
        .into_any_element()
}

fn canvas_note(title: &str, detail: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(9.))
        .child(serif(title, 17.0, theme::INK_SOFT))
        .child(text(detail, 11.0, theme::FAINT))
        .into_any_element()
}

fn status_sep() -> AnyElement {
    div()
        .w(px(1.))
        .h(px(10.))
        .bg(rgb(theme::LINE_STRONG))
        .into_any_element()
}

fn ui_date(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    if bytes.len() < 16 || !raw.is_ascii() {
        return None;
    }
    Some(format!(
        "{}-{}-{} {}",
        &raw[0..4],
        &raw[5..7],
        &raw[8..10],
        &raw[11..16]
    ))
}

/// `~/…` under the home folder, absolute otherwise. Not cwd-relative: a
/// Finder launch has cwd `/`, which turned paths into `Users/name/…`.
fn display_path(path: &Path) -> String {
    display_path_in(path, std::env::var_os("HOME").as_deref().map(Path::new))
}

fn display_path_in(path: &Path, home: Option<&Path>) -> String {
    // Component-wise, so HOME=/Users/a does not swallow /Users/ab.
    match home.and_then(|h| path.strip_prefix(h).ok()) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~/{}", rest.display()),
        None => path.display().to_string(),
    }
}

fn render_image_from_rgb(img: &RgbImage) -> Option<Arc<RenderImage>> {
    let bgra = img.to_bgra();
    let buffer = RgbaImage::from_raw(img.width, img.height, bgra)?;
    let frame = ImageFrame::new(buffer);
    Some(Arc::new(RenderImage::new(smallvec::SmallVec::from_buf([
        frame,
    ]))))
}

#[cfg(test)]
mod tests {
    use super::display_path_in;
    use std::path::Path;

    #[test]
    fn display_path_is_home_relative_or_absolute() {
        let home = Some(Path::new("/Users/a"));
        assert_eq!(display_path_in(Path::new("/Users/a/Pictures/Platen Exports"), home), "~/Pictures/Platen Exports");
        assert_eq!(display_path_in(Path::new("/Users/a"), home), "~");
        assert_eq!(display_path_in(Path::new("/Users/ab/x"), home), "/Users/ab/x");
        assert_eq!(display_path_in(Path::new("/tmp/out"), home), "/tmp/out");
        assert_eq!(display_path_in(Path::new("/tmp/out"), None), "/tmp/out");
    }
}
