//! Opening photos, filmstrip thumbnails, selection and per-photo titles.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use gpui_kit::*;
use platen_core::{render_thumbnail, Error as CoreError, PhotoSource};

use super::{PhotoEntry, PlatenApp, ToastKind};
use crate::paths::{display_path, expand_paths, file_name};
use crate::widgets::render_image_from_rgb;

/// Concurrent filmstrip decodes. Each reads a whole JPEG (≈60 MB for 100 MP),
/// so a fixed pool keeps a 300-photo folder from fanning out across every
/// executor thread at once.
const THUMB_WORKERS: usize = 4;

impl PlatenApp {
    /// Replace the filmstrip with the photos found in `inputs`. Failures keep
    /// the current photos and explain why in a toast (or in the empty canvas
    /// when nothing is loaded yet).
    pub(super) fn load_paths(&mut self, inputs: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let expanded = match expand_paths(&inputs) {
            Ok(found) => found,
            Err(err) => return self.report_load_error(err, None, cx),
        };
        if expanded.photos.is_empty() {
            let msg = format!("{} 里没有 JPEG 照片", display_path(&expanded.base));
            return self.report_load_error(msg, Some(expanded.base), cx);
        }
        let mut entries = Vec::new();
        let mut skipped: Vec<(String, String)> = Vec::new();
        for path in expanded.photos {
            // `export_color` only inspects the header: CMYK, >8-bit and
            // unsupported ICC spaces are refused here rather than failing later
            // as a blank thumbnail and an export error.
            match PhotoSource::from_path(&path).and_then(|src| src.export_color().map(|_| src)) {
                Ok(src) => {
                    let icc_desc = src
                        .icc
                        .as_ref()
                        .map(|i| i.description().to_string())
                        .filter(|s| !s.trim().is_empty());
                    entries.push(PhotoEntry {
                        file_name: file_name(&path),
                        title: self.settings.title_for(&path),
                        meta: src.metadata,
                        icc_desc,
                        has_icc: src.icc.is_some(),
                        thumb: None,
                        thumb_rgb: None,
                        path,
                    });
                }
                Err(err) => skipped.push((file_name(&path), load_reason(&err))),
            }
        }
        if entries.is_empty() {
            let reason = skipped.first().map(|(name, err)| format!("（{name}：{err}）")).unwrap_or_default();
            let msg = format!("{} 里没有可读取的 JPEG 照片{reason}", display_path(&expanded.base));
            return self.report_load_error(msg, Some(expanded.base), cx);
        }

        // Commit titles typed for the outgoing photos before they are replaced.
        self.persist();
        self.close_viewer_state();
        self.folder_seq += 1;
        self.bump_preview_seq();
        self.folder = expanded.base;
        self.photos = entries;
        self.selected = 0;
        self.preview = None;
        self.optimistic = None;
        self.preview_loading = false;
        self.preview_error = None;
        self.base_cache.clear();
        self.strip_scroll = ScrollHandle::new();
        self.folder_error = None;
        // Absolute, so a later launch from another directory finds them.
        self.settings.recent_inputs =
            inputs.iter().map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())).collect();
        self.persist();
        self.sync_title_input(window, cx);
        if let Some((name, err)) = skipped.first() {
            let more = if skipped.len() > 1 { format!(" 等 {} 张", skipped.len()) } else { String::new() };
            self.toast(format!("已跳过 {name}{more}：{err}"), ToastKind::Error, cx);
        }
        self.spawn_thumbnails(cx);
        self.request_preview(cx);
        cx.notify();
    }

    fn report_load_error(&mut self, msg: String, base: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.photos.is_empty() {
            if let Some(base) = base {
                self.folder = base;
            }
            self.folder_error = Some(msg);
            cx.notify();
        } else {
            self.toast(msg, ToastKind::Error, cx);
        }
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
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(paths))) if !paths.is_empty() => {
                let _ = this.update_in(cx, |app, window, cx| {
                    app.close_viewer(window, cx);
                    app.load_paths(paths, window, cx);
                    app.focus_root(window, cx);
                });
            }
            Ok(Err(err)) => {
                let _ = this.update(cx, |app, cx| {
                    app.toast(format!("无法打开选择器：{err}"), ToastKind::Error, cx);
                });
            }
            _ => {}
        })
        .detach();
    }

    /// ⌘O: one panel that accepts JPEGs and folders.
    pub(super) fn open_any(&mut self, cx: &mut Context<Self>) {
        self.pick_paths(true, true, true, "选择照片或文件夹", cx);
    }

    pub(super) fn open_photos(&mut self, cx: &mut Context<Self>) {
        self.pick_paths(true, false, true, "选择 JPEG 照片", cx);
    }

    pub(super) fn open_folder(&mut self, cx: &mut Context<Self>) {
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
                        render_thumbnail(&bytes, source.icc.as_ref(), source.metadata.orientation)
                            .map_err(|e| e.to_string())
                    })
                    .await;
                let Some(thumb_rgb) = thumb.ok().map(Arc::new) else { continue };
                let Some(image) = render_image_from_rgb(&thumb_rgb) else { continue };
                let _ = this.update(cx, |app, cx| {
                    if app.folder_seq != folder_seq {
                        return;
                    }
                    let Some(entry) = app.photos.get_mut(idx).filter(|e| e.path == path) else {
                        return;
                    };
                    entry.thumb = Some(image);
                    entry.thumb_rgb = Some(thumb_rgb);
                    // A thumbnail beats the mat-only placeholder for the first paint.
                    if app.selected == idx && !app.base_cache.iter().any(|(p, _)| p == &path) {
                        app.refresh_optimistic(true);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    pub(super) fn select_index(&mut self, idx: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(last) = self.photos.len().checked_sub(1) else {
            return;
        };
        let idx = idx.min(last);
        if idx == self.selected {
            return;
        }
        self.selected = idx;
        self.preview_error = None;
        self.strip_scroll.scroll_to_item(idx);
        self.sync_title_input(window, cx);
        self.request_preview(cx);
        if self.viewer.is_some() {
            self.sync_viewer_photo(window, cx);
        }
        cx.notify();
    }

    /// Move the selection by `delta`, wrapping at both ends.
    pub(super) fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        let len = self.photos.len() as isize;
        if len <= 1 {
            return;
        }
        let idx = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.select_index(idx, window, cx);
    }

    /// Show the selected photo's own title in the title field.
    fn sync_title_input(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.photos.get(self.selected).map(|e| e.title.clone()).unwrap_or_default();
        if self.title_input.read(cx).value().as_ref() as &str != title.as_str() {
            self.title_input.update(cx, |state, cx| state.set_value(title, window, cx));
        }
    }
}

/// Short reason a photo could not be opened (the path is already shown).
fn load_reason(err: &CoreError) -> String {
    match err {
        CoreError::Unsupported { reason, .. } => format!("不支持 {reason}"),
        other => other.to_string(),
    }
}
