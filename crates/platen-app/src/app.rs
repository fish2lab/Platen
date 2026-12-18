use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::base::box_shadow;
use gpui_kit::component::input::{Escape as InputEscape, Input, InputEvent, InputState};
use gpui_kit::component::Sizable as _;
use gpui_kit::*;
use image::{Frame as ImageFrame, RgbaImage};
use platen_core::exif_meta::format_number;
use platen_core::source::{is_jpeg_name, natural_cmp};
use platen_core::{
    build_layout, display_image_from_bytes, list_photos, plan_jobs, render_file,
    render_placeholder_preview, render_preview, render_thumbnail, run_batch, BatchProgress,
    FrameOptions, FrameStyle, MatSurface, PhotoMetadata, PhotoSource, RgbImage, Signature,
    SignaturePlatform, SignatureTone, DISPLAY_BASE_LONG_EDGE, PREVIEW_SHEET_WIDTH,
};

use crate::settings::AppSettings;
use crate::theme;
use crate::viewer::{
    clamp_pan, display_size, framed_photo_width, needed_long_edge, stage_size, ViewerImage,
    ViewerState, ViewerZoom, VIEWER_BAR_H, VIEWER_HINT_H,
};
use crate::{
    BlurInput, CycleStyle, ExitFocus, ExportAll, ExportCurrent, NextPhoto, OpenFolder, OpenPaths,
    OpenPhotos, OpenViewer, PrevPhoto, QuitApp, SetDarkroom, SetPaper, SetRag, ToggleCaption,
    ToggleFocus, ToggleHairline, ViewerClose, ViewerFramed, ViewerZoom100, ViewerZoom200,
    ViewerZoom25, ViewerZoom50,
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
/// Width of the synchronous first-paint sheet shown while the 2000px preview renders.
const OPTIMISTIC_SHEET_WIDTH: u32 = 1200;
/// Duration of the cross-fade from the optimistic sheet to the final preview.
const PREVIEW_FADE_MS: u64 = 180;
const MAX_TITLE_CHARS: usize = 60;
const MAX_HANDLE_CHARS: usize = 48;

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
    /// 256px sRGB pixels kept for instant optimistic previews.
    thumb_rgb: Option<Arc<RgbImage>>,
}

#[derive(Clone, PartialEq, Eq)]
struct PreviewKey {
    path: PathBuf,
    opts: FrameOptions,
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
    settings: AppSettings,
    title_text: String,
    signature_platform: Option<SignaturePlatform>,
    signature_handle: String,
    signature_tone: SignatureTone,
    title_input: Entity<InputState>,
    handle_input: Entity<InputState>,
    /// Synchronous 1200px sheet that gives every switch an immediate first paint.
    optimistic: Option<PreviewImage>,
    /// Bumped each time a final preview arrives so its fade-in animation restarts.
    preview_fade_seq: u64,
    viewer: Option<ViewerState>,
    viewer_seq: u64,
    viewer_latest: Arc<AtomicU64>,
}

impl PlatenApp {
    pub fn new(
        folder: PathBuf,
        cli_out: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        let settings = AppSettings::load();
        // Precedence: --out > remembered directory > follow the project folder.
        let export_target = if let Some(dir) = cli_out {
            ExportTarget::Fixed(dir)
        } else if let Some(dir) = settings.export_dir.clone() {
            ExportTarget::Fixed(dir)
        } else {
            ExportTarget::BesideFolder
        };
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("未命名作品"));
        let handle_input = cx.new(|cx| InputState::new(window, cx).placeholder("用户名 / handle"));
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
            settings,
            title_text: String::new(),
            signature_platform: None,
            signature_handle: String::new(),
            signature_tone: SignatureTone::Auto,
            title_input: title_input.clone(),
            handle_input: handle_input.clone(),
            optimistic: None,
            preview_fade_seq: 0,
            viewer: None,
            viewer_seq: 0,
            viewer_latest: Arc::new(AtomicU64::new(0)),
        };
        cx.subscribe_in(&title_input, window, |this, _entity, event: &InputEvent, window, cx| {
            this.on_title_input(event, window, cx);
        })
        .detach();
        cx.subscribe_in(&handle_input, window, |this, _entity, event: &InputEvent, window, cx| {
            this.on_handle_input(event, window, cx);
        })
        .detach();
        this.load_paths(vec![folder], cx);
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

    fn focus_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.title_input.read(cx).focus_handle(cx).is_focused(window)
            || self.handle_input.read(cx).focus_handle(cx).is_focused(window)
    }

    fn on_title_input(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let raw = self.title_input.read(cx).value().to_string();
                let clamped = clamp_chars(&raw, MAX_TITLE_CHARS);
                if clamped != raw {
                    self.title_input.update(cx, |state, cx| {
                        state.set_value(clamped.clone(), window, cx);
                    });
                }
                self.mutate_frame_options(cx, |this| this.title_text = clamped);
            }
            InputEvent::PressEnter { .. } => self.focus_root(window, cx),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        }
    }

    fn on_handle_input(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let raw = self.handle_input.read(cx).value().to_string();
                let clamped = clamp_chars(&raw, MAX_HANDLE_CHARS);
                if clamped != raw {
                    self.handle_input.update(cx, |state, cx| {
                        state.set_value(clamped.clone(), window, cx);
                    });
                }
                self.mutate_frame_options(cx, |this| this.signature_handle = clamped);
            }
            InputEvent::PressEnter { .. } => self.focus_root(window, cx),
            InputEvent::Focus | InputEvent::Blur => cx.notify(),
        }
    }

    fn mutate_frame_options(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let before = self.photos.get(self.selected).map(|_| self.frame_options(self.selected));
        change(self);
        let after = self.photos.get(self.selected).map(|_| self.frame_options(self.selected));
        if before.is_some() && before != after {
            self.preview_error = None;
            self.request_preview(cx);
        }
        cx.notify();
    }

    fn frame_options(&self, idx: usize) -> FrameOptions {
        let title = {
            let trimmed = self.title_text.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        };
        let signature = {
            let sig = Signature {
                platform: self.signature_platform,
                handle: self.signature_handle.trim().to_string(),
                tone: self.signature_tone,
            };
            if sig.is_empty() { None } else { Some(sig) }
        };
        FrameOptions {
            surface: self.surface,
            style: self.style,
            hairline: self.hairline,
            caption: self.caption,
            plate: (idx + 1) as u32,
            title,
            signature,
        }
        .sanitized()
    }

    fn preview_key(&self, idx: usize) -> Option<PreviewKey> {
        let entry = self.photos.get(idx)?;
        Some(PreviewKey { path: entry.path.clone(), opts: self.frame_options(idx) })
    }

    fn close_viewer_state(&mut self) {
        if self.viewer.take().is_some() {
            self.viewer_seq += 1;
            self.viewer_latest.store(self.viewer_seq, Ordering::SeqCst);
        }
    }

    fn load_paths(&mut self, inputs: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (paths, base_folder) = match expand_paths(&inputs) {
            Ok(found) => found,
            Err(err) => {
                if self.photos.is_empty() {
                    self.folder_error = Some(err);
                } else {
                    self.notice = Some(err);
                }
                cx.notify();
                return;
            }
        };
        if paths.is_empty() {
            let msg = format!("{} 里没有可读取的 JPEG 照片", base_folder.display());
            if self.photos.is_empty() {
                self.folder_error = Some(msg);
            } else {
                self.notice = Some(msg);
            }
            cx.notify();
            return;
        }
        let mut entries = Vec::new();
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
                entries.push(PhotoEntry {
                    path,
                    file_name,
                    meta: src.metadata,
                    icc_desc,
                    has_icc: src.icc.is_some(),
                    thumb: None,
                    thumb_rgb: None,
                });
            }
        }
        if entries.is_empty() {
            let msg = format!("{} 里没有可读取的 JPEG 照片", base_folder.display());
            if self.photos.is_empty() {
                self.folder_error = Some(msg);
            } else {
                self.notice = Some(msg);
            }
            cx.notify();
            return;
        }
        self.close_viewer_state();
        self.folder_seq += 1;
        self.bump_preview_seq();
        self.export_seq += 1;
        self.folder = base_folder;
        self.photos = entries;
        self.selected = 0;
        self.preview = None;
        self.optimistic = None;
        self.preview_loading = false;
        self.preview_error = None;
        self.base_cache.clear();
        self.strip_scroll = ScrollHandle::new();
        self.folder_error = None;
        self.notice = None;
        self.export_state = ExportState::Idle;
        self.spawn_thumbnails(cx);
        self.request_preview(cx);
        cx.notify();
    }

    fn save_export_setting(&mut self) -> bool {
        let mut settings = self.settings.clone();
        settings.export_dir = match &self.export_target {
            ExportTarget::Fixed(dir) => Some(dir.clone()),
            ExportTarget::BesideFolder => None,
        };
        let saved = settings.save().is_ok();
        self.settings = settings;
        saved
    }

    fn choose_export_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择导出目录".into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            match result {
                Ok(Ok(Some(mut paths))) => {
                    if let Some(dir) = paths.pop() {
                        let _ = this.update_in(cx, |app, window, cx| {
                            app.export_target = ExportTarget::Fixed(dir.clone());
                            let saved = app.save_export_setting();
                            let label = display_path(&dir);
                            app.notice = Some(if saved {
                                format!("导出目录已设为 {label}")
                            } else {
                                format!("导出目录已设为 {label}（设置未能保存）")
                            });
                            app.focus_root(window, cx);
                        });
                    }
                }
                Ok(Ok(None)) => {}
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        app.notice = Some(format!("无法打开选择器：{err}"));
                        cx.notify();
                    });
                }
                Err(_) => {}
            }
        })
        .detach();
    }

    fn follow_project_export(&mut self, cx: &mut Context<Self>) {
        self.export_target = ExportTarget::BesideFolder;
        let saved = self.save_export_setting();
        self.notice = Some(if saved {
            "导出将跟随当前项目文件夹".into()
        } else {
            "导出将跟随当前项目文件夹（设置未能保存）".into()
        });
        cx.notify();
    }

    fn pick_paths(
        &mut self,
        files: bool,
        directories: bool,
        multiple: bool,
        prompt: &'static str,
        cx: &mut Context<Self>,
    ) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files,
            directories,
            multiple,
            prompt: Some(prompt.into()),
        });
        cx.spawn(async move |this, cx| {
            let result = receiver.await;
            match result {
                Ok(Ok(Some(paths))) if !paths.is_empty() => {
                    let _ = this.update_in(cx, |app, window, cx| {
                        app.load_paths(paths, cx);
                        app.focus_root(window, cx);
                    });
                }
                Ok(Ok(_)) => {}
                Ok(Err(err)) => {
                    let _ = this.update(cx, |app, cx| {
                        app.notice = Some(format!("无法打开选择器：{err}"));
                        cx.notify();
                    });
                }
                Err(_) => {}
            }
        })
        .detach();
    }

    fn open_any(&mut self, cx: &mut Context<Self>) {
        self.pick_paths(true, true, true, "选择照片或文件夹", cx);
    }

    fn open_photos(&mut self, cx: &mut Context<Self>) {
        self.pick_paths(true, false, true, "选择 JPEG 照片", cx);
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) {
        self.pick_paths(false, true, false, "选择照片文件夹", cx);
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
                let Some(thumb_rgb) = thumb.ok().map(Arc::new) else { continue };
                let Some(image) = render_image_from_rgb(&thumb_rgb) else { continue };
                let _ = this.update(cx, |app, cx| {
                    if app.folder_seq != folder_seq {
                        return;
                    }
                    let mut upgraded = false;
                    if let Some(entry) = app.photos.get_mut(idx).filter(|e| e.path == path) {
                        entry.thumb = Some(image);
                        entry.thumb_rgb = Some(thumb_rgb);
                        upgraded = true;
                    }
                    if upgraded && app.selected == idx && !app.base_cache.iter().any(|(p, _)| p == &path) {
                        app.refresh_optimistic(cx, true);
                    }
                    cx.notify();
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

    /// Render the immediate first-paint sheet for the current selection and
    /// options: cached 2400px base → thumbnail → mat-only placeholder.
    fn refresh_optimistic(&mut self, _cx: &mut Context<Self>, force: bool) {
        let Some(entry) = self.photos.get(self.selected) else {
            self.optimistic = None;
            return;
        };
        let Some(key) = self.preview_key(self.selected) else {
            self.optimistic = None;
            return;
        };
        if !force && self.optimistic.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        let opts = self.frame_options(self.selected);
        let meta = entry.meta.clone();
        let cached = self
            .base_cache
            .iter()
            .find(|(p, _)| p == &entry.path)
            .map(|(_, b)| b.clone());
        let thumb = entry.thumb_rgb.clone();
        let sheet = if let Some(base) = cached {
            render_preview(&base, &meta, &opts, OPTIMISTIC_SHEET_WIDTH)
        } else if let Some(thumb) = thumb {
            render_preview(&thumb, &meta, &opts, OPTIMISTIC_SHEET_WIDTH)
        } else {
            render_placeholder_preview(&meta, &opts, OPTIMISTIC_SHEET_WIDTH)
        };
        match sheet {
            Ok(sheet) => {
                if let Some(image) = render_image_from_rgb(&sheet) {
                    self.optimistic = Some(PreviewImage {
                        image,
                        width: sheet.width,
                        height: sheet.height,
                        key,
                    });
                }
            }
            Err(_) => {
                self.optimistic = None;
            }
        }
    }

    fn request_preview(&mut self, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            self.preview = None;
            self.optimistic = None;
            return;
        };
        let path = entry.path.clone();
        let meta = entry.meta.clone();
        let key = PreviewKey {
            path: path.clone(),
            opts: self.frame_options(self.selected),
        };
        if self.preview.as_ref().is_some_and(|p| p.key == key) {
            // The displayed preview already matches: invalidate any in-flight
            // request so a stale sheet cannot overwrite it when it resolves.
            self.bump_preview_seq();
            self.preview_loading = false;
            self.preview_error = None;
            self.refresh_optimistic(cx, false);
            return;
        }
        let seq = self.bump_preview_seq();
        let latest = self.preview_latest.clone();
        let folder_seq = self.folder_seq;
        self.preview_loading = true;
        self.preview_error = None;
        self.refresh_optimistic(cx, false);
        let opts = key.opts.clone();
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
                    if latest.load(Ordering::SeqCst) != seq {
                        return Err("superseded".to_string());
                    }
                    let sheet = render_preview(&base, &meta, &opts, PREVIEW_SHEET_WIDTH)
                        .map_err(|e| e.to_string())?;
                    if latest.load(Ordering::SeqCst) != seq {
                        return Err("superseded".to_string());
                    }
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
                            app.preview_fade_seq += 1;
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        if app.preview_seq != seq || err == "superseded" {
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

    fn set_signature_platform(&mut self, platform: Option<SignaturePlatform>, cx: &mut Context<Self>) {
        if self.signature_platform == platform {
            return;
        }
        self.mutate_frame_options(cx, |this| this.signature_platform = platform);
    }

    fn set_signature_tone(&mut self, tone: SignatureTone, cx: &mut Context<Self>) {
        if self.signature_tone == tone {
            return;
        }
        self.mutate_frame_options(cx, |this| this.signature_tone = tone);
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

    // ---------- original-image viewer ----------

    fn open_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            return;
        };
        let (iw, ih) = entry.meta.oriented_dimensions();
        self.viewer = Some(ViewerState {
            path: entry.path.clone(),
            file_name: entry.file_name.clone(),
            orig_w: iw,
            orig_h: ih,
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

    fn close_viewer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.viewer.take().is_some() {
            self.viewer_seq += 1;
            self.viewer_latest.store(self.viewer_seq, Ordering::SeqCst);
            self.focus_root(window, cx);
            cx.notify();
        }
    }

    fn viewer_framed_width(&self, entry: &PhotoEntry, window: &Window) -> f32 {
        let viewport = window.viewport_size();
        let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
        let side = if self.focus_mode {
            0.0
        } else {
            STRIP_W + INSPECTOR_W
        };
        let avail_w = (vw - side - CANVAS_PAD * 2.0).max(120.0);
        let avail_h = (vh - TITLEBAR_H - STATUS_H - CANVAS_PAD * 2.0).max(120.0);
        let opts = self.frame_options(self.selected);
        framed_photo_width(&entry.meta, &opts, avail_w, avail_h)
    }

    fn viewer_display_size(&self, window: &Window) -> Option<(f32, f32)> {
        let v = self.viewer.as_ref()?;
        let entry = self.photos.get(self.selected)?;
        let framed = if v.zoom == ViewerZoom::Framed {
            self.viewer_framed_width(entry, window)
        } else {
            0.0
        };
        Some(display_size(v.orig_w, v.orig_h, v.zoom, window.scale_factor(), framed))
    }

    fn request_viewer_decode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            return;
        };
        let Some(v) = self.viewer.as_ref() else {
            return;
        };
        let scale = window.scale_factor();
        let framed = if v.zoom == ViewerZoom::Framed {
            self.viewer_framed_width(entry, window)
        } else {
            0.0
        };
        let (iw, ih) = entry.meta.oriented_dimensions();
        let needed = needed_long_edge(iw, ih, v.zoom, scale, framed);
        if v.image.as_ref().is_some_and(|img| img.long_edge >= needed) {
            if let Some(v) = &mut self.viewer {
                v.loading = false;
            }
            return;
        }
        let path = entry.path.clone();
        let target = needed;
        let cached_base = self
            .base_cache
            .iter()
            .find(|(p, _)| p == &path)
            .map(|(_, b)| b.clone())
            .filter(|b| b.long_edge() >= needed);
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
                    if latest.load(Ordering::SeqCst) != seq {
                        return Err("superseded".to_string());
                    }
                    if let Some(base) = cached_base {
                        let (w, h, long) = (base.width, base.height, base.long_edge());
                        let bgra = base.to_bgra();
                        if latest.load(Ordering::SeqCst) != seq {
                            return Err("superseded".to_string());
                        }
                        return Ok::<_, String>((bgra, w, h, long));
                    }
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    if latest.load(Ordering::SeqCst) != seq {
                        return Err("superseded".to_string());
                    }
                    let source =
                        PhotoSource::from_bytes(&path, &bytes).map_err(|e| e.to_string())?;
                    let img = display_image_from_bytes(
                        &bytes,
                        source.icc.as_ref(),
                        source.metadata.orientation,
                        target,
                    )
                    .map_err(|e| e.to_string())?;
                    if latest.load(Ordering::SeqCst) != seq {
                        return Err("superseded".to_string());
                    }
                    let (w, h, long) = (img.width, img.height, img.long_edge());
                    let bgra = img.into_bgra();
                    Ok::<_, String>((bgra, w, h, long))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.viewer_seq != seq || app.viewer.is_none() {
                    return;
                }
                match result {
                    Ok((bgra, w, h, long)) => {
                        if let Some(image) = render_image_from_bgra(w, h, bgra) {
                            if let Some(v) = &mut app.viewer {
                                v.image = Some(ViewerImage {
                                    image,
                                    long_edge: long,
                                });
                                v.loading = false;
                                v.error = None;
                            }
                        } else if let Some(v) = &mut app.viewer {
                            v.loading = false;
                            v.error = Some("无法创建预览纹理".into());
                        }
                    }
                    Err(err) => {
                        if err == "superseded" {
                            return;
                        }
                        if let Some(v) = &mut app.viewer {
                            v.loading = false;
                            v.error = Some(format!("无法解析原图：{err}"));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_viewer_zoom(&mut self, zoom: ViewerZoom, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &mut self.viewer else {
            return;
        };
        if v.zoom == zoom {
            return;
        }
        v.zoom = zoom;
        v.pan_x = 0.0;
        v.pan_y = 0.0;
        v.dragging = false;
        v.drag_last = None;
        self.request_viewer_decode(window, cx);
        cx.notify();
    }

    fn viewer_step(&mut self, dir: i32, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.photos.len();
        if len <= 1 {
            return;
        }
        let idx = if dir < 0 {
            if self.selected == 0 { len - 1 } else { self.selected - 1 }
        } else {
            (self.selected + 1) % len
        };
        self.select_index(idx, cx);
        self.sync_viewer_photo(window, cx);
    }

    fn sync_viewer_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(entry) = self.photos.get(self.selected) else {
            self.close_viewer_state();
            cx.notify();
            return;
        };
        let (iw, ih) = entry.meta.oriented_dimensions();
        if let Some(v) = &mut self.viewer {
            v.path = entry.path.clone();
            v.file_name = entry.file_name.clone();
            v.orig_w = iw;
            v.orig_h = ih;
            v.pan_x = 0.0;
            v.pan_y = 0.0;
            v.dragging = false;
            v.drag_last = None;
            v.image = None;
            v.loading = false;
            v.error = None;
        }
        self.request_viewer_decode(window, cx);
        cx.notify();
    }

    fn viewer_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.click_count >= 2 {
            let next = match self.viewer.as_ref().map(|v| v.zoom) {
                Some(ViewerZoom::Framed) => ViewerZoom::Pct100,
                Some(_) => ViewerZoom::Framed,
                None => return,
            };
            self.set_viewer_zoom(next, window, cx);
            return;
        }
        if let Some(v) = &mut self.viewer {
            v.dragging = true;
            v.drag_last = Some((f32::from(event.position.x), f32::from(event.position.y)));
        }
        cx.notify();
    }

    fn viewer_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (dx, dy) = {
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
            let last = v.drag_last.unwrap_or(pos);
            v.drag_last = Some(pos);
            (pos.0 - last.0, pos.1 - last.1)
        };
        if dx == 0.0 && dy == 0.0 {
            return;
        }
        let Some((disp_w, disp_h)) = self.viewer_display_size(window) else {
            return;
        };
        let vp = window.viewport_size();
        let (stage_w, stage_h) = stage_size(f32::from(vp.width), f32::from(vp.height));
        if let Some(v) = &mut self.viewer {
            let (x, y) = clamp_pan(v.pan_x + dx, v.pan_y + dy, disp_w, disp_h, stage_w, stage_h);
            v.pan_x = x;
            v.pan_y = y;
        }
        cx.notify();
    }

    fn viewer_mouse_up(&mut self, cx: &mut Context<Self>) {
        if let Some(v) = &mut self.viewer {
            v.dragging = false;
            v.drag_last = None;
        }
        cx.notify();
    }

    fn viewer_scroll(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let Some((disp_w, disp_h)) = self.viewer_display_size(window) else {
            return;
        };
        let vp = window.viewport_size();
        let (stage_w, stage_h) = stage_size(f32::from(vp.width), f32::from(vp.height));
        let (dx, dy) = match event.delta {
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
            ScrollDelta::Lines(l) => (l.x * 24.0, l.y * 24.0),
        };
        if let Some(v) = &mut self.viewer {
            let (x, y) = clamp_pan(v.pan_x - dx, v.pan_y - dy, disp_w, disp_h, stage_w, stage_h);
            v.pan_x = x;
            v.pan_y = y;
        }
        cx.notify();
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
                "open-photos",
                "打开照片…",
                Some("⌘O"),
                ButtonKind::Ghost,
                true,
                cx.listener(|this, _: &ClickEvent, _window, cx| this.open_photos(cx)),
            ),
            screen_button(
                "open-folder",
                "打开文件夹…",
                Some("⇧⌘O"),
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
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.focus_root(window, cx);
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

    fn render_canvas(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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

        let key = self.preview_key(self.selected);
        let final_img = key
            .as_ref()
            .and_then(|k| self.preview.as_ref().filter(|p| &p.key == k));
        let opt_img = key
            .as_ref()
            .and_then(|k| self.optimistic.as_ref().filter(|p| &p.key == k));

        let body: AnyElement = if let Some(base) = final_img.or(opt_img) {
            let iw = base.width as f32;
            let ih = base.height as f32;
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
                    .child(
                        img(fin.image.clone())
                            .w(px(dw))
                            .h(px(dh))
                            .object_fit(ObjectFit::Fill),
                    );
                if opt_img.is_some() {
                    layers.push(
                        layer
                            .with_animation(
                                ("preview-fade", self.preview_fade_seq),
                                Animation::new(Duration::from_millis(PREVIEW_FADE_MS))
                                    .with_easing(ease_out_quint()),
                                |el, delta| el.opacity(delta),
                            )
                            .into_any_element(),
                    );
                } else {
                    layers.push(layer.into_any_element());
                }
            }
            div()
                .relative()
                .w(px(dw))
                .h(px(dh))
                .shadow(vec![
                    box_shadow(px(0.), px(2.), px(6.), px(0.), hsla(0., 0., 0., 0.45)),
                    box_shadow(px(0.), px(22.), px(56.), px(-6.), hsla(0., 0., 0., 0.55)),
                ])
                .children(layers)
                .into_any_element()
        } else if let Some(err) = &self.folder_error {
            self.render_empty_state("尚未装入底片", err, cx)
        } else if self.photos.is_empty() {
            self.render_empty_state(
                "装入照片",
                "打开一张 JPEG，或选择文件夹；也可把照片 / 文件夹直接拖进窗口。",
                cx,
            )
        } else if let Some(err) = &self.preview_error {
            canvas_note("无法显影", err)
        } else {
            let name = self
                .photos
                .get(self.selected)
                .map(|e| e.file_name.clone())
                .unwrap_or_default();
            canvas_note("正在显影", &name)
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
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus_root(window, cx);
                    if event.click_count >= 2 {
                        this.open_viewer(window, cx);
                    }
                }),
            );
        if !self.photos.is_empty() {
            root = root.child(
                div()
                    .id("canvas-viewer-hint")
                    .absolute()
                    .bottom(px(14.))
                    .right(px(18.))
                    .child(text("双击查看原图", 10.0, theme::FAINT))
                    .test_support(),
            );
        }
        root.child(body).test_support().into_any_element()
    }

    fn render_empty_state(&self, heading: &str, detail: &str, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(serif(heading, 18.0, theme::INK_SOFT))
            .child(text(detail, 11.0, theme::FAINT))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .child(screen_button(
                        "empty-open-photos",
                        "选择照片…",
                        Some("⌘O"),
                        ButtonKind::Primary,
                        true,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_photos(cx);
                            this.focus_root(window, cx);
                        }),
                    ))
                    .child(screen_button(
                        "empty-open-folder",
                        "选择文件夹…",
                        None,
                        ButtonKind::Outline,
                        true,
                        cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.open_folder(cx);
                            this.focus_root(window, cx);
                        }),
                    )),
            )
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
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.set_surface(surface, cx);
                this.focus_root(window, cx);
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
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.set_style(style, cx);
                this.focus_root(window, cx);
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
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                on_toggle(this, cx);
                this.focus_root(window, cx);
            }))
            .child(text(title, 12.0, theme::INK_SOFT))
            .child(track)
            .test_support()
            .into_any_element()
    }

    fn render_work_section(&self, cx: &mut Context<Self>) -> AnyElement {
        let title_field = text_field(&self.title_input, "作品名");
        let handle_field = text_field(&self.handle_input, "署名账号");

        let mut platform_chips: Vec<AnyElement> = Vec::new();
        platform_chips.push(choice_chip(
            "sig-platform-none",
            "无",
            "署名平台 无",
            self.signature_platform.is_none(),
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.set_signature_platform(None, cx);
                this.focus_root(window, cx);
            }),
        ));
        for platform in SignaturePlatform::ALL {
            let selected = self.signature_platform == Some(platform);
            platform_chips.push(choice_chip(
                format!("sig-platform-{}", platform.slug()),
                platform.label(),
                format!("署名平台 {}", platform.english_label()),
                selected,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_signature_platform(Some(platform), cx);
                    this.focus_root(window, cx);
                }),
            ));
        }

        let mut tone_chips: Vec<AnyElement> = Vec::new();
        for tone in SignatureTone::ALL {
            let selected = self.signature_tone == tone;
            tone_chips.push(choice_chip(
                format!("sig-tone-{}", tone.slug()),
                tone.label(),
                format!("署名色调 {}", tone.english_label()),
                selected,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_signature_tone(tone, cx);
                    this.focus_root(window, cx);
                }),
            ));
        }

        div()
            .flex()
            .flex_col()
            .w_full()
            .pb(px(12.))
            .mb(px(14.))
            .border_b_1()
            .border_color(rgb(theme::LINE_SOFT))
            .child(section_header("作品", "WORK"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(text("作品名", 9.5, theme::FAINT))
                            .child(title_field),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .justify_between()
                                    .child(text("署名", 9.5, theme::FAINT))
                                    .child(text("画面右下 · 留空不显示", 9.0, theme::FAINT)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_wrap()
                                    .gap(px(5.))
                                    .children(platform_chips),
                            )
                            .child(handle_field)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(text("色调", 9.5, theme::FAINT))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.))
                                            .children(tone_chips),
                                    ),
                            ),
                    ),
            )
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

        // Title and signature block.
        blocks.push(self.render_work_section(cx));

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
            self.render_inspector_footer(cx),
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

    fn render_inspector_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let fixed = matches!(self.export_target, ExportTarget::Fixed(_));
        let choose_button = compact_button(
            "export-choose-dir",
            "选择目录…",
            "选择导出目录",
            fixed,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.focus_root(window, cx);
                this.choose_export_dir(cx);
            }),
        );
        let follow_button = compact_button(
            "export-follow",
            "跟随项目",
            "跟随项目导出",
            !fixed,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| {
                this.follow_project_export(cx);
                this.focus_root(window, cx);
            }),
        );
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
                    .w_full()
                    .child(caps("输出", 8.0, theme::FAINT))
                    .child(text(
                        if fixed { "固定目录" } else { "跟随项目" },
                        9.5,
                        if fixed { theme::MUTED } else { theme::FAINT },
                    ))
                    .into_any_element(),
            )
            .child(
                text(display_path(&self.export_dir()), 9.5, theme::MUTED)
                    .truncate()
                    .w_full()
                    .min_w_0()
                    .into_any_element(),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(choose_button)
                    .child(follow_button)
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
        let hints: [(&str, &str); 7] = [
            ("← →", "切换"),
            ("Space", "原图"),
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

    fn render_viewer(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(viewer) = self.viewer.as_ref() else {
            return div().into_any_element();
        };
        let zoom = viewer.zoom;
        let can_step = self.photos.len() > 1;
        let viewport = window.viewport_size();
        let (stage_w, stage_h) = stage_size(f32::from(viewport.width), f32::from(viewport.height));

        let back = viewer_button(
            "viewer-back",
            "← 返回装裱",
            "返回装裱",
            false,
            true,
            cx.listener(|this, _: &ClickEvent, window, cx| this.close_viewer(window, cx)),
        );
        let prev_button = viewer_button(
            "viewer-prev",
            "上一张",
            "原图上一张",
            false,
            can_step,
            cx.listener(|this, _: &ClickEvent, window, cx| this.viewer_step(-1, window, cx)),
        );
        let next_button = viewer_button(
            "viewer-next",
            "下一张",
            "原图下一张",
            false,
            can_step,
            cx.listener(|this, _: &ClickEvent, window, cx| this.viewer_step(1, window, cx)),
        );
        let mut zoom_buttons: Vec<AnyElement> = Vec::new();
        for preset in ViewerZoom::ALL {
            zoom_buttons.push(viewer_button(
                format!("viewer-zoom-{}", preset.slug()),
                preset.label(),
                format!("原图缩放 {}", preset.label()),
                zoom == preset,
                true,
                cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.set_viewer_zoom(preset, window, cx)
                }),
            ));
        }

        let mut detail_children: Vec<AnyElement> = Vec::new();
        detail_children.push(
            text(
                format!("{} × {}  ·  {}", viewer.orig_w, viewer.orig_h, zoom.label()),
                10.0,
                theme::MUTED,
            )
            .into_any_element(),
        );
        if viewer.loading {
            detail_children.push(
                text("正在解析原图…", 10.0, theme::ACCENT).into_any_element(),
            );
        }
        let info = div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .min_w_0()
            .child(
                text(viewer.file_name.clone(), 12.5, theme::INK)
                    .font_weight(FontWeight::MEDIUM)
                    .into_any_element(),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.))
                    .children(detail_children)
                    .into_any_element(),
            );

        let bar = div()
            .relative()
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
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.))
                    .child(back)
                    .child(div().w(px(1.)).h(px(18.)).bg(rgb(theme::LINE_STRONG)))
                    .child(info),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(24.))
                    .h_full()
                    .on_mouse_down(MouseButton::Left, drag_window),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(6.))
                    .child(prev_button)
                    .child(next_button)
                    .child(div().w(px(1.)).h(px(18.)).bg(rgb(theme::LINE_STRONG)))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(4.))
                            .children(zoom_buttons),
                    ),
            );

        let mut stage_children: Vec<AnyElement> = Vec::new();
        if let (Some(image), Some((disp_w, disp_h))) =
            (viewer.image.as_ref(), self.viewer_display_size(window))
        {
            let (pan_x, pan_y) = clamp_pan(viewer.pan_x, viewer.pan_y, disp_w, disp_h, stage_w, stage_h);
            let left = (stage_w - disp_w) * 0.5 + pan_x;
            let top = (stage_h - disp_h) * 0.5 + pan_y;
            stage_children.push(
                div()
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(disp_w))
                    .h(px(disp_h))
                    .bg(rgb(theme::PAPER))
                    .border_1()
                    .border_color(rgb(theme::PAPER_LINE))
                    .shadow(vec![
                        box_shadow(px(0.), px(2.), px(8.), px(0.), hsla(0., 0., 0., 0.22)),
                        box_shadow(px(0.), px(18.), px(44.), px(-8.), hsla(0., 0., 0., 0.32)),
                    ])
                    .child(
                        img(image.image.clone())
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .object_fit(ObjectFit::Fill),
                    )
                    .into_any_element(),
            );
        } else if let Some(err) = &viewer.error {
            stage_children.push(centered_viewer_note("无法打开原图", err));
        } else {
            stage_children.push(centered_viewer_note(
                "正在解析原图",
                &format!("{} · {} × {}", viewer.file_name, viewer.orig_w, viewer.orig_h),
            ));
        }

        let stage = div()
            .id("viewer-stage")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgb(theme::PAPER))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.focus_root(window, cx);
                    this.viewer_mouse_down(event, window, cx);
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                this.viewer_mouse_move(event, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| this.viewer_mouse_up(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _window, cx| this.viewer_mouse_up(cx)),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                this.viewer_scroll(event, window, cx);
            }))
            .children(stage_children)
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
                "← → 切换照片  ·  滚轮 / 拖动 平移  ·  双击 100% / 装裱  ·  Esc / Z / Space 关闭",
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

impl Render for PlatenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key_context = if self.viewer.is_some() {
            "PlatenViewer"
        } else if self.input_focused(window, cx) {
            "PlatenInput"
        } else {
            "Platen"
        };
        let key_context = KeyContext::parse(key_context).unwrap_or_default();

        let children: Vec<AnyElement> = if self.viewer.is_some() {
            vec![self.render_viewer(window, cx)]
        } else {
            let mut row: Vec<AnyElement> = Vec::new();
            if !self.focus_mode {
                row.push(self.render_filmstrip(cx));
            }
            row.push(self.render_canvas(window, cx));
            if !self.focus_mode {
                row.push(self.render_inspector(cx));
            }
            vec![
                self.render_titlebar(cx),
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .children(row)
                    .into_any_element(),
                self.render_statusbar(),
            ]
        };

        div()
            .id("platen-root")
            .key_context(key_context)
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
            .can_drop(|drag, _, _| drag.is::<ExternalPaths>())
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                let dropped = paths.paths().to_vec();
                if !dropped.is_empty() {
                    this.load_paths(dropped, cx);
                    this.focus_root(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevPhoto, window, cx| {
                if this.viewer.is_some() {
                    this.viewer_step(-1, window, cx);
                } else {
                    this.prev(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NextPhoto, window, cx| {
                if this.viewer.is_some() {
                    this.viewer_step(1, window, cx);
                } else {
                    this.next(cx);
                }
            }))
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
            .on_action(cx.listener(|this, _: &OpenPaths, _window, cx| this.open_any(cx)))
            .on_action(cx.listener(|this, _: &OpenPhotos, _window, cx| this.open_photos(cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, _window, cx| this.open_folder(cx)))
            .on_action(cx.listener(|this, _: &OpenViewer, window, cx| this.open_viewer(window, cx)))
            .on_action(cx.listener(|this, _: &ViewerClose, window, cx| this.close_viewer(window, cx)))
            .on_action(cx.listener(|this, _: &ViewerFramed, window, cx| {
                this.set_viewer_zoom(ViewerZoom::Framed, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ViewerZoom25, window, cx| {
                this.set_viewer_zoom(ViewerZoom::Pct25, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ViewerZoom50, window, cx| {
                this.set_viewer_zoom(ViewerZoom::Pct50, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ViewerZoom100, window, cx| {
                this.set_viewer_zoom(ViewerZoom::Pct100, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ViewerZoom200, window, cx| {
                this.set_viewer_zoom(ViewerZoom::Pct200, window, cx)
            }))
            .on_action(cx.listener(|this, _: &BlurInput, window, cx| this.focus_root(window, cx)))
            .on_action(cx.listener(|this, _: &InputEscape, window, cx| this.focus_root(window, cx)))
            .on_action(cx.listener(|_, _: &QuitApp, _window, cx| cx.quit()))
            .children(children)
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

fn clamp_chars(value: &str, max: usize) -> String {
    if value.chars().count() <= max {
        value.to_string()
    } else {
        value.chars().take(max).collect()
    }
}

/// Resolve picker/drop inputs (JPEG files and/or folders) into a sorted,
/// deduplicated photo list plus the folder exports should follow.
fn expand_paths(inputs: &[PathBuf]) -> Result<(Vec<PathBuf>, PathBuf), String> {
    if inputs.is_empty() {
        return Err("请选择照片或文件夹".into());
    }
    let mut collected: Vec<PathBuf> = Vec::new();
    for input in inputs {
        if input.is_dir() {
            let found = list_photos(input)
                .map_err(|e| format!("无法读取文件夹 {}：{e}", display_path(input)))?;
            collected.extend(found);
        } else if input.is_file() {
            if is_jpeg_name(input) {
                collected.push(input.clone());
            } else {
                return Err(format!("仅支持 JPEG 照片：{}", display_path(input)));
            }
        } else {
            return Err(format!("找不到文件或文件夹：{}", display_path(input)));
        }
    }
    let mut seen = std::collections::HashSet::new();
    let mut resolved: Vec<PathBuf> = Vec::new();
    for path in collected {
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        if seen.insert(canonical.clone()) {
            resolved.push(canonical);
        }
    }
    resolved.sort_by(|a, b| {
        let an = a.file_name().unwrap_or_default().to_string_lossy();
        let bn = b.file_name().unwrap_or_default().to_string_lossy();
        natural_cmp(&an, &bn).then_with(|| a.cmp(b))
    });
    let base = common_parent(&resolved).unwrap_or_else(|| {
        resolved
            .first()
            .and_then(|path| path.parent().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    });
    Ok((resolved, base))
}

/// Deepest directory containing every path; falls back to the first file's folder.
fn common_parent(paths: &[PathBuf]) -> Option<PathBuf> {
    let first = paths.first()?;
    let first_parent = first.parent()?;
    let parents: Vec<&Path> = paths.iter().filter_map(|path| path.parent()).collect();
    first_parent
        .ancestors()
        .filter(|candidate| !candidate.as_os_str().is_empty() && candidate.parent().is_some())
        .find(|candidate| parents.iter().all(|parent| parent.starts_with(candidate)))
        .map(Path::to_path_buf)
        .or_else(|| Some(first_parent.to_path_buf()))
}

fn text_field(state: &Entity<InputState>, label: &'static str) -> AnyElement {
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

fn choice_chip(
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
        .px(px(9.))
        .rounded(px(4.))
        .bg(if selected {
            rgb(theme::RAISED)
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if selected {
            rgb(theme::ACCENT)
        } else {
            rgb(theme::LINE_STRONG)
        })
        .cursor_pointer()
        .hover(move |s| if selected { s } else { s.bg(rgb(theme::ROW_HOVER)) })
        .on_click(on_click)
        .child(
            text(label, 10.0, if selected { theme::INK } else { theme::MUTED }).font_weight(
                if selected {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                },
            ),
        )
        .test_support()
        .into_any_element()
}

fn compact_button(
    id: &'static str,
    caption: &'static str,
    aria: &'static str,
    active: bool,
    enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let fg = if !enabled {
        theme::FAINT
    } else if active {
        theme::ACCENT
    } else {
        theme::INK_SOFT
    };
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(aria)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(5.))
        .bg(if active { rgb(theme::RAISED) } else { rgba(0x00000000) })
        .border_1()
        .border_color(if active {
            rgb(theme::ACCENT)
        } else {
            rgb(theme::LINE_STRONG)
        })
        .cursor_pointer()
        .hover(move |s| {
            if enabled && !active {
                s.bg(rgb(theme::ROW_HOVER))
            } else {
                s
            }
        })
        .on_click(move |event, window, cx| {
            if enabled {
                on_click(event, window, cx);
            }
        })
        .child(text(caption, 10.0, fg).font_weight(FontWeight::MEDIUM))
        .test_support()
        .into_any_element()
}

fn viewer_button(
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
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(aria)
        .flex()
        .flex_row()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(10.))
        .rounded(px(5.))
        .bg(if selected {
            rgb(theme::PAPER)
        } else {
            rgba(0x00000000)
        })
        .border_1()
        .border_color(if selected {
            rgb(theme::PAPER)
        } else {
            rgb(theme::LINE_STRONG)
        })
        .cursor_pointer()
        .hover(move |s| {
            if enabled && !selected {
                s.bg(rgb(theme::RAISED))
            } else {
                s
            }
        })
        .on_click(move |event, window, cx| {
            if enabled {
                on_click(event, window, cx);
            }
        })
        .child(text(caption, 10.5, fg).font_weight(if selected {
            FontWeight::MEDIUM
        } else {
            FontWeight::NORMAL
        }))
        .test_support()
        .into_any_element()
}

fn centered_viewer_note(title: &str, detail: &str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .px(px(24.))
        .child(serif(title, 17.0, theme::PAPER_INK))
        .child(text(detail, 11.0, theme::PAPER_INK_SOFT))
        .into_any_element()
}

fn render_image_from_bgra(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(width, height, bgra)?;
    let frame = ImageFrame::new(buffer);
    Some(Arc::new(RenderImage::new(smallvec::SmallVec::from_buf([
        frame,
    ]))))
}

fn render_image_from_rgb(img: &RgbImage) -> Option<Arc<RenderImage>> {
    render_image_from_bgra(img.width, img.height, img.to_bgra())
}

#[cfg(test)]
mod tests {
    use super::{clamp_chars, display_path_in, expand_paths};
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(tag: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "platen-{tag}-{}-{}-{nanos}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn display_path_is_home_relative_or_absolute() {
        let home = Some(Path::new("/Users/a"));
        assert_eq!(display_path_in(Path::new("/Users/a/Pictures/Platen Exports"), home), "~/Pictures/Platen Exports");
        assert_eq!(display_path_in(Path::new("/Users/a"), home), "~");
        assert_eq!(display_path_in(Path::new("/Users/ab/x"), home), "/Users/ab/x");
        assert_eq!(display_path_in(Path::new("/tmp/out"), home), "/tmp/out");
        assert_eq!(display_path_in(Path::new("/tmp/out"), None), "/tmp/out");
    }

    #[test]
    fn clamp_chars_counts_scalars_not_bytes() {
        assert_eq!(clamp_chars("冬日光影", 3), "冬日光");
        assert_eq!(clamp_chars("abc", 3), "abc");
        assert_eq!(clamp_chars("", 3), "");
    }

    #[test]
    fn expand_paths_accepts_single_jpeg_and_rejects_others() {
        let dir = temp_dir("single");
        let photo = dir.join("one.JPG");
        fs::write(&photo, b"not decoded here").unwrap();
        let note = dir.join("notes.txt");
        fs::write(&note, b"x").unwrap();
        let (paths, base) = expand_paths(std::slice::from_ref(&photo)).unwrap();
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].file_name().unwrap(), "one.JPG");
        assert_eq!(base, fs::canonicalize(&dir).unwrap());
        assert!(expand_paths(std::slice::from_ref(&note)).is_err());
        assert!(expand_paths(&[dir.join("missing.jpg")]).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn expand_paths_sorts_folder_naturally_and_deduplicates() {
        let dir = temp_dir("folder");
        for name in ["B10.JPG", "B2.jpg", "a.txt", ".hidden.jpg"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let (paths, base) = expand_paths(std::slice::from_ref(&dir)).unwrap();
        let names: Vec<String> = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["B2.jpg", "B10.JPG"]);
        assert_eq!(base, fs::canonicalize(&dir).unwrap());
        let extra = dir.join("A.jpg");
        fs::write(&extra, b"x").unwrap();
        let (paths, _) = expand_paths(&[dir.clone(), extra]).unwrap();
        assert_eq!(paths.len(), 3);
        let _ = fs::remove_dir_all(&dir);
    }
}
