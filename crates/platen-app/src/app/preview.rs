//! Preview pipeline: a synchronous 1200 px first paint for every change, then
//! the 2000 px sheet from a cached 2400 px DCT-scaled base, which fades in.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use gpui_kit::*;
use platen_core::{
    display_image_from_bytes, render_placeholder_preview, render_preview, PhotoSource, RgbImage,
    DISPLAY_BASE_LONG_EDGE, PREVIEW_SHEET_WIDTH,
};

use super::{PlatenApp, PreviewImage, PreviewKey};
use crate::widgets::render_image_from_rgb;

/// Decoded bases kept for instant re-composition (≈17 MB each).
const BASE_CACHE_CAP: usize = 3;
/// Width of the synchronous first-paint sheet shown while the 2000px preview renders.
const OPTIMISTIC_SHEET_WIDTH: u32 = 1200;

const SUPERSEDED: &str = "superseded";

impl PlatenApp {
    /// Invalidate every in-flight preview request; returns the new sequence.
    pub(super) fn bump_preview_seq(&mut self) -> u64 {
        self.preview_seq += 1;
        self.preview_latest.store(self.preview_seq, Ordering::SeqCst);
        self.preview_seq
    }

    pub(super) fn preview_key(&self, idx: usize) -> Option<PreviewKey> {
        let entry = self.photos.get(idx)?;
        Some(PreviewKey { path: entry.path.clone(), opts: self.frame_options(idx) })
    }

    pub(super) fn cached_base(&self, path: &PathBuf) -> Option<Arc<RgbImage>> {
        self.base_cache.iter().find(|(p, _)| p == path).map(|(_, b)| b.clone())
    }

    fn cache_base(&mut self, path: PathBuf, base: Arc<RgbImage>) {
        self.base_cache.retain(|(p, _)| p != &path);
        self.base_cache.push_back((path, base));
        while self.base_cache.len() > BASE_CACHE_CAP {
            self.base_cache.pop_front();
        }
    }

    /// Render the immediate first-paint sheet for the current selection and
    /// options: cached 2400px base → thumbnail → mat-only placeholder.
    pub(super) fn refresh_optimistic(&mut self, force: bool) {
        let Some(key) = self.preview_key(self.selected) else {
            self.optimistic = None;
            return;
        };
        if !force && self.optimistic.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        let entry = &self.photos[self.selected];
        let sheet = match (self.cached_base(&entry.path), entry.thumb_rgb.as_ref()) {
            (Some(base), _) => render_preview(&base, &entry.meta, &key.opts, OPTIMISTIC_SHEET_WIDTH),
            (None, Some(thumb)) => render_preview(thumb, &entry.meta, &key.opts, OPTIMISTIC_SHEET_WIDTH),
            (None, None) => render_placeholder_preview(&entry.meta, &key.opts, OPTIMISTIC_SHEET_WIDTH),
        };
        self.optimistic = sheet.ok().and_then(|sheet| {
            render_image_from_rgb(&sheet).map(|image| PreviewImage {
                image,
                width: sheet.width,
                height: sheet.height,
                key,
            })
        });
    }

    pub(super) fn request_preview(&mut self, cx: &mut Context<Self>) {
        let Some(key) = self.preview_key(self.selected) else {
            self.preview = None;
            self.optimistic = None;
            return;
        };
        if self.preview.as_ref().is_some_and(|p| p.key == key) {
            // The displayed preview already matches: invalidate any in-flight
            // request so a stale sheet cannot overwrite it when it resolves.
            self.bump_preview_seq();
            self.preview_loading = false;
            self.preview_error = None;
            self.refresh_optimistic(false);
            return;
        }
        let seq = self.bump_preview_seq();
        let latest = self.preview_latest.clone();
        let folder_seq = self.folder_seq;
        self.preview_loading = true;
        self.preview_error = None;
        self.refresh_optimistic(false);
        let meta = self.photos[self.selected].meta.clone();
        let cached = self.cached_base(&key.path);
        let key_for_task = key.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let current = || latest.load(Ordering::SeqCst) == seq;
                    if !current() {
                        return Err(SUPERSEDED.to_string());
                    }
                    let (base, fresh) = match cached {
                        Some(base) => (base, false),
                        None => {
                            let path = &key_for_task.path;
                            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
                            let source = PhotoSource::from_bytes(path, &bytes).map_err(|e| e.to_string())?;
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
                    if !current() {
                        // Still worth caching: the user may come straight back.
                        return Ok((None, fresh.then_some(base), key_for_task));
                    }
                    let sheet = render_preview(&base, &meta, &key_for_task.opts, PREVIEW_SHEET_WIDTH)
                        .map_err(|e| e.to_string())?;
                    Ok::<_, String>((Some(sheet), fresh.then_some(base), key_for_task))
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
                        let Some(sheet) = sheet.filter(|_| app.preview_seq == seq) else {
                            return;
                        };
                        app.preview_loading = false;
                        if let Some(image) = render_image_from_rgb(&sheet) {
                            app.preview = Some(PreviewImage { image, width: sheet.width, height: sheet.height, key });
                            app.preview_fade_seq += 1;
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        if app.preview_seq != seq || err == SUPERSEDED {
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
}
