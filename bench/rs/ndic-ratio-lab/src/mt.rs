//! Whole-pipeline throughput on several threads: every thread works through
//! its own copies of the sampled chunks, one chunk at a time, from raw float32
//! in memory to compressed bytes and back. No file access is timed.

use std::hint::black_box;
use std::io::Write as _;
use std::path::Path;
use std::sync::{Barrier, Mutex};
use std::time::Instant;

use anyhow::{Result, bail};
use serde_json::json;

use ndic_ratio_lab::Shape;
use ndic_ratio_lab::entropy::{PcoDelta, pco_compress, pco_compress_reuse, pco_decompress, pco_decompress_into};
use ndic_ratio_lab::pool;
use ndic_ratio_lab::predict::{self as pr, e9};
use ndic_ratio_lab::repo::Series;

/// One pipeline under test.
enum Pipe {
    /// Prediction, then pcodec at a level (`None`: prediction alone).
    Pred(e9::Variant, Option<usize>, Buffers),
    /// pcodec alone on the floats, its delta chosen automatically.
    Pco(usize),
    /// A repository series, single-threaded, built for each chunk shape.
    Repo(Vec<([u64; 3], Series)>),
}

/// Where working buffers come from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Buffers {
    /// Allocated for every chunk.
    Fresh,
    /// `r`: kept per thread; the decoded chunk is still a new allocation.
    Reuse,
    /// `ri`: as `r`, and chunks decode into a buffer of the caller.
    Into,
}

enum Payload {
    Words(Vec<u32>),
    Bytes(Vec<u8>),
}

struct Enc {
    payload: Payload,
    side: Option<(e9::Fitted, pr::Resid, u32)>,
    bytes: usize,
}

/// Milliseconds per stage: prepare (integer test, trailing zeros), choice and
/// fit, prediction, backend.
type Stages = [f64; 4];

fn lap(t: &mut Instant) -> f64 {
    let d = t.elapsed().as_secs_f64() * 1e3;
    *t = Instant::now();
    d
}

fn dims(s: &Shape) -> [u64; 3] {
    [s.nz as u64, s.ny as u64, s.nx as u64]
}

fn series<'a>(c: &'a [([u64; 3], Series)], s: &Shape) -> &'a Series {
    &c.iter().find(|c| c.0 == dims(s)).expect("a known shape").1
}

fn encode(p: &Pipe, bits: &[u32], s: &Shape, st: &mut Stages) -> Enc {
    let mut t = Instant::now();
    match p {
        Pipe::Pred(v, level, bufs) => {
            let shifted: Vec<u32>;
            let (vals, r, tz, k) = if pr::integer_valued(bits) {
                let k = pr::int_trailing_zeros(bits);
                if k > 0 {
                    shifted = bits.iter().map(|&b| pr::int_shift(b, -(k as i32))).collect();
                    (shifted.as_slice(), pr::Resid::Int, 0, k)
                } else {
                    (bits, pr::Resid::Int, 0, 0)
                }
            } else {
                let tz = ndic_ratio_lab::bits::common_trailing_zeros(bits);
                (bits, pr::Resid::Smag, tz, tz)
            };
            st[0] += lap(&mut t);
            let o = e9::encode(*v, vals, s, r, tz);
            let all = lap(&mut t);
            st[1] += all - o.enc_ms;
            st[2] += o.enc_ms;
            let side = Some((o.fitted.expect("a fitted chain"), r, k));
            let (payload, n) = match level {
                Some(l) => {
                    let b = if *bufs == Buffers::Fresh {
                        pco_compress(&o.words, false, *l, PcoDelta::None)
                    } else {
                        pco_compress_reuse(&o.words, *l)
                    };
                    pool::give(o.words);
                    let n = b.len();
                    (Payload::Bytes(b), n)
                }
                None => {
                    let n = o.words.len() * 4;
                    (Payload::Words(o.words), n)
                }
            };
            st[3] += lap(&mut t);
            Enc { payload, side, bytes: n + o.side_bytes + 2 }
        }
        Pipe::Pco(l) => {
            let b = pco_compress(bits, true, *l, PcoDelta::Auto);
            st[3] += lap(&mut t);
            Enc { bytes: b.len(), payload: Payload::Bytes(b), side: None }
        }
        Pipe::Repo(c) => {
            let b = series(c, s).encode(bytemuck::cast_slice(bits)).expect("encode");
            st[3] += lap(&mut t);
            Enc { bytes: b.len(), payload: Payload::Bytes(b), side: None }
        }
    }
}

fn decode(p: &Pipe, e: &Enc, s: &Shape, st: &mut Stages, target: &mut Vec<u32>) -> Vec<u32> {
    let mut t = Instant::now();
    match p {
        Pipe::Pred(v, _, bufs) => {
            let mut buf = Vec::new();
            let words: &[u32] = match &e.payload {
                Payload::Words(w) => w,
                Payload::Bytes(b) => {
                    if *bufs == Buffers::Fresh {
                        buf = pco_decompress(b, false);
                    } else {
                        buf = pool::dirty(s.len());
                        pco_decompress_into(b, &mut buf);
                    }
                    &buf
                }
            };
            st[3] += lap(&mut t);
            let (f, r, k) = e.side.as_ref().expect("side information");
            let int = *r == pr::Resid::Int;
            let tz = if int { 0 } else { *k };
            let mut out = match bufs {
                Buffers::Fresh => e9::decode(*v, f, words, s, *r, tz),
                Buffers::Reuse | Buffers::Into => {
                    let mut out = if *bufs == Buffers::Into { std::mem::take(target) } else { Vec::new() };
                    if out.len() != s.len() {
                        out = vec![0; s.len()];
                    }
                    e9::decode_into(*v, f, words, &mut out, s, *r, tz);
                    out
                }
            };
            pool::give(buf);
            st[2] += lap(&mut t);
            if int && *k > 0 {
                out.iter_mut().for_each(|b| *b = pr::int_shift(*b, *k as i32));
            }
            st[0] += lap(&mut t);
            out
        }
        Pipe::Pco(_) => {
            let Payload::Bytes(b) = &e.payload else { unreachable!() };
            let v = pco_decompress(b, true);
            st[3] += lap(&mut t);
            v
        }
        Pipe::Repo(c) => {
            let Payload::Bytes(b) = &e.payload else { unreachable!() };
            let v = series(c, s).decode(b).expect("decode");
            st[3] += lap(&mut t);
            bytemuck::pod_collect_to_vec(&v)
        }
    }
}

fn parse(spec: &str, shapes: &[[u64; 3]]) -> Result<Pipe> {
    if let Some(l) = spec.strip_prefix("pco") {
        return Ok(Pipe::Pco(l.parse()?));
    }
    if spec.starts_with("repo:") {
        return Ok(Pipe::Repo(shapes.iter().map(|&d| Ok((d, Series::new(spec, d, "float32")?))).collect::<Result<_>>()?));
    }
    let (v, b) = spec.split_once('+').unwrap_or((spec, ""));
    let (b, bufs) = if let Some(b) = b.strip_suffix("ri") {
        (b, Buffers::Into)
    } else if let Some(b) = b.strip_suffix('r') {
        (b, Buffers::Reuse)
    } else {
        (b, Buffers::Fresh)
    };
    let level = if b.is_empty() { None } else { Some(b.strip_prefix("pco").unwrap_or(b).parse()?) };
    Ok(Pipe::Pred(e9::Variant::parse(v)?, level, bufs))
}

/// Ties the calling thread to one logical processor: thread `i` of `n` gets
/// physical core `i` (logical `2i`), alternating between the two halves of the
/// machine, and the second logical processors only once every core is taken.
#[cfg(windows)]
#[allow(unsafe_code)]
fn pin(i: usize) {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadAffinityMask(thread: isize, mask: usize) -> usize;
    }
    let cores = std::thread::available_parallelism().map_or(1, usize::from) / 2;
    let k = i % cores;
    let core = k / 2 + (k % 2) * (cores / 2);
    // SAFETY: plain Win32 calls on the current thread's pseudo handle.
    let old = unsafe { SetThreadAffinityMask(GetCurrentThread(), 1usize << (2 * core + usize::from(i >= cores))) };
    assert_ne!(old, 0, "pinning failed");
}

#[cfg(not(windows))]
fn pin(_: usize) {}

/// Runs `f` once on every thread of the pool; returns the wall time in seconds
/// from the first start to the last end, and the stage sums.
fn timed<S: Send, R: Send>(workers: &rayon::ThreadPool, states: &mut [S], f: impl Fn(&mut S, &mut Stages) -> R + Sync) -> (f64, Stages, Vec<R>) {
    let gate = Barrier::new(states.len());
    let states: Vec<Mutex<&mut S>> = states.iter_mut().map(Mutex::new).collect();
    let res: Vec<(Instant, Instant, Stages, R)> = workers.broadcast(|c| {
        let mut s = states[c.index()].lock().expect("one thread each");
        let mut st = Stages::default();
        gate.wait();
        let a = Instant::now();
        let r = f(&mut s, &mut st);
        (a, Instant::now(), st, r)
    });
    let a = res.iter().map(|r| r.0).min().unwrap();
    let b = res.iter().map(|r| r.1).max().unwrap();
    let mut st = Stages::default();
    for r in &res {
        for (x, y) in st.iter_mut().zip(r.2) {
            *x += y;
        }
    }
    ((b - a).as_secs_f64(), st, res.into_iter().map(|r| r.3).collect())
}

/// See the module documentation.
pub fn bench(chunks: &[(Vec<u32>, Shape)], specs: &str, threads: &str, repeat: usize, pinned: bool, label: &str, out: &Path) -> Result<()> {
    if chunks.is_empty() {
        bail!("no chunks");
    }
    let mut shapes: Vec<[u64; 3]> = chunks.iter().map(|c| dims(&c.1)).collect();
    shapes.sort_unstable();
    shapes.dedup();
    let threads: Vec<usize> = threads.split(',').map(|t| Ok(t.trim().parse()?)).collect::<Result<_>>()?;
    let specs: Vec<(&str, Pipe)> = specs.split(',').map(|p| Ok((p, parse(p, &shapes)?))).collect::<Result<_>>()?;
    let mut sink = std::fs::OpenOptions::new().create(true).append(true).open(out)?;
    let raw: usize = chunks.iter().map(|c| c.0.len() * 4).sum();
    for &n in &threads {
        struct Worker {
            id: usize,
            data: Vec<(Vec<u32>, Shape)>,
            enc: Vec<Enc>,
            /// The caller's buffer of `ri`: its largest chunk's.
            target: Vec<u32>,
        }
        let mut ws: Vec<Worker> = (0..n).map(|id| Worker { id, data: chunks.to_vec(), enc: Vec::new(), target: Vec::new() }).collect();
        // One set of threads for the whole run, as rayon's pool under zarrs
        // and zarr-python's thread pool are.
        let workers = rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .start_handler(move |i| {
                if pinned {
                    pin(i);
                }
            })
            .build()?;
        // Rounds outside, pipelines inside, so drift hits all of them alike.
        for round in 0..repeat {
            for (name, p) in &specs {
                pool::ENABLED.store(!matches!(p, Pipe::Pred(_, _, Buffers::Fresh)), std::sync::atomic::Ordering::Relaxed);
                // Threads start on different chunks.
                let (es, est, _) = timed(&workers, &mut ws, |w, st| {
                    w.enc.clear();
                    for j in 0..w.data.len() {
                        let (b, s) = &w.data[(j + w.id) % w.data.len()];
                        w.enc.push(encode(p, b, s, st));
                    }
                });
                let (ds, dst, _) = timed(&workers, &mut ws, |w, st| {
                    for (j, e) in w.enc.iter().enumerate() {
                        let s = &w.data[(j + w.id) % w.data.len()].1;
                        let d = black_box(decode(p, e, s, st, &mut w.target));
                        if matches!(p, Pipe::Pred(_, _, Buffers::Into)) {
                            w.target = d;
                        }
                    }
                });
                // Untimed: every thread's streams decode to the input.
                let ok = if round == 0 {
                    let (_, _, r) = timed(&workers, &mut ws, |w, st| {
                        w.enc.iter().enumerate().all(|(j, e)| {
                            let (b, s) = &w.data[(j + w.id) % w.data.len()];
                            decode(p, e, s, st, &mut w.target) == *b
                        })
                    });
                    Some(r.iter().all(|&x| x))
                } else {
                    None
                };
                let bytes: usize = ws[0].enc.iter().map(|e| e.bytes).sum();
                let kept = workers.broadcast(|_| pool::kept() + pco_reuse::pool::kept()).into_iter().max().unwrap_or(0) as f64 / 1e6;
                let mb = (raw * n) as f64 / 1e6;
                let per = |s: Stages| s.map(|x| x / mb);
                let row = json!({
                    "data": label, "pipeline": name, "threads": n, "pinned": pinned, "round": round, "chunks": chunks.len(),
                    "raw_bytes_per_thread": raw, "enc_bytes": bytes, "ratio": raw as f64 / bytes as f64,
                    "enc_mb_s": mb / es, "dec_mb_s": mb / ds,
                    "enc_ms_per_mb": per(est), "dec_ms_per_mb": per(dst), "lossless": ok, "kept_mb": kept,
                });
                writeln!(sink, "{row}")?;
                eprintln!("{label} t{n} r{round} {name}: enc {:.0} MB/s, dec {:.0} MB/s, ratio {:.4}, lossless {ok:?}", mb / es, mb / ds, raw as f64 / bytes as f64);
                if ok == Some(false) {
                    bail!("{name}: not lossless");
                }
            }
        }
    }
    Ok(())
}
