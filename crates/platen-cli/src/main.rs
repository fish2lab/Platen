use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use platen_core::batch::{plan_jobs, run_batch, variant_specs};
use platen_core::image::{encode_jpeg, RgbImage};
use platen_core::preview::{display_image_from_bytes, render_preview, render_thumbnail, DISPLAY_BASE_LONG_EDGE, PREVIEW_SHEET_WIDTH};
use platen_core::render::{render_file, write_atomic};
use platen_core::source::{list_photos, natural_cmp, PhotoSource};
use platen_core::verify::verify_export;
use platen_core::{render_lightbox, verify_lightbox, FilmFormat, LIGHTBOX_EXPORT_WIDTH};
use platen_core::{FrameOptions, FrameStyle, MatSurface, Signature, SignaturePlatform, SignatureTone};
use rayon::prelude::*;
use serde_json::json;

#[derive(Parser)]
#[command(name = "platen", version, about = "Platen — gallery mat framing & colophon engine (CLI validation lever)")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum SurfaceArg {
    Paper,
    Rag,
    Darkroom,
}

impl SurfaceArg {
    fn to_surface(self) -> MatSurface {
        match self {
            SurfaceArg::Paper => MatSurface::ArchivalPaper,
            SurfaceArg::Rag => MatSurface::CottonRag,
            SurfaceArg::Darkroom => MatSurface::DarkroomCharcoal,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum StyleArg {
    Colophon,
    Folio,
    Museum,
}

impl StyleArg {
    fn to_style(self) -> FrameStyle {
        match self {
            StyleArg::Colophon => FrameStyle::Colophon,
            StyleArg::Folio => FrameStyle::Folio,
            StyleArg::Museum => FrameStyle::Museum,
        }
    }
}

#[derive(clap::Args, Clone, Debug, Default)]
struct ContentArgs {
    /// Work title rendered as a serif line on the mat.
    #[arg(long)]
    title: Option<String>,
    /// Signature platform mark: x, bilibili, github, qq, instagram, weibo, youtube.
    #[arg(long)]
    social: Option<String>,
    /// Signature handle / username rendered next to the mark.
    #[arg(long)]
    handle: Option<String>,
    /// Signature ink: auto (follows mat ink), black or white.
    #[arg(long)]
    sig_tone: Option<String>,
}

fn apply_content(mut opts: FrameOptions, content: &ContentArgs) -> Result<FrameOptions> {
    if let Some(title) = &content.title {
        opts = opts.with_title(title);
    }
    let platform = match &content.social {
        Some(s) => Some(
            SignaturePlatform::from_slug(s)
                .with_context(|| format!("unknown social platform '{s}' (expected x, bilibili, github, qq, instagram, weibo or youtube)"))?,
        ),
        None => None,
    };
    let tone = match &content.sig_tone {
        Some(s) => SignatureTone::from_slug(s).with_context(|| format!("unknown signature tone '{s}' (expected auto, black or white)"))?,
        None => SignatureTone::Auto,
    };
    let handle = content.handle.clone().unwrap_or_default();
    if (platform.is_some() || !handle.trim().is_empty()) && (content.social.is_some() || content.handle.is_some() || content.sig_tone.is_some()) {
        opts = opts.with_signature(Some(Signature::new(platform, handle).with_tone(tone)));
    }
    Ok(opts.sanitized())
}

#[derive(Subcommand)]
enum Command {
    /// Inspect EXIF, Fujifilm MakerNotes, dimensions and ICC of JPEG files.
    Inspect {
        paths: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Render a reduced sRGB preview using the exact export layout engine.
    Preview {
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long, value_enum, default_value = "paper")]
        surface: SurfaceArg,
        #[arg(long, value_enum, default_value = "colophon")]
        style: StyleArg,
        #[arg(long)]
        no_hairline: bool,
        #[arg(long)]
        no_caption: bool,
        #[arg(long, default_value_t = 1)]
        plate: u32,
        #[arg(long, default_value_t = PREVIEW_SHEET_WIDTH, value_parser = clap::value_parser!(u32).range(2..=32768))]
        width: u32,
        #[arg(long, default_value_t = 95, value_parser = clap::value_parser!(u8).range(1..=100))]
        quality: u8,
        #[command(flatten)]
        content: ContentArgs,
    },
    /// Render one full-resolution framed export.
    Render {
        input: PathBuf,
        #[arg(short, long)]
        output: PathBuf,
        #[arg(long, value_enum, default_value = "paper")]
        surface: SurfaceArg,
        #[arg(long, value_enum, default_value = "colophon")]
        style: StyleArg,
        #[arg(long)]
        no_hairline: bool,
        #[arg(long)]
        no_caption: bool,
        #[arg(long, default_value_t = 1)]
        plate: u32,
        #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u8).range(1..=100))]
        quality: u8,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        content: ContentArgs,
    },
    /// Batch export every JPEG in the given files/folders with a bounded worker pool.
    Batch {
        inputs: Vec<PathBuf>,
        #[arg(short, long)]
        out_dir: PathBuf,
        #[arg(long, value_enum, default_value = "paper")]
        surface: SurfaceArg,
        #[arg(long, value_enum, default_value = "colophon")]
        style: StyleArg,
        #[arg(long)]
        all_surfaces: bool,
        #[arg(long)]
        all_styles: bool,
        #[arg(long)]
        no_hairline: bool,
        #[arg(long)]
        no_caption: bool,
        /// Plate number of the first input; later inputs count up in natural
        /// file order, like the app's filmstrip.
        #[arg(long, default_value_t = 1)]
        plate: u32,
        #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u8).range(1..=100))]
        quality: u8,
        #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=64))]
        jobs: Option<usize>,
        #[arg(long)]
        manifest: Option<PathBuf>,
        #[arg(long)]
        quiet: bool,
        #[command(flatten)]
        content: ContentArgs,
    },
    /// Verify ICC bytes, EXIF fields, dimension tags (and optionally photo pixels).
    Verify {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, value_enum, default_value = "paper")]
        surface: SurfaceArg,
        #[arg(long, value_enum, default_value = "colophon")]
        style: StyleArg,
        #[arg(long)]
        no_hairline: bool,
        #[arg(long)]
        no_caption: bool,
        #[arg(long, default_value_t = 1)]
        plate: u32,
        #[arg(long)]
        pixels: bool,
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        content: ContentArgs,
    },
    /// Lay many photos on one light table, each on its film format, all at one
    /// scale in millimetres.
    Lightbox {
        inputs: Vec<PathBuf>,
        #[arg(short, long)]
        output: PathBuf,
        /// Film for one photo, e.g. `cat.jpg=4x5` (135, 645, 66, 67, 69, 4x5);
        /// repeatable. Other photos get the format of their shape.
        #[arg(long = "format", value_name = "FILE=FORMAT")]
        formats: Vec<String>,
        /// Shape of the table.
        #[arg(long, default_value = "16:9", value_parser = parse_aspect)]
        aspect: f32,
        #[arg(long, default_value_t = LIGHTBOX_EXPORT_WIDTH, value_parser = clap::value_parser!(u32).range(640..=32768))]
        width: u32,
        #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u8).range(1..=100))]
        quality: u8,
        /// Read the result back and compare every picture with its source.
        #[arg(long)]
        verify: bool,
        #[arg(long)]
        json: bool,
    },
    /// Measure import, preview, single 100MP export and batch export performance.
    Bench {
        dir: PathBuf,
        #[arg(long, default_value_t = 96, value_parser = clap::value_parser!(u8).range(1..=100))]
        quality: u8,
        #[arg(long, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..=64))]
        jobs: Option<usize>,
        #[arg(long)]
        out_dir: Option<PathBuf>,
        #[arg(long, value_enum, default_value = "paper")]
        surface: SurfaceArg,
        #[arg(long, value_enum, default_value = "colophon")]
        style: StyleArg,
        #[arg(long)]
        json: bool,
    },
}

fn base_options(surface: SurfaceArg, style: StyleArg, no_hairline: bool, no_caption: bool, plate: u32, content: &ContentArgs) -> Result<FrameOptions> {
    let opts = FrameOptions::new()
        .with_surface(surface.to_surface())
        .with_style(style.to_style())
        .with_hairline(!no_hairline)
        .with_caption(!no_caption)
        .with_plate(plate);
    apply_content(opts, content)
}

fn expand_inputs(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut seen = HashSet::new();
    for path in inputs {
        if path.is_dir() {
            files.extend(list_photos(path)?);
        } else if path.is_file() {
            files.push(path.clone());
        } else {
            bail!("input not found: {}", path.display());
        }
    }
    // Deduplicate, then keep the same natural file ordering the app filmstrip uses.
    files.retain(|p| seen.insert(std::fs::canonicalize(p).unwrap_or_else(|_| p.clone())));
    files.sort_by(|a, b| {
        let an = a.file_name().unwrap_or_default().to_string_lossy();
        let bn = b.file_name().unwrap_or_default().to_string_lossy();
        natural_cmp(&an, &bn).then_with(|| a.cmp(b))
    });
    Ok(files)
}

fn parse_aspect(s: &str) -> std::result::Result<f32, String> {
    let sides = s.split_once(':').and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)));
    match sides {
        Some((w, h)) if (0.2..=5.0).contains(&(w / h)) => Ok(w / h),
        _ => Err("expected W:H between 1:5 and 5:1, e.g. 16:9".into()),
    }
}

/// Pair every photo with the format asked for it by file name.
fn assign_formats(files: Vec<PathBuf>, asked: &[String]) -> Result<Vec<(PathBuf, Option<FilmFormat>)>> {
    let mut photos: Vec<_> = files.into_iter().map(|f| (f, None)).collect();
    for spec in asked {
        let (name, slug) = spec.rsplit_once('=').with_context(|| format!("--format {spec}: expected FILE=FORMAT"))?;
        let format = FilmFormat::from_slug(slug).with_context(|| format!("unknown film format '{slug}' (expected 135, 645, 66, 67, 69 or 4x5)"))?;
        let mut found = false;
        for (path, slot) in &mut photos {
            if path.as_path() == Path::new(name) || path.file_name().is_some_and(|f| f == name) {
                *slot = Some(format);
                found = true;
            }
        }
        if !found {
            bail!("--format {spec}: no input is called {name}");
        }
    }
    Ok(photos)
}

fn cmd_lightbox(photos: &[(PathBuf, Option<FilmFormat>)], output: &Path, aspect: f32, width: u32, quality: u8, verify: bool, as_json: bool) -> Result<()> {
    let report = render_lightbox(photos, output, aspect, width, quality)?;
    let checks = if verify { verify_lightbox(&report)? } else { Vec::new() };
    let ok = checks.iter().all(|c| c.ok);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&json!({ "report": report, "checks": checks, "ok": ok }))?);
    } else {
        println!(
            "lightbox: {} photos -> {} · {}×{} · {:.2} px/mm · {:.1} MB · {:.2} s",
            report.frames.len(), report.output, report.width, report.height, report.px_per_mm, report.output_bytes as f64 / 1_048_576.0, report.total_ms / 1000.0
        );
        for c in &checks {
            println!("  [{}] {} — {}", if c.ok { "ok" } else { "XX" }, c.name, c.detail);
        }
    }
    if !ok {
        bail!("lightbox verification failed");
    }
    Ok(())
}

fn write_preview_jpeg(path: &Path, img: &RgbImage, quality: u8) -> Result<()> {
    let data = encode_jpeg(&img.pixels, img.width, img.height, quality, turbojpeg::Subsamp::None)?;
    write_atomic(path, &data)?;
    Ok(())
}

fn cmd_inspect(paths: &[PathBuf], as_json: bool) -> Result<()> {
    let files = expand_inputs(paths)?;
    if files.is_empty() {
        bail!("no JPEG files found");
    }
    if as_json {
        let mut out = Vec::new();
        for path in &files {
            let src = PhotoSource::from_path(path)?;
            out.push(json!({
                "file": path.display().to_string(),
                "file_bytes": src.file_bytes,
                "icc_description": src.icc.as_ref().map(|p| p.description().to_string()),
                "icc_bytes": src.icc.as_ref().map(|p| p.raw().len()),
                "icc_chunks": src.jpeg.icc_chunks,
                "has_exif": src.exif_app1.is_some(),
                "export_color": src.export_color().map(|c| c.describe()).map_err(|e| e.to_string()),
                "carried_segments": src.jpeg.extra_segments.len(),
                "dropped_segments": src.jpeg.dropped_segments,
                "jfif_density": src.jpeg.jfif_density,
                "metadata": src.metadata,
            }));
        }
        println!("{}", serde_json::to_string_pretty(&out)?);
    } else {
        for path in &files {
            let src = PhotoSource::from_path(path)?;
            let m = &src.metadata;
            let (w, h) = src.display_size();
            println!("{}", path.display());
            println!("  {} × {}  ({:.1} MP, {})", w, h, m.megapixels(), m.aspect_label());
            println!("  camera   : {}", m.camera_and_lens_line().unwrap_or_else(|| "—".into()));
            println!("  exposure : {}", m.exposure_line().unwrap_or_else(|| "—".into()));
            println!("  date     : {}  (offset {})", m.date_time_original.as_deref().unwrap_or("—"), m.offset_time.as_deref().unwrap_or("—"));
            println!("  artist   : {} / {}", m.artist.as_deref().unwrap_or("—"), m.copyright.as_deref().unwrap_or("—"));
            println!("  ICC      : {} ({} bytes, {} chunk(s))", src.icc.as_ref().map(|p| p.description()).unwrap_or("none"), src.icc.as_ref().map(|p| p.raw().len()).unwrap_or(0), src.jpeg.icc_chunks);
            println!("  EXIF     : {}  software: {}  serial: {}", if src.exif_app1.is_some() { "present" } else { "absent" }, m.software.as_deref().unwrap_or("—"), m.serial.as_deref().unwrap_or("—"));
            match src.export_color() {
                Ok(c) => println!("  export   : {}", c.describe()),
                Err(e) => println!("  export   : unsupported — {e}"),
            }
            if !src.jpeg.dropped_segments.is_empty() {
                println!("  dropped  : {}", src.jpeg.dropped_segments.join(", "));
            }
            if let Some(film) = &m.film_simulation {
                println!("  film sim : {}{}{}{}", film, m.grain.as_ref().map(|g| format!(" · grain {g}")).unwrap_or_default(), m.color_chrome.as_ref().map(|g| format!(" · color chrome {g}")).unwrap_or_default(), m.color_chrome_fx_blue.as_ref().map(|g| format!(" · FX blue {g}")).unwrap_or_default());
            }
        }
    }
    Ok(())
}

fn cmd_preview(input: &Path, output: &Path, opts: &FrameOptions, width: u32, quality: u8) -> Result<()> {
    let t0 = Instant::now();
    let bytes = std::fs::read(input)?;
    let src = PhotoSource::from_bytes(input, &bytes)?;
    let base = display_image_from_bytes(&bytes, src.icc.as_ref(), src.metadata.orientation, DISPLAY_BASE_LONG_EDGE)?;
    let t_base = t0.elapsed().as_secs_f64() * 1000.0;
    let t1 = Instant::now();
    let preview = render_preview(&base, &src.metadata, opts, width)?;
    let compose_ms = t1.elapsed().as_secs_f64() * 1000.0;
    write_preview_jpeg(output, &preview, quality)?;
    eprintln!(
        "preview {}x{} -> {}  (base {:.1} ms, compose {:.1} ms, total {:.1} ms)",
        preview.width,
        preview.height,
        output.display(),
        t_base,
        compose_ms,
        t0.elapsed().as_secs_f64() * 1000.0
    );
    Ok(())
}

fn cmd_render(input: &Path, output: &Path, opts: &FrameOptions, quality: u8, as_json: bool) -> Result<()> {
    let report = render_file(input, output, opts, quality)?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        println!(
            "{} -> {}  {}×{} ({:.1} MP)  {:.2} s  {:.1} MB  ICC {}  peak RSS {:.0} MB",
            input.display(),
            output.display(),
            report.output_width,
            report.output_height,
            report.output_megapixels,
            report.total_ms / 1000.0,
            report.output_bytes as f64 / 1_048_576.0,
            report.icc_description.as_deref().unwrap_or("none"),
            report.peak_rss_mb
        );
        println!(
            "  decode {:.0} ms · compose {:.0} ms · encode {:.0} ms · assemble {:.0} ms · write {:.0} ms · ICC preserved: {} · EXIF preserved: {}",
            report.decode_ms, report.compose_ms, report.encode_ms, report.assemble_ms, report.write_ms, report.icc_preserved, report.exif_preserved
        );
    }
    Ok(())
}

fn build_variants(surface: SurfaceArg, style: StyleArg, all_surfaces: bool, all_styles: bool, no_hairline: bool, no_caption: bool, content: &ContentArgs) -> Result<Vec<FrameOptions>> {
    // Plates are assigned per input by `variant_specs`.
    let surfaces: Vec<MatSurface> = if all_surfaces { MatSurface::ALL.to_vec() } else { vec![surface.to_surface()] };
    let styles: Vec<FrameStyle> = if all_styles { FrameStyle::ALL.to_vec() } else { vec![style.to_style()] };
    let template = apply_content(FrameOptions::new(), content)?;
    let mut out = Vec::new();
    for s in &surfaces {
        for st in &styles {
            let mut opts = template.clone();
            opts.surface = *s;
            opts.style = *st;
            opts.hairline = !no_hairline;
            opts.caption = !no_caption;
            out.push(opts);
        }
    }
    Ok(out)
}

struct BatchArgs<'a> {
    inputs: &'a [PathBuf],
    out_dir: &'a Path,
    variants: Vec<FrameOptions>,
    first_plate: u32,
    quality: u8,
    jobs: Option<usize>,
    manifest: Option<&'a Path>,
    quiet: bool,
}

fn cmd_batch(args: BatchArgs) -> Result<()> {
    let BatchArgs { inputs, out_dir, variants, first_plate, quality, jobs, manifest, quiet } = args;
    let files = expand_inputs(inputs)?;
    if files.is_empty() {
        bail!("no input photos found");
    }
    let workers = jobs.unwrap_or_else(default_workers);
    let batch_jobs = plan_jobs(&variant_specs(&files, &variants, first_plate), out_dir);
    let summary = run_batch(
        batch_jobs,
        quality,
        workers,
        if quiet { None } else { Some(|p: platen_core::BatchProgress| eprintln!("  [{}/{}] {} {} ({:.0} ms)", p.done, p.total, if p.ok { "ok" } else { "FAILED" }, p.label, p.elapsed_ms)) },
    )?;
    if let Some(path) = manifest {
        write_atomic(path, serde_json::to_string_pretty(&summary)?.as_bytes())?;
    }
    println!(
        "batch: {}/{} succeeded · {:.2} s wall · {} workers · {:.1} MB total · peak RSS {:.0} MB · {:.2} s/photo effective",
        summary.succeeded,
        summary.total,
        summary.wall_ms / 1000.0,
        summary.workers,
        summary.output_bytes as f64 / 1_048_576.0,
        summary.peak_rss_mb,
        if summary.succeeded > 0 { summary.wall_ms / 1000.0 / summary.succeeded as f64 } else { 0.0 }
    );
    for e in &summary.errors {
        eprintln!("  failed: {} -> {}: {}", e.input, e.output, e.error);
    }
    if summary.failed > 0 {
        bail!("{} batch job(s) failed", summary.failed);
    }
    Ok(())
}

/// Default bounded worker pool: matches the app (2..=6) so 100MP exports stay
/// within a predictable memory envelope (roughly 0.6–0.7 GB peak per 100MP worker).
fn default_workers() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(2, 6)
}

fn cmd_bench(dir: &Path, quality: u8, jobs: Option<usize>, out_dir: Option<&Path>, opts: &FrameOptions, as_json: bool) -> Result<()> {
    let files = list_photos(dir).with_context(|| format!("listing {}", dir.display()))?;
    if files.is_empty() {
        bail!("no JPEG files in {}", dir.display());
    }
    let t = Instant::now();
    let sources: Vec<PhotoSource> = files.iter().filter_map(|p| PhotoSource::from_path(p).ok()).collect();
    if sources.is_empty() {
        bail!("no readable JPEG photos in {}", dir.display());
    }
    let import_ms = t.elapsed().as_secs_f64() * 1000.0;

    let workers = jobs.unwrap_or_else(default_workers);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(workers).build()?;
    let t = Instant::now();
    let thumbs: Vec<_> = pool.install(|| files.par_iter().map(|p| {
        let bytes = std::fs::read(p).ok()?;
        let src = PhotoSource::from_bytes(p.clone(), &bytes).ok()?;
        render_thumbnail(&bytes, src.icc.as_ref(), src.metadata.orientation).ok()
    }).collect());
    let thumbs_ok = thumbs.iter().filter(|t| t.is_some()).count();
    let thumbnails_ms = t.elapsed().as_secs_f64() * 1000.0;

    // Preview pipeline benchmark across every photo and a 3-surface × 3-style matrix
    // for the largest photo.
    let biggest = sources.iter().max_by_key(|s| s.metadata.width as u64 * s.metadata.height as u64).cloned().expect("sources is non-empty");
    let bytes = std::fs::read(&biggest.path)?;
    let mut base_times = Vec::new();
    let mut base = RgbImage::new(1, 1);
    for _ in 0..3 {
        let t = Instant::now();
        base = display_image_from_bytes(&bytes, biggest.icc.as_ref(), biggest.metadata.orientation, DISPLAY_BASE_LONG_EDGE)?;
        base_times.push(t.elapsed().as_secs_f64() * 1000.0);
    }
    let mut compose_times = Vec::new();
    let mut preview_combos = Vec::new();
    for surface in MatSurface::ALL {
        for style in FrameStyle::ALL {
            let o = FrameOptions::new().with_surface(surface).with_style(style);
            let t = Instant::now();
            let img = render_preview(&base, &biggest.metadata, &o, PREVIEW_SHEET_WIDTH)?;
            compose_times.push(t.elapsed().as_secs_f64() * 1000.0);
            preview_combos.push(json!({"surface": surface.slug(), "style": style.slug(), "width": img.width, "height": img.height}));
        }
    }
    let preview_switch_max_ms = compose_times.iter().cloned().fold(0.0f64, f64::max);
    let preview_switch_avg_ms = compose_times.iter().sum::<f64>() / compose_times.len() as f64;

    // Single full export (no disk write cache tricks: render to a temp folder if none given).
    let single_out_dir = out_dir.map(|p| p.to_path_buf()).unwrap_or_else(|| std::env::temp_dir().join("platen-bench-out"));
    std::fs::create_dir_all(&single_out_dir)?;
    let single_path = platen_core::render::default_output_path(&single_out_dir, &biggest.path, opts);
    let single = render_file(&biggest.path, &single_path, opts, quality)?;
    let single_mb_s = single.output_megapixels / (single.total_ms / 1000.0);

    // Batch export of every file.
    let batch_jobs = plan_jobs(&variant_specs(&files, std::slice::from_ref(opts), 1), &single_out_dir.join("batch"));
    let batch = run_batch(batch_jobs, quality, workers, None::<fn(platen_core::BatchProgress)>)?;

    let result = json!({
        "files": files.len(),
        "largest": biggest.path.file_name().and_then(|s| s.to_str()),
        "workers": workers,
        "import": {"files": sources.len(), "ms": import_ms, "ms_per_file": import_ms / files.len() as f64},
        "thumbnails": {"ok": thumbs_ok, "ms": thumbnails_ms, "ms_per_thumb_effective": thumbnails_ms / files.len() as f64},
        "preview_base_decode_srgb": {"avg_ms": base_times.iter().sum::<f64>() / base_times.len() as f64, "runs_ms": base_times},
        "preview_compose_2000px": {"avg_ms": preview_switch_avg_ms, "max_ms": preview_switch_max_ms, "combos": preview_combos},
        "single_export": single,
        "single_output_mp_per_s": single_mb_s,
        "batch": batch,
    });
    if as_json {
        println!("{}", serde_json::to_string_pretty(&result)?);
    } else {
        println!("Platen benchmark — {} files, {} workers", files.len(), workers);
        println!("  import (header EXIF/ICC): {:>8.1} ms  ({:.1} ms/file)", import_ms, import_ms / files.len() as f64);
        println!("  thumbnails:               {:>8.1} ms  ({}/{} ok)", thumbnails_ms, thumbs_ok, files.len());
        println!("  preview base (decode+resize+sRGB): {:.1} ms avg", base_times.iter().sum::<f64>() / base_times.len() as f64);
        println!("  preview compose (2000px, 3×3):     {:.1} ms avg / {:.1} ms max", preview_switch_avg_ms, preview_switch_max_ms);
        println!("  100MP single export: {:.2} s  ({}×{}, {:.1} MP, {:.1} MB, peak RSS {:.0} MB)", single.total_ms / 1000.0, single.output_width, single.output_height, single.output_megapixels, single.output_bytes as f64 / 1_048_576.0, single.peak_rss_mb);
        println!("    decode {:.0} ms · compose {:.0} ms · encode {:.0} ms · assemble {:.0} ms · write {:.0} ms", single.decode_ms, single.compose_ms, single.encode_ms, single.assemble_ms, single.write_ms);
        println!("  batch {} photos / {} workers: {:.2} s wall ({:.2} s/photo effective), peak RSS {:.0} MB", batch.succeeded, batch.workers, batch.wall_ms / 1000.0, batch.wall_ms / 1000.0 / batch.succeeded.max(1) as f64, batch.peak_rss_mb);
    }
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match &cli.command {
        Command::Inspect { paths, json } => cmd_inspect(paths, *json),
        Command::Preview { input, output, surface, style, no_hairline, no_caption, plate, width, quality, content } => {
            let opts = base_options(*surface, *style, *no_hairline, *no_caption, *plate, content)?;
            cmd_preview(input, output, &opts, *width, *quality)
        }
        Command::Render { input, output, surface, style, no_hairline, no_caption, plate, quality, json, content } => {
            let opts = base_options(*surface, *style, *no_hairline, *no_caption, *plate, content)?;
            cmd_render(input, output, &opts, *quality, *json)
        }
        Command::Batch { inputs, out_dir, surface, style, all_surfaces, all_styles, no_hairline, no_caption, plate, quality, jobs, manifest, quiet, content } => cmd_batch(BatchArgs {
            inputs,
            out_dir,
            variants: build_variants(*surface, *style, *all_surfaces, *all_styles, *no_hairline, *no_caption, content)?,
            first_plate: *plate,
            quality: *quality,
            jobs: *jobs,
            manifest: manifest.as_deref(),
            quiet: *quiet,
        }),
        Command::Verify { input, output, surface, style, no_hairline, no_caption, plate, pixels, json, content } => {
            let opts = base_options(*surface, *style, *no_hairline, *no_caption, *plate, content)?;
            let report = verify_export(input, output, &opts, *pixels)?;
            if *json {
                println!("{}", serde_json::to_string_pretty(&report)?);
            } else {
                println!("verify {} -> {}: {}", input.display(), output.display(), if report.ok { "PASS" } else { "FAIL" });
                for c in &report.checks {
                    println!("  [{}] {} — {}", if c.ok { "ok" } else { "XX" }, c.name, c.detail);
                }
                println!("  dims {}×{} -> {}×{} (expected {}×{}) · {:.1} ms", report.input_dimensions[0], report.input_dimensions[1], report.output_dimensions[0], report.output_dimensions[1], report.expected_dimensions[0], report.expected_dimensions[1], report.verify_ms);
            }
            if !report.ok {
                bail!("verification failed");
            }
            Ok(())
        }
        Command::Lightbox { inputs, output, formats, aspect, width, quality, verify, json } => {
            cmd_lightbox(&assign_formats(expand_inputs(inputs)?, formats)?, output, *aspect, *width, *quality, *verify, *json)
        }
        Command::Bench { dir, quality, jobs, out_dir, surface, style, json } => {
            let opts = FrameOptions::new().with_surface(surface.to_surface()).with_style(style.to_style());
            cmd_bench(dir, *quality, *jobs, out_dir.as_deref(), &opts, *json)
        }
    }
}
