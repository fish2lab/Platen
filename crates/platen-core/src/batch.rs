use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::layout::FrameOptions;
use crate::render::{peak_rss_mb, render_file, RenderReport};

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
    /// Jobs skipped because the batch was cancelled before they started.
    #[serde(default)]
    pub cancelled: usize,
    pub workers: usize,
    pub wall_ms: f64,
    pub peak_rss_mb: f64,
    pub output_bytes: u64,
    pub outputs: Vec<RenderReport>,
    pub errors: Vec<BatchFailure>,
}

/// Assign one output path per (input, options) pair inside `out_dir`.
///
/// Names follow [`output_file_name`](crate::render::output_file_name). Any
/// collision — two inputs sharing a stem, `A.jpg` + `A.jpeg`, or names that
/// differ only in case, which are the *same file* on macOS' default
/// case-insensitive APFS — gets the lowest free `-2`, `-3`, … suffix, and the
/// final name is registered so later jobs can never reuse it.
pub fn plan_jobs(specs: &[(PathBuf, FrameOptions)], out_dir: &Path) -> Vec<BatchJob> {
    let mut used: HashSet<String> = HashSet::new();
    specs
        .iter()
        .map(|(input, opts)| {
            let base = crate::render::output_file_name(input, opts);
            let mut name = base.clone();
            let mut n = 2usize;
            while !used.insert(name.to_lowercase()) {
                let path = Path::new(&base);
                let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("photo");
                let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("jpg");
                name = format!("{stem}-{n}.{ext}");
                n += 1;
            }
            BatchJob { input: input.clone(), output: out_dir.join(name), options: opts.clone().sanitized() }
        })
        .collect()
}

/// Cross every input with every variant (input-major), numbering plates by
/// input position from `first_plate` — the same rule the app's filmstrip uses.
pub fn variant_specs(inputs: &[PathBuf], variants: &[FrameOptions], first_plate: u32) -> Vec<(PathBuf, FrameOptions)> {
    inputs
        .iter()
        .enumerate()
        .flat_map(|(i, input)| {
            let plate = first_plate.max(1).saturating_add(i as u32);
            variants.iter().map(move |v| (input.clone(), v.clone().with_plate(plate)))
        })
        .collect()
}

/// Run full-resolution export jobs across a bounded rayon pool. Each job
/// decodes, composes and encodes independently, so memory is bounded by the
/// worker count rather than the batch size.
pub fn run_batch<F>(jobs: Vec<BatchJob>, quality: u8, threads: usize, progress: Option<F>) -> Result<BatchSummary>
where
    F: Fn(BatchProgress) + Sync,
{
    run_batch_cancellable(jobs, quality, threads, progress, None)
}

/// [`run_batch`] with a cancel flag. Jobs that have not started when the flag
/// is raised are skipped and counted in [`BatchSummary::cancelled`]; jobs
/// already rendering finish normally (each output is written atomically, so
/// nothing is left half-written).
pub fn run_batch_cancellable<F>(jobs: Vec<BatchJob>, quality: u8, threads: usize, progress: Option<F>, cancel: Option<&AtomicBool>) -> Result<BatchSummary>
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
    let results: Vec<(usize, BatchJob, Option<Result<RenderReport>>)> = pool.install(|| {
        jobs.into_par_iter().enumerate().map(|(ix, job)| {
            if cancel.is_some_and(|flag| flag.load(Ordering::SeqCst)) {
                return (ix, job, None);
            }
            let label = job.input.file_name().and_then(|s| s.to_str()).unwrap_or("photo").to_string();
            let res = render_file(&job.input, &job.output, &job.options, quality);
            let n = done.fetch_add(1, Ordering::SeqCst) + 1;
            if let Some(cb) = &progress {
                cb(BatchProgress { done: n, total, label, ok: res.is_ok(), elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0 });
            }
            (ix, job, Some(res))
        }).collect()
    });
    let mut outputs = Vec::new();
    let mut errors = Vec::new();
    let mut output_bytes = 0u64;
    let mut cancelled = 0usize;
    for (_, job, res) in results {
        match res {
            None => cancelled += 1,
            Some(Ok(r)) => {
                output_bytes += r.output_bytes;
                outputs.push(r);
            }
            Some(Err(e)) => errors.push(BatchFailure { input: job.input.display().to_string(), output: job.output.display().to_string(), error: e.to_string() }),
        }
    }
    let wall_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(BatchSummary {
        total,
        succeeded: outputs.len(),
        failed: errors.len(),
        cancelled,
        workers,
        wall_ms,
        peak_rss_mb: peak_rss_mb(),
        output_bytes,
        outputs,
        errors,
    })
}
