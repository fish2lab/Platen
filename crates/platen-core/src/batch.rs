use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::layout::FrameOptions;
use crate::render::{peak_rss_mb, render_file, RenderReport};
use crate::source::PhotoSource;

#[derive(Clone, Debug)]
pub struct BatchJob {
    pub input: PathBuf,
    pub output: PathBuf,
    pub options: FrameOptions,
}

#[derive(Clone, Debug)]
pub struct BatchProgress {
    pub done: usize,
    pub total: usize,
    pub label: String,
    pub ok: bool,
    pub elapsed_ms: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatchFailure {
    pub input: String,
    pub output: String,
    pub error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BatchSummary {
    pub total: usize,
    pub succeeded: usize,
    pub failed: usize,
    pub workers: usize,
    pub wall_ms: f64,
    pub peak_rss_mb: f64,
    pub output_bytes: u64,
    pub outputs: Vec<RenderReport>,
    pub errors: Vec<BatchFailure>,
}

/// Build one job per input × variant, resolving output file name collisions
/// deterministically (two input files with the same stem).
pub fn plan_jobs(inputs: &[PathBuf], out_dir: &Path, variants: &[FrameOptions], out_names: Option<&[String]>) -> Vec<BatchJob> {
    let mut jobs = Vec::new();
    let mut used: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (i, input) in inputs.iter().enumerate() {
        for opts in variants {
            let mut name = out_names.map(|n| n[i].clone()).unwrap_or_else(|| crate::render::output_file_name(input, opts));
            if variants.len() > 1 && out_names.is_none() {
                let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
                name = format!(
                    "{stem}__{}__{}{}.jpg",
                    opts.surface.slug(),
                    opts.style.slug(),
                    if opts.hairline { "" } else { "-plain" }
                );
            }
            // Disambiguate identical names (including across variants sharing the same slugs).
            let count = used.entry(name.clone()).or_insert(0);
            *count += 1;
            if *count > 1 && variants.len() == 1 {
                let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
                name = format!("{stem}-{}.jpg", *count);
            } else if *count > 1 {
                let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
                name = format!("{stem}__{}__{}{}.jpg", opts.surface.slug(), opts.style.slug(), if opts.hairline { "" } else { "-plain" });
                let c2 = used.entry(name.clone()).or_insert(0);
                *c2 += 1;
                if *c2 > 1 {
                    let stem = Path::new(&name).file_stem().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
                    name = format!("{stem}-{}.jpg", *c2);
                }
            }
            jobs.push(BatchJob { input: input.clone(), output: out_dir.join(name), options: opts.clone().sanitized() });
        }
    }
    jobs
}

/// Run full-resolution export jobs across a bounded rayon pool. Each job
/// decodes, composes and encodes independently, so memory is bounded by the
/// worker count rather than the batch size.
pub fn run_batch<F>(jobs: Vec<BatchJob>, quality: u8, threads: usize, progress: Option<F>) -> Result<BatchSummary>
where
    F: Fn(BatchProgress) + Sync,
{
    let t0 = Instant::now();
    let total = jobs.len();
    let workers = threads.max(1).min(total.max(1));
    if let Some(out_dir) = jobs.first().and_then(|j| j.output.parent()) {
        std::fs::create_dir_all(out_dir)?;
    }
    let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).thread_name(|i| format!("platen-export-{i}")).build().map_err(|e| crate::error::Error::InvalidInput(format!("thread pool: {e}")))?;
    let done = AtomicUsize::new(0);
    let results: Vec<(usize, BatchJob, Result<RenderReport>)> = pool.install(|| {
        jobs.into_par_iter().enumerate().map(|(ix, job)| {
            let label = job.input.file_name().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
            let res = render_file(&job.input, &job.output, &job.options, quality);
            let n = done.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(cb) = &progress {
                cb(BatchProgress { done: n, total, label, ok: res.is_ok(), elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0 });
            }
            (ix, job, res)
        }).collect()
    });
    let mut outputs = Vec::new();
    let mut errors = Vec::new();
    let mut output_bytes = 0u64;
    for (_, job, res) in results {
        match res {
            Ok(r) => {
                output_bytes += r.output_bytes;
                outputs.push(r);
            }
            Err(e) => errors.push(BatchFailure { input: job.input.display().to_string(), output: job.output.display().to_string(), error: e.to_string() }),
        }
    }
    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(BatchSummary {
        total,
        succeeded: outputs.len(),
        failed: errors.len(),
        workers,
        wall_ms,
        peak_rss_mb: peak_rss_mb(),
        output_bytes,
        outputs,
        errors,
    })
}

/// Inspect a folder quickly (header-only) to demonstrate import latency.
pub fn inspect_folder(dir: &Path) -> Result<Vec<PhotoSource>> {
    let files = crate::source::list_photos(dir)?;
    Ok(files.iter().filter_map(|p| PhotoSource::from_path(p).ok()).collect())
}
