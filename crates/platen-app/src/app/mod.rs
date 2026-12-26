//! The Platen window: state, persistence and the root view. Behaviour is split
//! by concern into submodules that all extend [`PlatenApp`]:
//!
//! - `library`: opening photos, thumbnails, selection, per-photo titles
//! - `preview`: optimistic first paint and the 2000 px preview pipeline
//! - `export`: export directory, single / batch export, cancel and reveal
//! - `lightbox`: every photo on one light table, at one physical scale
//! - `viewer_mode`: the original-pixel viewer
//! - `chrome`: title bar, filmstrip, canvas, status bar and toasts
//! - `inspector`: the right-hand settings panel

mod chrome;
mod export;
mod inspector;
mod library;
mod lightbox;
mod preview;
mod viewer_mode;

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::input::{Escape as InputEscape, InputEvent, InputState};
use gpui_kit::*;
use platen_core::{
    FilmFormat, FrameOptions, FrameStyle, MatSurface, PhotoMetadata, RgbImage, Signature, SignaturePlatform, SignatureTone,
};

use crate::settings::{AppSettings, FramePrefs, MAX_HANDLE_CHARS, MAX_TITLE_CHARS};
use crate::theme;
use crate::viewer::{ViewerState, ViewerZoom};
use crate::{
    BlurInput, CancelExport, CycleStyle, ExitFocus, ExportAll, ExportCurrent, NextPhoto, OpenFolder, OpenPaths,
    OpenPhotos, OpenViewer, PrevPhoto, QuitApp, RevealExports, SetDarkroom, SetPaper, SetRag, ToggleCaption,
    ToggleFocus, ToggleHairline, ToggleLightbox, ViewerClose, ViewerFramed, ViewerZoom100, ViewerZoom200, ViewerZoom25, ViewerZoom50,
};

use export::{ExportState, ExportTarget};
use lightbox::LightboxState;

const TITLEBAR_H: f32 = 50.0;
const STATUS_H: f32 = 30.0;
const STRIP_W: f32 = 124.0;
const INSPECTOR_W: f32 = 304.0;
const CANVAS_PAD: f32 = 44.0;
/// How long a toast stays on screen.
const TOAST_MS: u64 = 4200;

struct PhotoEntry {
    path: PathBuf,
    file_name: String,
    meta: PhotoMetadata,
    icc_desc: Option<String>,
    has_icc: bool,
    thumb: Option<Arc<RenderImage>>,
    /// 256px sRGB pixels kept for instant optimistic previews.
    thumb_rgb: Option<Arc<RgbImage>>,
    /// Work title for this photo only (empty = none).
    title: String,
    /// Film chosen for the light table (none = by shape).
    format: Option<FilmFormat>,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum ToastKind {
    Info,
    Error,
}

struct Toast {
    text: String,
    kind: ToastKind,
    seq: u64,
}

pub struct PlatenApp {
    /// Project folder: exports follow it unless a fixed directory is chosen.
    folder: PathBuf,
    export_target: ExportTarget,
    photos: Vec<PhotoEntry>,
    selected: usize,

    // Frame choices shared by every photo.
    surface: MatSurface,
    style: FrameStyle,
    hairline: bool,
    caption: bool,
    signature_platform: Option<SignaturePlatform>,
    signature_handle: String,
    signature_tone: SignatureTone,

    focus_mode: bool,
    focus_handle: FocusHandle,
    strip_scroll: ScrollHandle,
    title_input: Entity<InputState>,
    handle_input: Entity<InputState>,

    // Preview pipeline.
    preview: Option<PreviewImage>,
    /// Synchronous 1200px sheet that gives every switch an immediate first paint.
    optimistic: Option<PreviewImage>,
    preview_seq: u64,
    /// Mirror of `preview_seq` readable from background tasks, so queued
    /// decodes for a superseded request bail out before reading the file.
    preview_latest: Arc<AtomicU64>,
    preview_loading: bool,
    preview_error: Option<String>,
    /// Bumped each time a final preview arrives so its fade-in animation restarts.
    preview_fade_seq: u64,
    base_cache: VecDeque<(PathBuf, Arc<RgbImage>)>,
    /// Bumped on every open request.
    open_seq: u64,
    /// The open request whose photos are shown; stale thumbnail/preview results
    /// and header scans of earlier requests are dropped.
    folder_seq: u64,
    /// The shown folder's headers are still being read, so `photos` is a prefix.
    scanning: bool,
    /// Next photo to thumbnail and workers alive, both for the shown folder.
    thumb_next: usize,
    thumb_workers: usize,

    // Export.
    export_state: ExportState,
    /// True while any export worker is still running; prevents overlapping
    /// batches from doubling peak memory.
    export_inflight: Arc<AtomicBool>,

    // Feedback.
    toast: Option<Toast>,
    toast_seq: u64,
    /// Shown in the empty canvas when nothing could be opened.
    folder_error: Option<String>,

    /// Present while the light table replaces the framed preview.
    lightbox: Option<LightboxState>,
    lightbox_seq: u64,
    lightbox_latest: Arc<AtomicU64>,

    viewer: Option<ViewerState>,
    viewer_seq: u64,
    viewer_latest: Arc<AtomicU64>,

    settings: AppSettings,
    _subscriptions: Vec<Subscription>,
}

impl PlatenApp {
    /// `inputs` are the photos / folders from the command line; `None` reopens
    /// the last session (or a sensible default folder).
    pub fn new(
        inputs: Option<Vec<PathBuf>>,
        cli_out: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut settings = AppSettings::load();
        settings.prune_missing_titles();
        // Precedence: --out > remembered directory > follow the project folder.
        let export_target = match cli_out.or_else(|| settings.export_dir.clone()) {
            Some(dir) => ExportTarget::Fixed(dir),
            None => ExportTarget::BesideFolder,
        };
        let frame = settings.frame.clone();
        let title_input = cx.new(|cx| InputState::new(window, cx).placeholder("未命名"));
        let handle_input = cx.new(|cx| {
            let mut state = InputState::new(window, cx).placeholder("用户名 / handle");
            state.set_value(frame.signature.handle.clone(), window, cx);
            state
        });
        let subscriptions = vec![
            cx.subscribe_in(&title_input, window, |this, _, event: &InputEvent, window, cx| {
                this.on_title_input(event, window, cx);
            }),
            cx.subscribe_in(&handle_input, window, |this, _, event: &InputEvent, window, cx| {
                this.on_handle_input(event, window, cx);
            }),
            // Text edits are committed on blur / Enter; quitting mid-edit must not lose them.
            cx.on_app_quit(|this, _cx| {
                this.persist();
                async {}
            }),
        ];
        let initial = inputs.unwrap_or_else(|| default_inputs(&settings));
        let mut this = Self {
            folder: initial.first().cloned().unwrap_or_else(|| PathBuf::from(".")),
            export_target,
            photos: Vec::new(),
            selected: 0,
            surface: frame.surface,
            style: frame.style,
            hairline: frame.hairline,
            caption: frame.caption,
            signature_platform: frame.signature.platform,
            signature_handle: frame.signature.handle,
            signature_tone: frame.signature.tone,
            focus_mode: false,
            focus_handle: cx.focus_handle(),
            strip_scroll: ScrollHandle::new(),
            title_input,
            handle_input,
            preview: None,
            optimistic: None,
            preview_seq: 0,
            preview_latest: Arc::new(AtomicU64::new(0)),
            preview_loading: false,
            preview_error: None,
            preview_fade_seq: 0,
            base_cache: VecDeque::new(),
            open_seq: 0,
            folder_seq: 0,
            scanning: false,
            thumb_next: 0,
            thumb_workers: 0,
            export_state: ExportState::Idle,
            export_inflight: Arc::new(AtomicBool::new(false)),
            toast: None,
            toast_seq: 0,
            folder_error: None,
            lightbox: None,
            lightbox_seq: 0,
            lightbox_latest: Arc::new(AtomicU64::new(0)),
            viewer: None,
            viewer_seq: 0,
            viewer_latest: Arc::new(AtomicU64::new(0)),
            settings,
            _subscriptions: subscriptions,
        };
        this.load_paths(initial, window, cx);
        this.focus_handle.focus(window, cx);
        this
    }

    fn frame_options(&self, idx: usize) -> FrameOptions {
        let title = self.photos.get(idx).map(|e| e.title.trim()).filter(|t| !t.is_empty());
        let signature = Signature {
            platform: self.signature_platform,
            handle: self.signature_handle.clone(),
            tone: self.signature_tone,
        };
        FrameOptions {
            surface: self.surface,
            style: self.style,
            hairline: self.hairline,
            caption: self.caption,
            plate: (idx + 1) as u32,
            title: title.map(str::to_string),
            signature: Some(signature),
        }
        .sanitized()
    }

    fn frame_prefs(&self) -> FramePrefs {
        FramePrefs {
            surface: self.surface,
            style: self.style,
            hairline: self.hairline,
            caption: self.caption,
            signature: Signature {
                platform: self.signature_platform,
                handle: self.signature_handle.trim().to_string(),
                tone: self.signature_tone,
            },
        }
    }

    /// Write frame choices and titles to disk when they changed.
    fn persist(&mut self) {
        let mut next = self.settings.clone();
        next.frame = self.frame_prefs();
        for entry in &self.photos {
            next.set_title(&entry.path, &entry.title);
        }
        self.save_settings(next);
    }

    /// Adopt `next` and write it to disk if it differs from the current settings.
    fn save_settings(&mut self, next: AppSettings) {
        if next == self.settings {
            return;
        }
        let result = next.save();
        self.settings = next;
        if let Err(err) = result {
            self.show_toast(format!("设置未能保存：{err}"), ToastKind::Error);
        }
    }

    /// Apply a change to shared frame options, refresh the preview if the
    /// rendered sheet would differ, and remember the choice.
    fn update_frame(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let before = self.photos.get(self.selected).map(|_| self.frame_options(self.selected));
        change(self);
        let after = self.photos.get(self.selected).map(|_| self.frame_options(self.selected));
        if before.is_some() && before != after {
            self.preview_error = None;
            self.request_preview(cx);
        }
        cx.notify();
    }

    fn set_surface(&mut self, surface: MatSurface, cx: &mut Context<Self>) {
        self.update_frame(cx, |this| this.surface = surface);
        self.persist();
    }

    fn set_style(&mut self, style: FrameStyle, cx: &mut Context<Self>) {
        self.update_frame(cx, |this| this.style = style);
        self.persist();
    }

    fn cycle_style(&mut self, cx: &mut Context<Self>) {
        let all = FrameStyle::ALL;
        let current = all.iter().position(|s| *s == self.style).unwrap_or(0);
        self.set_style(all[(current + 1) % all.len()], cx);
    }

    fn toggle_hairline(&mut self, cx: &mut Context<Self>) {
        self.update_frame(cx, |this| this.hairline = !this.hairline);
        self.persist();
    }

    fn toggle_caption(&mut self, cx: &mut Context<Self>) {
        self.update_frame(cx, |this| this.caption = !this.caption);
        self.persist();
    }

    fn set_signature_platform(&mut self, platform: Option<SignaturePlatform>, cx: &mut Context<Self>) {
        self.update_frame(cx, |this| this.signature_platform = platform);
        self.persist();
    }

    fn set_signature_tone(&mut self, tone: SignatureTone, cx: &mut Context<Self>) {
        self.update_frame(cx, |this| this.signature_tone = tone);
        self.persist();
    }

    fn on_title_input(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let value = clamped_input(&self.title_input, MAX_TITLE_CHARS, window, cx);
                self.update_frame(cx, |this| {
                    if let Some(entry) = this.photos.get_mut(this.selected) {
                        entry.title = value;
                    }
                });
            }
            InputEvent::PressEnter { .. } => self.focus_root(window, cx),
            InputEvent::Blur => {
                self.persist();
                cx.notify();
            }
            InputEvent::Focus => cx.notify(),
        }
    }

    fn on_handle_input(&mut self, event: &InputEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            InputEvent::Change => {
                let value = clamped_input(&self.handle_input, MAX_HANDLE_CHARS, window, cx);
                self.update_frame(cx, |this| this.signature_handle = value);
            }
            InputEvent::PressEnter { .. } => self.focus_root(window, cx),
            InputEvent::Blur => {
                self.persist();
                cx.notify();
            }
            InputEvent::Focus => cx.notify(),
        }
    }

    fn focus_root(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window, cx);
        cx.notify();
    }

    fn input_focused(&self, window: &Window, cx: &App) -> bool {
        self.title_input.read(cx).focus_handle(cx).is_focused(window)
            || self.handle_input.read(cx).focus_handle(cx).is_focused(window)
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

    /// Transient message above the status bar; replaces any visible toast.
    fn show_toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        self.toast_seq += 1;
        self.toast = Some(Toast { text: text.into(), kind, seq: self.toast_seq });
    }

    /// [`show_toast`](Self::show_toast) plus the timer that hides it.
    fn toast(&mut self, text: impl Into<String>, kind: ToastKind, cx: &mut Context<Self>) {
        self.show_toast(text, kind);
        let seq = self.toast_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(TOAST_MS)).await;
            let _ = this.update(cx, |app, cx| {
                if app.toast.as_ref().is_some_and(|t| t.seq == seq) {
                    app.toast = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn dismiss_toast(&mut self, cx: &mut Context<Self>) {
        if self.toast.take().is_some() {
            cx.notify();
        }
    }

    /// Area available to the framed sheet inside the canvas.
    fn canvas_avail(&self, window: &Window) -> (f32, f32) {
        let viewport = window.viewport_size();
        let side = if self.focus_mode { 0.0 } else { STRIP_W + INSPECTOR_W };
        let avail_w = (f32::from(viewport.width) - side - CANVAS_PAD * 2.0).max(120.0);
        let avail_h = (f32::from(viewport.height) - TITLEBAR_H - STATUS_H - CANVAS_PAD * 2.0).max(120.0);
        (avail_w, avail_h)
    }
}

/// Read an input's value, truncating it in place when it exceeds `max` chars.
fn clamped_input(input: &Entity<InputState>, max: usize, window: &mut Window, cx: &mut Context<PlatenApp>) -> String {
    let raw = input.read(cx).value().to_string();
    let clamped = crate::paths::clamp_chars(&raw, max);
    if clamped != raw {
        let value = clamped.clone();
        input.update(cx, |state, cx| state.set_value(value, window, cx));
    }
    clamped
}

/// What to open when launched without paths: `./test` during development,
/// then the last session, then Pictures (Finder launch, cwd `/`) or the cwd.
fn default_inputs(settings: &AppSettings) -> Vec<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let dev = cwd.join("test");
    if dev.is_dir() {
        return vec![dev];
    }
    if let Some(recent) = settings.existing_recent_inputs() {
        return recent;
    }
    if cwd.parent().is_none()
        && let Some(home) = std::env::var_os("HOME").map(PathBuf::from)
    {
        let pictures = home.join("Pictures");
        return vec![if pictures.is_dir() { pictures } else { home }];
    }
    vec![cwd]
}

impl Render for PlatenApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let key_context = if self.viewer.is_some() {
            "PlatenViewer"
        } else if self.input_focused(window, cx) {
            "PlatenInput"
        } else if self.lightbox.is_some() {
            "PlatenLightbox"
        } else {
            "Platen"
        };
        let key_context = KeyContext::parse(key_context).unwrap_or_default();

        let mut children: Vec<AnyElement> = if self.viewer.is_some() {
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
                div().flex_1().min_h_0().w_full().flex().flex_row().children(row).into_any_element(),
                self.render_statusbar(),
            ]
        };
        if let Some(toast) = self.render_toast(cx) {
            children.push(toast);
        }

        div()
            .id("platen-root")
            .key_context(key_context)
            .track_focus(&self.focus_handle)
            .relative()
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
                    this.close_viewer(window, cx);
                    this.load_paths(dropped, window, cx);
                    this.focus_root(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevPhoto, window, cx| this.step(-1, window, cx)))
            .on_action(cx.listener(|this, _: &NextPhoto, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &SetPaper, _, cx| this.set_surface(MatSurface::ArchivalPaper, cx)))
            .on_action(cx.listener(|this, _: &SetRag, _, cx| this.set_surface(MatSurface::CottonRag, cx)))
            .on_action(cx.listener(|this, _: &SetDarkroom, _, cx| this.set_surface(MatSurface::DarkroomCharcoal, cx)))
            .on_action(cx.listener(|this, _: &CycleStyle, _, cx| this.cycle_style(cx)))
            .on_action(cx.listener(|this, _: &ToggleHairline, _, cx| this.toggle_hairline(cx)))
            .on_action(cx.listener(|this, _: &ToggleCaption, _, cx| this.toggle_caption(cx)))
            .on_action(cx.listener(|this, _: &ToggleLightbox, _, cx| this.toggle_lightbox(cx)))
            .on_action(cx.listener(|this, _: &ToggleFocus, _, cx| this.toggle_focus(cx)))
            .on_action(cx.listener(|this, _: &ExitFocus, _, cx| {
                if this.toast.is_some() && !this.focus_mode {
                    this.dismiss_toast(cx);
                } else {
                    this.exit_focus(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ExportCurrent, _, cx| this.start_export_current(cx)))
            .on_action(cx.listener(|this, _: &ExportAll, _, cx| this.start_export_all(cx)))
            .on_action(cx.listener(|this, _: &CancelExport, _, cx| this.cancel_export(cx)))
            .on_action(cx.listener(|this, _: &RevealExports, _, cx| this.open_export_dir(cx)))
            .on_action(cx.listener(|this, _: &OpenPaths, _, cx| this.open_any(cx)))
            .on_action(cx.listener(|this, _: &OpenPhotos, _, cx| this.open_photos(cx)))
            .on_action(cx.listener(|this, _: &OpenFolder, _, cx| this.open_folder(cx)))
            .on_action(cx.listener(|this, _: &OpenViewer, window, cx| this.open_viewer(window, cx)))
            .on_action(cx.listener(|this, _: &ViewerClose, window, cx| this.close_viewer(window, cx)))
            .on_action(cx.listener(|this, _: &ViewerFramed, window, cx| this.set_viewer_zoom(ViewerZoom::Framed, window, cx)))
            .on_action(cx.listener(|this, _: &ViewerZoom25, window, cx| this.set_viewer_zoom(ViewerZoom::Pct25, window, cx)))
            .on_action(cx.listener(|this, _: &ViewerZoom50, window, cx| this.set_viewer_zoom(ViewerZoom::Pct50, window, cx)))
            .on_action(cx.listener(|this, _: &ViewerZoom100, window, cx| this.set_viewer_zoom(ViewerZoom::Pct100, window, cx)))
            .on_action(cx.listener(|this, _: &ViewerZoom200, window, cx| this.set_viewer_zoom(ViewerZoom::Pct200, window, cx)))
            .on_action(cx.listener(|this, _: &BlurInput, window, cx| this.focus_root(window, cx)))
            .on_action(cx.listener(|this, _: &InputEscape, window, cx| this.focus_root(window, cx)))
            .on_action(cx.listener(|_, _: &QuitApp, _, cx| cx.quit()))
            .children(children)
    }
}
