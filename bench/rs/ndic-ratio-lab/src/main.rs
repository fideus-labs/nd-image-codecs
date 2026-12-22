//! `ratio-lab`: compression-ratio experiments on a local dataset tree.
//!
//! - `stored`: what the dataset's chunks occupy on disk today, per array.
//! - `run`: re-encode sampled chunks with the repository's codec series and
//!   the lab pipelines; every decode is checked bit for bit before a size is
//!   reported.
#![allow(clippy::cast_precision_loss, clippy::cast_possible_truncation, clippy::too_many_lines)]

mod mt;
mod survey;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};
use rayon::prelude::*;
use serde_json::json;

use ndic_ratio_lab::Shape;
use ndic_ratio_lab::data::{self, ZArray};
use ndic_ratio_lab::pipeline::Pipeline;
use ndic_ratio_lab::repo;

#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
#[command(about = "Compression-ratio lab for float volumes")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Stored (on-disk) size of every array of every run.
    Stored {
        /// Dataset root.
        #[arg(long)]
        root: PathBuf,
        /// Output JSON lines.
        #[arg(long)]
        out: PathBuf,
    },
    /// Re-encode sampled chunks with a list of pipelines.
    Run {
        /// Dataset root.
        #[arg(long)]
        root: PathBuf,
        /// Comma-separated run names, or a count of runs to take evenly
        /// spaced from the sorted list.
        #[arg(long, default_value = "2")]
        runs: String,
        /// Comma-separated substrings; an image is used when its label
        /// contains any of them.
        #[arg(long, default_value = "tomo,tilt")]
        images: String,
        /// Multiscale level.
        #[arg(long, default_value = "0")]
        level: String,
        /// Chunks per image, spread evenly over the chunk grid.
        #[arg(long, default_value_t = 2)]
        max_chunks: usize,
        /// Shift each image's chunk pattern by a hash of run and image name
        /// (otherwise every run samples the same positions).
        #[arg(long)]
        rotate: bool,
        /// File with one pipeline spec per line (`#` comments).
        #[arg(long)]
        pipelines: PathBuf,
        /// Output JSON lines (appended).
        #[arg(long)]
        out: PathBuf,
        /// Worker threads.
        #[arg(long, default_value_t = 12)]
        threads: usize,
    },
    /// The per-chunk box choice: the lab's rule against fast tests, no encoding.
    ChoiceProbe {
        /// Dataset root.
        #[arg(long)]
        root: PathBuf,
        /// Runs, as for `run`.
        #[arg(long, default_value = "1")]
        runs: String,
        /// Image filters, as for `run`.
        #[arg(long, default_value = "tomo")]
        images: String,
        /// Multiscale level.
        #[arg(long, default_value = "0")]
        level: String,
        /// Chunks per image.
        #[arg(long, default_value_t = 8)]
        max_chunks: usize,
        /// Rotate the chunk pattern per image, as for `run`.
        #[arg(long)]
        rotate: bool,
        /// Comma-separated equations per unknown for the lab's rule.
        #[arg(long, default_value = "20,200")]
        ks: String,
        /// Comma-separated fast tests, `<D>w<W>n<runs>x<len>`.
        #[arg(long)]
        tests: String,
        /// Traversal orders to test (`zyx`, `zxy`).
        #[arg(long, default_value = "zyx,zxy")]
        orders: String,
        /// Chunks processed at once.
        #[arg(long, default_value_t = 1)]
        threads: usize,
        /// Output JSON lines (appended).
        #[arg(long)]
        out: PathBuf,
    },
    /// Every codec on one sample: sizes, speed at a fixed thread count, or
    /// (`--memory`) the memory needed on top of the input.
    Survey {
        #[arg(long)]
        root: PathBuf,
        /// Runs, as for `run`.
        #[arg(long, default_value = "26")]
        runs: String,
        /// Image filters, as for `run`.
        #[arg(long, default_value = "tomo")]
        images: String,
        /// Chunks per image.
        #[arg(long, default_value_t = 1)]
        max_chunks: usize,
        /// Keep every n-th image.
        #[arg(long, default_value_t = 1)]
        every: usize,
        /// Largest chunks only, this many (0: all).
        #[arg(long, default_value_t = 0)]
        largest: usize,
        /// `repo:<series>` or `<e9 variant>+pco<level>`.
        #[arg(long)]
        codecs: String,
        #[arg(long, default_value_t = 8)]
        threads: usize,
        #[arg(long, default_value_t = 3)]
        repeat: usize,
        #[arg(long)]
        memory: bool,
        #[arg(long)]
        label: String,
        /// Output JSON lines (appended).
        #[arg(long)]
        out: PathBuf,
    },
    /// Whole-pipeline throughput from memory on several threads (float32).
    Mt {
        /// Dataset root.
        #[arg(long)]
        root: PathBuf,
        /// Runs, as for `run`.
        #[arg(long, default_value = "1")]
        runs: String,
        /// Image filters, as for `run`.
        #[arg(long, default_value = "tomo")]
        images: String,
        /// Chunks per image.
        #[arg(long, default_value_t = 2)]
        max_chunks: usize,
        /// Rotate the chunk pattern per image, as for `run`.
        #[arg(long)]
        rotate: bool,
        /// Pipelines: `<e9 variant>[+pco<level>]`, `pco<level>`, `repo:<series>`.
        #[arg(long)]
        pipelines: String,
        /// Thread counts.
        #[arg(long, default_value = "1,8,16")]
        threads: String,
        /// Timing rounds.
        #[arg(long, default_value_t = 3)]
        repeat: usize,
        /// Tie each thread to its own physical core.
        #[arg(long)]
        pin: bool,
        /// Data label for the output.
        #[arg(long)]
        label: String,
        /// Output JSON lines (appended).
        #[arg(long)]
        out: PathBuf,
    },
    /// Experiment E9: time the fitted predictor's variants on sampled chunks,
    /// one variant at a time on one thread each; sizes with pcodec 8.
    E9 {
        /// Dataset root.
        #[arg(long)]
        root: PathBuf,
        /// Runs, as for `run`.
        #[arg(long, default_value = "2")]
        runs: String,
        /// Image filters, as for `run`.
        #[arg(long, default_value = "tomo")]
        images: String,
        /// Multiscale level.
        #[arg(long, default_value = "0")]
        level: String,
        /// Chunks per image.
        #[arg(long, default_value_t = 1)]
        max_chunks: usize,
        /// Rotate the chunk pattern per image, as for `run`.
        #[arg(long)]
        rotate: bool,
        /// Comma-separated variants (see `e9::Variant::parse`).
        #[arg(long)]
        variants: String,
        /// Timing repeats for the fast variants (fastest kept).
        #[arg(long, default_value_t = 2)]
        repeat: usize,
        /// Chunks processed at once (each variant is single-threaded).
        #[arg(long, default_value_t = 1)]
        threads: usize,
        /// Output JSON lines (appended).
        #[arg(long)]
        out: PathBuf,
    },
}

fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::Stored { root, out } => stored(&root, &out),
        Cmd::Run {
            root,
            runs,
            images,
            level,
            max_chunks,
            rotate,
            pipelines,
            out,
            threads,
        } => run(&root, &runs, &images, &level, max_chunks, rotate, &pipelines, &out, threads),
        Cmd::ChoiceProbe { root, runs, images, level, max_chunks, rotate, ks, tests, orders, threads, out } => {
            choice_probe(&root, &runs, &images, &level, max_chunks, rotate, &ks, &tests, &orders, threads, &out)
        }
        Cmd::Survey { root, runs, images, max_chunks, every, largest, codecs, threads, repeat, memory, label, out } => {
            let filters: Vec<&str> = images.split(',').collect();
            let mut want = Vec::new();
            let mut n = 0;
            for run in select_runs(&root, &runs)? {
                for image in data::images(&root, &run) {
                    if !filters.iter().any(|f| f.strip_prefix('=').map_or(image.label.contains(f), |f| f == image.label)) {
                        continue;
                    }
                    n += 1;
                    if (n - 1) % every != 0 {
                        continue;
                    }
                    let za = ZArray::read(&image.path.join("0"))?;
                    let d = dtype_name(&za.dtype).and_then(survey::Dtype::parse).with_context(|| format!("dtype {}", za.dtype))?;
                    let seed = data::fnv(&format!("{run}/{}", image.label));
                    for idx in data::spread(&za.chunk_indices(), max_chunks, seed) {
                        want.push((image.clone(), d, idx));
                    }
                }
            }
            let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
            let mut items: Vec<survey::Item> = pool.install(|| {
                want.par_iter()
                    .map(|(image, d, idx)| {
                        let c = data::load_chunk(&data::open(image, "0")?, idx)?;
                        let mut words = vec![0u32; c.bytes.len().div_ceil(4)];
                        bytemuck::cast_slice_mut::<u32, u8>(&mut words)[..c.bytes.len()].copy_from_slice(&c.bytes);
                        Ok(survey::Item {
                            run: image.run.clone(),
                            image: image.label.clone(),
                            index: c.index,
                            words,
                            len: c.bytes.len(),
                            shape: Shape::new(c.shape[0] as usize, c.shape[1] as usize, c.shape[2] as usize),
                            dtype: *d,
                            stored: c.stored_bytes,
                        })
                    })
                    .collect::<Result<_>>()
            })?;
            drop(pool);
            if largest > 0 {
                items.sort_by_key(|i| std::cmp::Reverse(i.len));
                items.truncate(largest);
            }
            survey::survey(items, &codecs, threads, repeat, memory, &label, &out)
        }
        Cmd::Mt { root, runs, images, max_chunks, rotate, pipelines, threads, repeat, pin, label, out } => {
            let filters: Vec<&str> = images.split(',').collect();
            let mut chunks = Vec::new();
            for run in select_runs(&root, &runs)? {
                for image in data::images(&root, &run) {
                    if !filters.iter().any(|f| image.label.contains(f)) {
                        continue;
                    }
                    let za = ZArray::read(&image.path.join("0"))?;
                    if dtype_name(&za.dtype) != Some("float32") {
                        bail!("{}: float32 only", image.label);
                    }
                    let seed = if rotate { data::fnv(&format!("{run}/{}", image.label)) } else { 0 };
                    let array = data::open(&image, "0")?;
                    for idx in data::spread(&za.chunk_indices(), max_chunks, seed) {
                        let c = data::load_chunk(&array, &idx)?;
                        eprintln!("{run} {} {idx:?} {:?}", image.label, c.shape);
                        let s = Shape::new(c.shape[0] as usize, c.shape[1] as usize, c.shape[2] as usize);
                        chunks.push((bytemuck::pod_collect_to_vec::<u8, u32>(&c.bytes), s));
                    }
                }
            }
            mt::bench(&chunks, &pipelines, &threads, repeat, pin, &label, &out)
        }
        Cmd::E9 {
            root,
            runs,
            images,
            level,
            max_chunks,
            rotate,
            variants,
            repeat,
            threads,
            out,
        } => e9(&root, &runs, &images, &level, max_chunks, rotate, &variants, repeat, threads, &out),
    }
}

#[allow(clippy::too_many_arguments)]
fn choice_probe(
    root: &Path,
    runs: &str,
    images: &str,
    level: &str,
    max_chunks: usize,
    rotate: bool,
    ks: &str,
    tests: &str,
    orders: &str,
    threads: usize,
    out: &Path,
) -> Result<()> {
    use ndic_ratio_lab::predict::{self as pr, e9};
    let ks: Vec<usize> = ks.split(',').map(str::parse).collect::<Result<_, _>>()?;
    let names: Vec<&str> = tests.split(',').collect();
    let tests: Vec<e9::BoxTest> = names.iter().map(|t| e9::BoxTest::parse(t)).collect::<Result<_>>()?;
    let mut jobs = Vec::new();
    for run in select_runs(root, runs)? {
        for image in data::images(root, &run) {
            if !images.split(',').any(|f| image.label.contains(f)) {
                continue;
            }
            let Ok(za) = ZArray::read(&image.path.join(level)) else { continue };
            let seed = if rotate { data::fnv(&format!("{run}/{}", image.label)) } else { 0 };
            for idx in data::spread(&za.chunk_indices(), max_chunks, seed) {
                jobs.push((image.clone(), za.clone(), idx));
            }
        }
    }
    let sink = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(out)?);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
    pool.install(|| {
        jobs.par_iter().try_for_each(|(image, za, idx)| -> Result<()> {
            let chunk = data::load_chunk(&data::open(image, level)?, idx)?;
            if dtype_name(&za.dtype) != Some("float32") {
                bail!("choice-probe takes float32");
            }
            let mut vals: Vec<u32> = bytemuck::pod_collect_to_vec::<u8, u32>(&chunk.bytes);
            let int = pr::integer_valued(&vals);
            if int {
                let k = pr::int_trailing_zeros(&vals);
                vals.iter_mut().for_each(|b| *b = pr::int_shift(*b, -(k as i32)));
            }
            let s = Shape::new(chunk.shape[0] as usize, chunk.shape[1] as usize, chunk.shape[2] as usize);
            for name in orders.split(',') {
                let order = match name {
                    "zyx" => e9::Order::Zyx,
                    "zxy" => e9::Order::Zxy,
                    o => bail!("unknown order {o}"),
                };
                let (refs, fast, pick) = e9::choice_probe(&vals, &s, order, (14, 8), &ks, &tests);
                let row = json!({
                    "root": root.file_name().map(|n| n.to_string_lossy()), "run": image.run, "image": image.label, "level": level,
                    "chunk": chunk.index, "shape": chunk.shape, "int": int, "order": name, "pick": pick.0, "deep": pick.1, "pick_ms": pick.2,
                    "ref": ks.iter().map(ToString::to_string).zip(refs).collect::<std::collections::BTreeMap<_, _>>(),
                    "fast": names.iter().zip(fast).map(|(n, (r, ms))| ((*n).to_string(), json!([r, ms]))).collect::<serde_json::Map<_, _>>(),
                });
                writeln!(sink.lock().unwrap(), "{row}")?;
            }
            Ok(())
        })
    })
}

#[allow(clippy::too_many_arguments)]
fn e9(
    root: &Path,
    runs: &str,
    images: &str,
    level: &str,
    max_chunks: usize,
    rotate: bool,
    variants: &str,
    repeat: usize,
    threads: usize,
    out: &Path,
) -> Result<()> {
    use ndic_ratio_lab::entropy::{PcoDelta, pco_compress};
    use ndic_ratio_lab::predict::{self as pr, e9};
    if std::env::var_os("E9_NO_SIMD").is_some() {
        e9::SIMD.store(false, std::sync::atomic::Ordering::Relaxed);
    }
    let vars: Vec<(String, e9::Variant)> = variants
        .split(',')
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(|v| e9::Variant::parse(v).map(|p| (v.to_string(), p)))
        .collect::<Result<_>>()?;
    let filters: Vec<&str> = images.split(',').collect();
    let mut jobs = Vec::new();
    for run in select_runs(root, runs)? {
        for image in data::images(root, &run) {
            let hit = |f: &&str| match f.strip_prefix('=') {
                Some(exact) => image.label == exact,
                None => image.label.contains(*f),
            };
            if !filters.iter().any(hit) {
                continue;
            }
            let Ok(za) = ZArray::read(&image.path.join(level)) else {
                continue;
            };
            let seed = if rotate { data::fnv(&format!("{run}/{}", image.label)) } else { 0 };
            // One job per image: its chunks run in order, so `…r` variants can
            // reuse the taps fitted on the image's first chunk.
            jobs.push((image.clone(), za.clone(), data::spread(&za.chunk_indices(), max_chunks, seed)));
        }
    }
    eprintln!("{} images, {} chunks x {} variants", jobs.len(), jobs.iter().map(|j| j.2.len()).sum::<usize>(), vars.len());
    let sink = Mutex::new(std::fs::OpenOptions::new().create(true).append(true).open(out)?);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
    pool.install(|| {
        jobs.par_iter().for_each(|(image, za, idxs)| {
          let mut first: std::collections::HashMap<String, e9::Fitted> = std::collections::HashMap::new();
          for idx in idxs {
            let r = (|| -> Result<()> {
                let array = data::open(image, level)?;
                let chunk = data::load_chunk(&array, idx)?;
                let dtype = dtype_name(&za.dtype).with_context(|| format!("dtype {}", za.dtype))?;
                let bits: Vec<u32> = match dtype {
                    "float32" => bytemuck::pod_collect_to_vec::<u8, u32>(&chunk.bytes),
                    "int16" => bytemuck::pod_collect_to_vec::<u8, i16>(&chunk.bytes).into_iter().map(|v| f32::from(v).to_bits()).collect(),
                    "uint16" => bytemuck::pod_collect_to_vec::<u8, u16>(&chunk.bytes).into_iter().map(|v| f32::from(v).to_bits()).collect(),
                    "uint8" => chunk.bytes.iter().map(|&b| f32::from(b).to_bits()).collect(),
                    _ => bail!("e9 takes float32 or 8/16-bit integers"),
                };
                let s = Shape::new(chunk.shape[0] as usize, chunk.shape[1] as usize, chunk.shape[2] as usize);
                // E9_SWAP_XY: swap x and y, to check the choice of the y-z plane.
                let (bits, s) = if std::env::var_os("E9_SWAP_XY").is_some() {
                    let t = Shape::new(s.nz, s.nx, s.ny);
                    let mut v = vec![0u32; bits.len()];
                    for (i, &b) in bits.iter().enumerate() {
                        let (z, y, x) = (i / (s.ny * s.nx), i / s.nx % s.ny, i % s.nx);
                        v[(z * t.ny + x) * t.nx + y] = b;
                    }
                    (v, t)
                } else {
                    (bits, s)
                };
                // As `trim+flt:<pred>:int` does: integer-valued chunks lose their
                // common power-of-two factor and use integer residuals; others
                // use sign-magnitude residuals on trimmed words.
                let (vals, resid, tz, mode) = if pr::integer_valued(&bits) {
                    let k = pr::int_trailing_zeros(&bits);
                    let v: Vec<u32> = if k > 0 { bits.iter().map(|&b| pr::int_shift(b, -(k as i32))).collect() } else { bits.clone() };
                    (v, pr::Resid::Int, 0, "int")
                } else {
                    let tz = ndic_ratio_lab::bits::common_trailing_zeros(&bits);
                    (bits.clone(), pr::Resid::Smag, tz, "smag")
                };
                for (name, v) in &vars {
                    let t = Instant::now();
                    let o = e9::run(*v, &vals, &s, resid, tz, repeat, first.get(name));
                    if let Some(f) = &o.fitted {
                        first.entry(name.clone()).or_insert_with(|| f.clone());
                    }
                    let wall = t.elapsed().as_secs_f64() * 1e3;
                    let payload = pco_compress(&o.words, false, 8, PcoDelta::None).len();
                    let enc_bytes = payload + o.side_bytes + 2;
                    let row = json!({
                        "run": image.run, "image": image.label, "level": level, "chunk": chunk.index,
                        "shape": chunk.shape, "dtype": dtype, "mode": mode, "raw_bytes": chunk.bytes.len(),
                        "variant": name, "taps": o.taps, "choice": o.choice,
                        "transpose_ms": o.transpose_ms, "choose_ms": o.choose_ms, "lagset_ms": o.lagset_ms,
                        "fit_ms": o.fit_ms, "select_ms": o.select_ms, "enc_ms": o.enc_ms, "dec_ms": o.dec_ms, "wall_ms": wall,
                        "side_bytes": o.side_bytes, "enc_bytes": enc_bytes, "lags": o.lags, "ridge": o.ridge,
                        "fit_split": o.fit_split, "enc_fir_ms": o.enc_fir_ms, "dec_fir_ms": o.dec_fir_ms, "waved": o.waved, "reused": o.reused,
                        "ratio": chunk.bytes.len() as f64 / enc_bytes as f64, "lossless": o.lossless,
                    });
                    let mut f = sink.lock().unwrap();
                    writeln!(f, "{row}").ok();
                    f.flush().ok();
                    eprintln!("{} {} {name}: fit {:.0} ms, enc {:.0} ms, dec {:.0} ms, ratio {:.4}{}", image.run, image.label, o.fit_ms + o.choose_ms, o.enc_ms, o.dec_ms, chunk.bytes.len() as f64 / enc_bytes as f64, if o.lossless { "" } else { "  NOT LOSSLESS" });
                }
                Ok(())
            })();
            if let Err(e) = r {
                eprintln!("{} {} {:?}: {e:#}", image.run, image.label, idx);
            }
          }
        });
    });
    Ok(())
}

fn stored(root: &Path, out: &Path) -> Result<()> {
    let rows: Vec<serde_json::Value> = data::runs(root)
        .par_iter()
        .flat_map_iter(|run| {
            let mut rows = Vec::new();
            for image in data::images(root, run) {
                for level in data::levels(&image) {
                    let dir = image.path.join(&level);
                    let Ok(za) = ZArray::read(&dir) else { continue };
                    let logical: u64 = za.shape.iter().product::<u64>() * za.itemsize();
                    let mut stored = 0u64;
                    let mut present = 0u64;
                    let idx = za.chunk_indices();
                    for i in &idx {
                        if let Ok(m) = std::fs::metadata(za.chunk_path(&dir, i)) {
                            stored += m.len();
                            present += 1;
                        }
                    }
                    rows.push(json!({
                        "run": run, "image": image.label, "level": level,
                        "shape": za.shape, "chunks": za.chunks, "dtype": za.dtype,
                        "logical_bytes": logical, "stored_bytes": stored,
                        "nchunks": idx.len(), "present_chunks": present,
                    }));
                }
            }
            eprintln!("scanned {run}");
            rows
        })
        .collect();
    let mut f = std::fs::File::create(out)?;
    for r in rows {
        writeln!(f, "{r}")?;
    }
    Ok(())
}

fn select_runs(root: &Path, spec: &str) -> Result<Vec<String>> {
    let all = data::runs(root);
    if let Ok(k) = spec.parse::<usize>() {
        if k == 0 || all.is_empty() {
            bail!("no runs selected");
        }
        let k = k.min(all.len());
        return Ok((0..k).map(|j| all[j * all.len() / k].clone()).collect());
    }
    Ok(spec.split(',').map(str::to_string).collect())
}

fn dtype_name(np: &str) -> Option<&'static str> {
    match np {
        "<f4" => Some("float32"),
        "|i1" | "i1" => Some("int8"),
        "|u1" | "u1" => Some("uint8"),
        "<i2" => Some("int16"),
        "<u2" => Some("uint16"),
        "<i4" => Some("int32"),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn run(
    root: &Path,
    runs: &str,
    images: &str,
    level: &str,
    max_chunks: usize,
    rotate: bool,
    pipelines: &Path,
    out: &Path,
    threads: usize,
) -> Result<()> {
    let specs: Vec<String> = std::fs::read_to_string(pipelines)?
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();
    // Parse up front so a typo fails before any data is read.
    for s in specs.iter().filter(|s| !s.starts_with("repo:")) {
        let rest = match s.strip_prefix("mant") {
            Some(r) => {
                let (m, rest) = r.split_once('+').with_context(|| format!("pipeline {s:?}: mant<m>+<pipeline>"))?;
                m.parse::<u32>().with_context(|| format!("pipeline {s:?}: mantissa bits"))?;
                rest
            }
            None => s.as_str(),
        };
        Pipeline::parse(rest).with_context(|| format!("pipeline {s:?}"))?;
    }
    let filters: Vec<&str> = images.split(',').collect();
    let mut jobs = Vec::new();
    for run in select_runs(root, runs)? {
        for image in data::images(root, &run) {
            // `=name` matches a label exactly; anything else is a substring.
            let hit = |f: &&str| match f.strip_prefix('=') {
                Some(exact) => image.label == exact,
                None => image.label.contains(*f),
            };
            if !filters.iter().any(hit) {
                continue;
            }
            let Ok(za) = ZArray::read(&image.path.join(level)) else {
                continue;
            };
            let seed = if rotate { data::fnv(&format!("{run}/{}", image.label)) } else { 0 };
            for idx in data::spread(&za.chunk_indices(), max_chunks, seed) {
                jobs.push((image.clone(), za.clone(), idx));
            }
        }
    }
    eprintln!("{} chunks x {} pipelines", jobs.len(), specs.len());
    let sink = Mutex::new(
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(out)?,
    );
    let emit = |row: serde_json::Value| {
        let mut f = sink.lock().unwrap();
        writeln!(f, "{row}").ok();
        f.flush().ok();
    };
    let done = std::sync::atomic::AtomicUsize::new(0);
    let pool = rayon::ThreadPoolBuilder::new().num_threads(threads).build()?;
    let njobs = jobs.len();
    pool.install(|| {
        jobs.par_iter().for_each(|(image, za, idx)| {
            let result = (|| -> Result<()> {
                let array = data::open(image, level)?;
                let chunk = data::load_chunk(&array, idx)?;
                let dtype = dtype_name(&za.dtype).with_context(|| format!("dtype {}", za.dtype))?;
                let raw = chunk.bytes.len() as u64;
                let padded: u64 = za.chunks.iter().product::<u64>() * za.itemsize();
                let base = json!({
                    "run": image.run, "image": image.label, "level": level,
                    "chunk": chunk.index, "shape": chunk.shape, "dtype": dtype,
                    "raw_bytes": raw, "padded_bytes": padded,
                });
                let mut row = base.clone();
                row["pipeline"] = json!("stored");
                row["enc_bytes"] = json!(chunk.stored_bytes);
                row["lossless"] = json!(true);
                emit(row);
                // Lab pipelines work on float32 bits. Integers of at most 16
                // bits map to float32 exactly (and back), so they run as
                // integer-valued float32; sizes stay relative to the native
                // `raw_bytes`.
                let bits: Vec<u32> = match dtype {
                    "float32" => bytemuck::pod_collect_to_vec::<u8, u32>(&chunk.bytes),
                    "uint8" => chunk.bytes.iter().map(|&b| f32::from(b).to_bits()).collect(),
                    "int8" => chunk.bytes.iter().map(|&b| f32::from(b as i8).to_bits()).collect(),
                    "uint16" => bytemuck::pod_collect_to_vec::<u8, u16>(&chunk.bytes)
                        .into_iter()
                        .map(|v| f32::from(v).to_bits())
                        .collect(),
                    "int16" => bytemuck::pod_collect_to_vec::<u8, i16>(&chunk.bytes)
                        .into_iter()
                        .map(|v| f32::from(v).to_bits())
                        .collect(),
                    _ => Vec::new(),
                };
                let s = Shape::new(
                    chunk.shape[0] as usize,
                    chunk.shape[1] as usize,
                    chunk.shape[2] as usize,
                );
                specs.par_iter().for_each(|spec| {
                    let mut row = base.clone();
                    row["pipeline"] = json!(spec);
                    let r = (|| -> Result<()> {
                        if let Some(_name) = spec.strip_prefix("repo:") {
                            let codecs = repo::codecs_for(spec, chunk.shape, dtype)?;
                            let t0 = Instant::now();
                            let (enc, dec, enc_ms, dec_ms) =
                                repo::round_trip_timed(&codecs, chunk.bytes.clone(), chunk.shape, dtype)?;
                            let ms = t0.elapsed().as_secs_f64() * 1e3;
                            row["enc_bytes"] = json!(enc.len());
                            row["roundtrip_ms"] = json!(ms);
                            row["enc_ms"] = json!(enc_ms);
                            row["dec_ms"] = json!(dec_ms);
                            let lossless = dec == chunk.bytes;
                            row["lossless"] = json!(lossless);
                            if !lossless && dtype == "float32" {
                                let a = bytemuck::pod_collect_to_vec::<u8, f32>(&chunk.bytes);
                                let b = bytemuck::pod_collect_to_vec::<u8, f32>(&dec);
                                let (mut maxerr, mut wrong, mut amax) = (0f64, 0u64, 0f64);
                                for (x, y) in a.iter().zip(&b) {
                                    if x.to_bits() != y.to_bits() {
                                        wrong += 1;
                                        maxerr = maxerr.max((f64::from(*x) - f64::from(*y)).abs());
                                    }
                                    amax = amax.max(f64::from(*x).abs());
                                }
                                row["mismatched"] = json!(wrong);
                                row["max_abs_err"] = json!(maxerr);
                                row["max_abs_value"] = json!(amax);
                            }
                            row["codecs"] = json!(codecs);
                        } else {
                            if bits.is_empty() {
                                bail!("lab pipelines take float32 or integers of at most 16 bits");
                            }
                            // Lossy precision step, outside the (lossless) pipeline:
                            // `mant<m>+` rounds every value to m mantissa bits.
                            let (mant, rest) = match spec.strip_prefix("mant") {
                                Some(r) => {
                                    let (m, rest) = r.split_once('+').context("mant<m>+<pipeline>")?;
                                    (Some(m.parse::<u32>()?), rest)
                                }
                                None => (None, spec.as_str()),
                            };
                            let rounded;
                            let input: &[u32] = match mant {
                                Some(m) => {
                                    rounded = bits.iter().map(|&b| ndic_ratio_lab::bits::round_mantissa(b, m)).collect::<Vec<u32>>();
                                    &rounded
                                }
                                None => &bits,
                            };
                            let p = Pipeline::parse(rest)?;
                            let t0 = Instant::now();
                            let enc = p.encode(input, &s);
                            let t1 = Instant::now();
                            let dec = p.decode(&enc, &s);
                            let t2 = Instant::now();
                            row["enc_bytes"] = json!(enc.len());
                            row["enc_ms"] = json!((t1 - t0).as_secs_f64() * 1e3);
                            row["dec_ms"] = json!((t2 - t1).as_secs_f64() * 1e3);
                            if let Some(m) = mant {
                                row["mantissa_bits"] = json!(m);
                                row["exact_after_rounding"] = json!(dec == input);
                                let (mut wrong, mut maxabs, mut maxrel, mut amax) = (0u64, 0f64, 0f64, 0f64);
                                let (mut se, mut sx, mut sxx) = (0f64, 0f64, 0f64);
                                for (&a, &b) in bits.iter().zip(&dec) {
                                    let (x, y) = (f64::from(f32::from_bits(a)), f64::from(f32::from_bits(b)));
                                    amax = amax.max(x.abs());
                                    sx += x;
                                    sxx += x * x;
                                    if a != b {
                                        wrong += 1;
                                        let e = (x - y).abs();
                                        se += e * e;
                                        maxabs = maxabs.max(e);
                                        if x != 0.0 {
                                            maxrel = maxrel.max(e / x.abs());
                                        }
                                    }
                                }
                                let n = bits.len() as f64;
                                let sd = (sxx / n - (sx / n).powi(2)).max(0.0).sqrt();
                                row["lossless"] = json!(wrong == 0);
                                row["mismatched"] = json!(wrong);
                                row["max_abs_err"] = json!(maxabs);
                                row["max_abs_value"] = json!(amax);
                                row["max_rel_err"] = json!(maxrel);
                                row["rms_err_over_std"] = json!(if sd > 0.0 { (se / n).sqrt() / sd } else { 0.0 });
                            } else {
                                row["lossless"] = json!(dec == bits);
                            }
                        }
                        Ok(())
                    })();
                    if let Err(e) = r {
                        row["error"] = json!(format!("{e:#}"));
                    }
                    emit(row);
                });
                Ok(())
            })();
            let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            match result {
                Ok(()) => eprintln!("[{n}/{njobs}] {} {} {:?}", image.run, image.label, idx),
                Err(e) => eprintln!("[{n}/{njobs}] {} {} {:?} FAILED: {e:#}", image.run, image.label, idx),
            }
        });
    });
    Ok(())
}
