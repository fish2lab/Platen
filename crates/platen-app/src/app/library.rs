//! Opening photos, filmstrip thumbnails, selection and per-photo titles.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::*;
use platen_core::{render_thumbnail, Error as CoreError, PhotoSource};

use super::{PhotoEntry, PlatenApp, ToastKind};
use crate::paths::{display_path, expand_paths, file_name, Expanded};
use crate::widgets::render_image_from_rgb;

/// Concurrent filmstrip decodes. Each reads a whole JPEG (≈60 MB for 100 MP),
/// so a fixed pool keeps a 300-photo folder from fanning out across every
/// executor thread at once.
const THUMB_WORKERS: usize = 4;
/// Photos whose headers are read per background step; the filmstrip grows by
/// this many at a time.
const SCAN_CHUNK: usize = 16;

impl PlatenApp {
    /// Replace the filmstrip with the photos found in `inputs`. Listing and
    /// header reads run in the background; photos appear in order as they are
    /// read. The current photos stay until the first readable one arrives, so
    /// failures keep them and explain why in a toast (or in the empty canvas
    /// when nothing is loaded yet).
    pub(super) fn load_paths(&mut self, inputs: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_seq += 1;
        let seq = self.open_seq;
        cx.spawn_in(window, async move |this, cx| {
            let (inputs, expanded) = cx
                .background_spawn(async move {
                    let expanded = expand_paths(&inputs);
                    (inputs, expanded)
                })
                .await;
            let Expanded { photos, base } = match expanded {
                Ok(found) => found,
                Err(err) => {
                    let _ = this.update(cx, |app, cx| app.report_load_error(seq, err, None, cx));
                    return;
                }
            };
            let mut skipped: Vec<(String, String)> = Vec::new();
            for chunk in photos.chunks(SCAN_CHUNK) {
                let chunk = chunk.to_vec();
                let (entries, refused) = cx.background_spawn(async move { read_entries(chunk) }).await;
                skipped.extend(refused);
                let current = this
                    .update_in(cx, |app, window, cx| {
                        // A later open already replaced the photos.
                        if app.folder_seq > seq {
                            return false;
                        }
                        if !entries.is_empty() {
                            if app.folder_seq < seq {
                                app.begin_folder(seq, base.clone(), &inputs);
                            }
                            app.append_entries(entries, window, cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                if !current {
                    return;
                }
            }
            let _ = this.update(cx, |app, cx| app.finish_scan(seq, base, &skipped, cx));
        })
        .detach();
    }

    /// Switch to the folder of open request `seq`, dropping everything that
    /// belongs to the outgoing photos.
    fn begin_folder(&mut self, seq: u64, base: PathBuf, inputs: &[PathBuf]) {
        // Commit titles typed for the outgoing photos before they are replaced.
        self.persist();
        self.close_viewer_state();
        self.folder_seq = seq;
        self.scanning = true;
        self.bump_preview_seq();
        self.reset_lightbox();
        self.folder = base;
        self.photos.clear();
        self.thumb_next = 0;
        self.thumb_workers = 0;
        self.selected = 0;
        self.preview = None;
        self.optimistic = None;
        self.preview_loading = false;
        self.preview_error = None;
        self.base_cache.clear();
        self.strip_scroll = ScrollHandle::new();
        self.folder_error = None;
        // Absolute, so a later launch from another directory finds them.
        let mut next = self.settings.clone();
        next.recent_inputs =
            inputs.iter().map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())).collect();
        self.save_settings(next);
    }

    /// Append the next photos in filmstrip order. Existing indices (and with
    /// them plate numbers and the selection) never shift.
    fn append_entries(&mut self, mut entries: Vec<PhotoEntry>, window: &mut Window, cx: &mut Context<Self>) {
        for entry in &mut entries {
            entry.title = self.settings.title_for(&entry.path);
        }
        let first = self.photos.is_empty();
        self.photos.append(&mut entries);
        if first {
            self.sync_title_input(window, cx);
            self.request_preview(cx);
        }
        self.spawn_thumbnails(cx);
        cx.notify();
    }

    fn finish_scan(&mut self, seq: u64, base: PathBuf, skipped: &[(String, String)], cx: &mut Context<Self>) {
        if self.folder_seq != seq {
            let base_label = display_path(&base);
            let msg = match skipped.first() {
                Some((name, err)) => format!("{base_label} 里没有可读取的 JPEG 照片（{name}：{err}）"),
                None => format!("{base_label} 里没有 JPEG 照片"),
            };
            return self.report_load_error(seq, msg, Some(base), cx);
        }
        self.scanning = false;
        self.request_lightbox(cx);
        if let Some((name, err)) = skipped.first() {
            let more = if skipped.len() > 1 { format!(" 等 {} 张", skipped.len()) } else { String::new() };
            self.toast(format!("已跳过 {name}{more}：{err}"), ToastKind::Error, cx);
        }
        cx.notify();
    }

    fn report_load_error(&mut self, seq: u64, msg: String, base: Option<PathBuf>, cx: &mut Context<Self>) {
        if self.folder_seq > seq {
            return; // superseded by a later open
        }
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

    /// Top the thumbnail pool up to [`THUMB_WORKERS`]. Workers claim photos in
    /// filmstrip order and exit when they catch up with the header scan.
    fn spawn_thumbnails(&mut self, cx: &mut Context<Self>) {
        let folder_seq = self.folder_seq;
        while self.thumb_workers < THUMB_WORKERS {
            self.thumb_workers += 1;
            cx.spawn(async move |this, cx| {
                while let Ok(Some((idx, path))) = this.update(cx, |app, _| app.claim_thumbnail(folder_seq)) {
                    let thumb = cx
                        .background_spawn(async move {
                            let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                            let source = PhotoSource::from_bytes(&path, &bytes).map_err(|e| e.to_string())?;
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
                        let entry = &mut app.photos[idx];
                        entry.thumb = Some(image);
                        entry.thumb_rgb = Some(thumb_rgb);
                        // A thumbnail beats the mat-only placeholder for the first paint.
                        if app.selected == idx && app.cached_base(&app.photos[idx].path).is_none() {
                            app.refresh_optimistic(true);
                        }
                        cx.notify();
                    });
                }
            })
            .detach();
        }
    }

    /// Next photo without a thumbnail, or `None` to retire the calling worker.
    fn claim_thumbnail(&mut self, folder_seq: u64) -> Option<(usize, PathBuf)> {
        if self.folder_seq != folder_seq {
            return None; // the counters already belong to another folder
        }
        let idx = self.thumb_next;
        let Some(entry) = self.photos.get(idx) else {
            self.thumb_workers -= 1;
            return None;
        };
        self.thumb_next += 1;
        Some((idx, entry.path.clone()))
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

/// Read photo headers in order, separating files Platen cannot export from
/// the rest as `(file name, reason)`. Runs off the UI thread.
fn read_entries(paths: Vec<PathBuf>) -> (Vec<PhotoEntry>, Vec<(String, String)>) {
    let mut entries = Vec::with_capacity(paths.len());
    let mut refused = Vec::new();
    for path in paths {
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
                    title: String::new(),
                    format: None,
                    meta: src.metadata,
                    icc_desc,
                    has_icc: src.icc.is_some(),
                    thumb: None,
                    thumb_rgb: None,
                    path,
                });
            }
            Err(err) => refused.push((file_name(&path), load_reason(&err))),
        }
    }
    (entries, refused)
}

/// Short reason a photo could not be opened (the path is already shown).
fn load_reason(err: &CoreError) -> String {
    match err {
        CoreError::Unsupported { reason, .. } => format!("不支持 {reason}"),
        other => other.to_string(),
    }
}
