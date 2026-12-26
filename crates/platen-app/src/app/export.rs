//! Export directory choice, single / batch export, cancellation and reveal.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui_kit::*;
use platen_core::{plan_jobs, render_file, run_batch_cancellable, BatchProgress, FrameOptions};

use super::{PlatenApp, ToastKind};
use crate::paths::{display_path, file_name};

/// Export subfolder used when no fixed directory is chosen.
pub const EXPORT_SUBDIR: &str = "Platen Exports";
pub(super) const QUALITY: u8 = 96;
/// How often the batch progress slot is drained into the UI.
const PROGRESS_TICK: Duration = Duration::from_millis(90);

/// Where exports go.
#[derive(Clone, Debug)]
pub enum ExportTarget {
    /// `--out <dir>` or a remembered directory: one fixed place for every project.
    Fixed(PathBuf),
    /// `<current folder>/Platen Exports`, following ⌘O.
    BesideFolder,
}

pub(super) enum ExportState {
    Idle,
    Running {
        done: usize,
        total: usize,
        label: String,
        started: Instant,
        /// Batch exports only; single exports finish in about a second.
        cancel: Option<Arc<AtomicBool>>,
    },
    Finished {
        ok: bool,
        message: String,
        /// Secondary line (timing / memory, or the first error).
        detail: Option<String>,
        /// File to select, or folder to open, in Finder.
        reveal: Option<Reveal>,
    },
}

#[derive(Clone)]
pub(super) enum Reveal {
    File(PathBuf),
    Folder(PathBuf),
}

/// A finished single-file export.
pub(super) struct SingleExport {
    pub(super) path: PathBuf,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) bytes: u64,
}

impl ExportState {
    pub(super) fn is_running(&self) -> bool {
        matches!(self, ExportState::Running { .. })
    }

    pub(super) fn is_cancelling(&self) -> bool {
        matches!(self, ExportState::Running { cancel: Some(flag), .. } if flag.load(Ordering::SeqCst))
    }
}

impl PlatenApp {
    pub(super) fn export_dir(&self) -> PathBuf {
        match &self.export_target {
            ExportTarget::Fixed(dir) => dir.clone(),
            ExportTarget::BesideFolder => self.folder.join(EXPORT_SUBDIR),
        }
    }

    fn save_export_dir(&mut self, label: String, cx: &mut Context<Self>) {
        let mut settings = self.settings.clone();
        settings.export_dir = match &self.export_target {
            ExportTarget::Fixed(dir) => Some(dir.clone()),
            ExportTarget::BesideFolder => None,
        };
        let saved = settings.save();
        self.settings = settings;
        match saved {
            Ok(()) => self.toast(label, ToastKind::Info, cx),
            Err(err) => self.toast(format!("{label}（设置未能保存：{err}）"), ToastKind::Error, cx),
        }
    }

    pub(super) fn choose_export_dir(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("选择导出目录".into()),
        });
        cx.spawn(async move |this, cx| match receiver.await {
            Ok(Ok(Some(mut paths))) => {
                if let Some(dir) = paths.pop() {
                    let _ = this.update_in(cx, |app, window, cx| {
                        let label = format!("导出目录已设为 {}", display_path(&dir));
                        app.export_target = ExportTarget::Fixed(dir);
                        app.save_export_dir(label, cx);
                        app.focus_root(window, cx);
                    });
                }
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

    pub(super) fn follow_project_export(&mut self, cx: &mut Context<Self>) {
        self.export_target = ExportTarget::BesideFolder;
        self.save_export_dir("导出将跟随当前项目文件夹".into(), cx);
    }

    /// Open the export directory in Finder (or say why not).
    pub(super) fn open_export_dir(&mut self, cx: &mut Context<Self>) {
        let dir = self.export_dir();
        if dir.is_dir() {
            cx.open_with_system(&dir);
        } else {
            self.toast(format!("导出目录尚未创建：{}", display_path(&dir)), ToastKind::Info, cx);
        }
    }

    pub(super) fn reveal_last_export(&mut self, cx: &mut Context<Self>) {
        let ExportState::Finished { reveal: Some(reveal), .. } = &self.export_state else {
            return;
        };
        match reveal.clone() {
            Reveal::File(path) if path.exists() => cx.reveal_path(&path),
            Reveal::Folder(dir) if dir.is_dir() => cx.open_with_system(&dir),
            _ => self.toast("导出的文件已不存在", ToastKind::Error, cx),
        }
    }

    /// One export spec per filmstrip photo, plate = position (input order of `plan_jobs`).
    fn export_specs(&self) -> Vec<(PathBuf, FrameOptions)> {
        (0..self.photos.len()).map(|idx| (self.photos[idx].path.clone(), self.frame_options(idx))).collect()
    }

    /// Shared guard: refuse while another export (even one whose UI moved on)
    /// is still writing.
    pub(super) fn can_start_export(&mut self, cx: &mut Context<Self>) -> bool {
        if self.photos.is_empty() || self.export_state.is_running() {
            return false;
        }
        if self.export_inflight.load(Ordering::SeqCst) {
            self.toast("上一个导出仍在收尾，请稍候…", ToastKind::Info, cx);
            return false;
        }
        true
    }

    /// ⌘E exports what the canvas shows: the light table or the framed photo.
    pub(super) fn start_export_current(&mut self, cx: &mut Context<Self>) {
        if self.lightbox.is_some() {
            return self.start_export_lightbox(cx);
        }
        if !self.can_start_export(cx) {
            return;
        }
        let idx = self.selected;
        let out_dir = self.export_dir();
        // Name it exactly as "导出全部" would, so `A.jpg` + `A.jpeg` exported
        // one by one get distinct files instead of overwriting each other.
        let Some(job) = plan_jobs(&self.export_specs(), &out_dir).into_iter().nth(idx) else {
            return;
        };
        self.run_single_export(self.photos[idx].file_name.clone(), cx, move || {
            let report = render_file(&job.input, &job.output, &job.options, QUALITY)?;
            Ok(SingleExport { width: report.output_width, height: report.output_height, bytes: report.output_bytes, path: job.output })
        });
    }

    /// Write one file in the background and report on it.
    pub(super) fn run_single_export(
        &mut self,
        label: String,
        cx: &mut Context<Self>,
        render: impl FnOnce() -> platen_core::Result<SingleExport> + Send + 'static,
    ) {
        let started = Instant::now();
        self.export_state = ExportState::Running { done: 0, total: 1, label, started, cancel: None };
        self.export_inflight.store(true, Ordering::SeqCst);
        let inflight = self.export_inflight.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { render() }).await;
            inflight.store(false, Ordering::SeqCst);
            let _ = this.update(cx, |app, cx| {
                app.export_state = match result {
                    Ok(done) => ExportState::Finished {
                        ok: true,
                        message: format!("已导出 {}", file_name(&done.path)),
                        detail: Some(format!(
                            "{} × {} · {:.1} MB · {:.2} s",
                            done.width,
                            done.height,
                            done.bytes as f64 / 1_048_576.0,
                            started.elapsed().as_secs_f64()
                        )),
                        reveal: Some(Reveal::File(done.path)),
                    },
                    Err(err) => ExportState::Finished {
                        ok: false,
                        message: "导出失败".into(),
                        detail: Some(err.to_string()),
                        reveal: None,
                    },
                };
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn start_export_all(&mut self, cx: &mut Context<Self>) {
        if !self.can_start_export(cx) {
            return;
        }
        if self.scanning {
            // `photos` is still a prefix: "all" would silently miss the rest.
            return self.toast("仍在读取照片，请稍候…", ToastKind::Info, cx);
        }
        let out_dir = self.export_dir();
        // Same collision rules as the CLI: `A.jpg` + `A.jpeg` would otherwise
        // map to one output file and two workers would write it concurrently.
        let jobs = plan_jobs(&self.export_specs(), &out_dir);
        let total = jobs.len();
        let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 6);
        let cancel = Arc::new(AtomicBool::new(false));
        self.export_state = ExportState::Running {
            done: 0,
            total,
            label: format!("共 {total} 张"),
            started: Instant::now(),
            cancel: Some(cancel.clone()),
        };
        self.export_inflight.store(true, Ordering::SeqCst);
        let inflight = self.export_inflight.clone();
        cx.notify();

        let slot: Arc<Mutex<Option<BatchProgress>>> = Arc::new(Mutex::new(None));
        let slot_cb = slot.clone();
        let out_dir_task = out_dir.clone();
        let batch = cx.background_spawn(async move {
            std::fs::create_dir_all(&out_dir_task).map_err(|e| e.to_string())?;
            let progress = move |p: BatchProgress| {
                if let Ok(mut guard) = slot_cb.lock() {
                    *guard = Some(p);
                }
            };
            run_batch_cancellable(jobs, QUALITY, threads, Some(progress), Some(&cancel)).map_err(|e| e.to_string())
        });

        cx.spawn(async move |this, cx| {
            let result = batch.await;
            inflight.store(false, Ordering::SeqCst);
            let _ = this.update(cx, |app, cx| {
                app.export_state = match result {
                    Ok(summary) => {
                        let message = if summary.cancelled > 0 {
                            format!("已取消 · 导出 {} / {} 张", summary.succeeded, summary.total)
                        } else if summary.failed > 0 {
                            format!("{} 张失败 · 导出 {} / {} 张", summary.failed, summary.succeeded, summary.total)
                        } else {
                            format!("已导出 {} 张", summary.succeeded)
                        };
                        let detail = match summary.errors.first() {
                            Some(first) => format!("{}：{}", file_name(std::path::Path::new(&first.input)), first.error),
                            None => format!(
                                "{:.2} s · {} 线程 · 峰值内存 {:.0} MB",
                                summary.wall_ms / 1000.0,
                                summary.workers,
                                summary.peak_rss_mb
                            ),
                        };
                        ExportState::Finished {
                            ok: summary.failed == 0,
                            message,
                            detail: Some(detail),
                            reveal: (summary.succeeded > 0).then(|| Reveal::Folder(out_dir.clone())),
                        }
                    }
                    Err(err) => ExportState::Finished {
                        ok: false,
                        message: "批量导出失败".into(),
                        detail: Some(err),
                        reveal: None,
                    },
                };
                cx.notify();
            });
        })
        .detach();

        // Foreground progress drainer: keeps the UI updated while the rayon
        // pool renders full-resolution sheets on background threads.
        cx.spawn(async move |this, cx| loop {
            let latest = slot.lock().ok().and_then(|mut guard| guard.take());
            let running = this
                .update(cx, |app, cx| {
                    if let (Some(p), ExportState::Running { done, total, label, .. }) = (&latest, &mut app.export_state) {
                        *done = p.done;
                        *total = p.total;
                        label.clone_from(&p.label);
                        cx.notify();
                    }
                    app.export_state.is_running()
                })
                .unwrap_or(false);
            if !running {
                break;
            }
            cx.background_executor().timer(PROGRESS_TICK).await;
        })
        .detach();
    }

    /// ⌘. / 取消: stop scheduling new photos; those already rendering finish.
    pub(super) fn cancel_export(&mut self, cx: &mut Context<Self>) {
        if let ExportState::Running { cancel: Some(flag), .. } = &self.export_state
            && !flag.swap(true, Ordering::SeqCst)
        {
            cx.notify();
        }
    }
}
