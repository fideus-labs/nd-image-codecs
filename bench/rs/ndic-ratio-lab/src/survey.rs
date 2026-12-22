//! Every codec on one sample: compressed size of each chunk, whole-pipeline
//! speed with a fixed number of threads (one chunk per thread, memory to
//! memory), and the memory the process needs on top of its input.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use rayon::ThreadPool;
use serde_json::json;

use ndic_ratio_lab::entropy::{pco_compress_reuse, pco_decompress_into};
use ndic_ratio_lab::predict::{self as pr, e9};
use ndic_ratio_lab::repo::Series;
use ndic_ratio_lab::{Shape, pool};

/// Element types of the sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Dtype {
    F32,
    U16,
    U8,
}

impl Dtype {
    pub fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "float32" => Self::F32,
            "uint16" => Self::U16,
            "uint8" => Self::U8,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Self::F32 => "float32",
            Self::U16 => "uint16",
            Self::U8 => "uint8",
        }
    }
}

/// One chunk, its bytes held in words so that floats are aligned.
pub struct Item {
    pub run: String,
    pub image: String,
    pub index: Vec<u64>,
    pub words: Vec<u32>,
    pub len: usize,
    pub shape: Shape,
    pub dtype: Dtype,
    /// What the store holds for it today.
    pub stored: u64,
}

impl Item {
    fn bytes(&self) -> &[u8] {
        &bytemuck::cast_slice(&self.words)[..self.len]
    }

    fn key(&self) -> (Dtype, [u64; 3]) {
        (self.dtype, [self.shape.nz as u64, self.shape.ny as u64, self.shape.nx as u64])
    }
}

enum Codec {
    Series(BTreeMap<(Dtype, [u64; 3]), Series>),
    /// The fitted predictor, then pcodec at a level.
    Predict(e9::Variant, usize),
}

struct Enc {
    payload: Vec<u8>,
    side: Option<(e9::Fitted, pr::Resid, u32, usize)>,
}

impl Enc {
    fn size(&self) -> usize {
        self.payload.len() + self.side.as_ref().map_or(0, |s| s.3 + 2)
    }
}

enum Dec {
    Words(Vec<u32>),
    Bytes(Vec<u8>),
}

impl Dec {
    fn bytes(&self) -> &[u8] {
        match self {
            Self::Words(w) => bytemuck::cast_slice(w),
            Self::Bytes(b) => b,
        }
    }
}

fn encode(c: &Codec, it: &Item) -> Enc {
    match c {
        Codec::Series(m) => Enc { payload: m[&it.key()].encode(it.bytes()).expect("encode"), side: None },
        Codec::Predict(v, level) => {
            let s = &it.shape;
            // Integers are predicted as the same whole numbers in float32.
            let mut own = Vec::new();
            match it.dtype {
                Dtype::F32 => {}
                Dtype::U16 => {
                    own = pool::take(s.len());
                    own.extend(bytemuck::cast_slice::<u8, u16>(it.bytes()).iter().map(|&x| f32::from(x).to_bits()));
                }
                Dtype::U8 => {
                    own = pool::take(s.len());
                    own.extend(it.bytes().iter().map(|&x| f32::from(x).to_bits()));
                }
            }
            let bits: &[u32] = if it.dtype == Dtype::F32 { &it.words } else { &own };
            let (r, k) = if pr::integer_valued(bits) {
                (pr::Resid::Int, pr::int_trailing_zeros(bits))
            } else {
                (pr::Resid::Smag, ndic_ratio_lab::bits::common_trailing_zeros(bits))
            };
            let int = r == pr::Resid::Int;
            if int && k > 0 {
                let mut t = pool::take(s.len());
                t.extend(bits.iter().map(|&b| pr::int_shift(b, -(k as i32))));
                pool::give(std::mem::replace(&mut own, t));
            }
            let vals: &[u32] = if own.is_empty() { &it.words } else { &own };
            let o = e9::encode(*v, vals, s, r, if int { 0 } else { k });
            pool::give(own);
            let payload = pco_compress_reuse(&o.words, *level);
            pool::give(o.words);
            Enc { payload, side: Some((o.fitted.expect("fitted"), r, k, o.side_bytes)) }
        }
    }
}

fn decode(c: &Codec, e: &Enc, it: &Item) -> Dec {
    match c {
        Codec::Series(m) => Dec::Bytes(m[&it.key()].decode(&e.payload).expect("decode")),
        Codec::Predict(v, _) => {
            let s = &it.shape;
            let (f, r, k, _) = e.side.as_ref().expect("side information");
            let int = *r == pr::Resid::Int;
            let mut words = pool::dirty::<u32>(s.len());
            pco_decompress_into(&e.payload, &mut words);
            // The caller's chunk: new for floats, else a kept buffer to convert from.
            let mut out = if it.dtype == Dtype::F32 { vec![0u32; s.len()] } else { pool::dirty(s.len()) };
            e9::decode_into(*v, f, &words, &mut out, s, *r, if int { 0 } else { *k });
            pool::give(words);
            if int && *k > 0 {
                out.iter_mut().for_each(|b| *b = pr::int_shift(*b, *k as i32));
            }
            match it.dtype {
                Dtype::F32 => Dec::Words(out),
                Dtype::U16 => {
                    let b = out.iter().flat_map(|&b| (f32::from_bits(b) as u16).to_le_bytes()).collect();
                    pool::give(out);
                    Dec::Bytes(b)
                }
                Dtype::U8 => {
                    let b = out.iter().map(|&b| f32::from_bits(b) as u8).collect();
                    pool::give(out);
                    Dec::Bytes(b)
                }
            }
        }
    }
}

fn parse(spec: &str, items: &[Item]) -> Result<Codec> {
    // `bits:repo:...`: the series for int32 over the same bytes.
    let (name, bits) = spec.strip_prefix("bits:").map_or((spec, false), |n| (n, true));
    if name.starts_with("repo:") {
        let mut m = BTreeMap::new();
        for it in items {
            let (d, s) = it.key();
            if let std::collections::btree_map::Entry::Vacant(e) = m.entry((d, s)) {
                e.insert(Series::new(name, s, if bits && d == Dtype::F32 { "int32" } else { d.name() })?);
            }
        }
        return Ok(Codec::Series(m));
    }
    let Some((v, l)) = spec.split_once("+pco") else { bail!("{spec}: unknown codec") };
    Ok(Codec::Predict(e9::Variant::parse(v)?, l.parse()?))
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod os {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        quota: [usize; 4],
        pagefile: usize,
        peak_pagefile: usize,
        private: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetCurrentThread() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
        fn SetThreadAffinityMask(thread: isize, mask: usize) -> usize;
        fn SetPriorityClass(process: isize, class: u32) -> i32;
    }

    /// (working set, private commit) in bytes.
    pub fn memory() -> (usize, usize) {
        let cb = size_of::<Counters>() as u32;
        let mut c = Counters { cb, ..Default::default() };
        // SAFETY: `c` is a PROCESS_MEMORY_COUNTERS_EX of the size passed.
        assert_ne!(unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &raw mut c, cb) }, 0);
        (c.ws, c.private)
    }

    /// Keeps the calling thread off the second logical processor of every
    /// core; which core it runs on stays the scheduler's choice.
    pub fn one_per_core() {
        let n = std::thread::available_parallelism().map_or(2, usize::from);
        let mask = (0..n / 2).fold(0usize, |m, c| m | 1 << (2 * c));
        // SAFETY: plain Win32 call on this thread.
        assert_ne!(unsafe { SetThreadAffinityMask(GetCurrentThread(), mask) }, 0);
    }

    /// Below normal priority, so the PC stays usable.
    pub fn polite() {
        // SAFETY: plain Win32 call on this process.
        unsafe { SetPriorityClass(GetCurrentProcess(), 0x4000) };
    }
}

/// Calls `f` for every item on the pool, next item to the next free thread.
/// Returns (wall seconds, busy seconds of all threads).
fn drive(pool: &ThreadPool, n: usize, f: impl Fn(usize) + Sync) -> (f64, f64) {
    let next = AtomicUsize::new(0);
    let t = Instant::now();
    let busy = pool.broadcast(|_| {
        let t = Instant::now();
        while let i = next.fetch_add(1, Ordering::Relaxed)
            && i < n
        {
            f(i);
        }
        t.elapsed().as_secs_f64()
    });
    (t.elapsed().as_secs_f64(), busy.into_iter().sum())
}

/// Peak (working set, commit) above the start while `f` runs, polled.
fn peak(f: impl FnOnce()) -> [f64; 2] {
    let stop = AtomicBool::new(false);
    let start = os::memory();
    std::thread::scope(|s| {
        let h = s.spawn(|| {
            let mut top = start;
            while !stop.load(Ordering::Relaxed) {
                let m = os::memory();
                top = (top.0.max(m.0), top.1.max(m.1));
                std::thread::sleep(Duration::from_micros(500));
            }
            top
        });
        f();
        stop.store(true, Ordering::Relaxed);
        let top = h.join().expect("sampler");
        [(top.0 - start.0) as f64 / 1e6, (top.1 - start.1) as f64 / 1e6]
    })
}

fn workers(n: usize) -> Result<ThreadPool> {
    Ok(rayon::ThreadPoolBuilder::new().num_threads(n).start_handler(|_| os::one_per_core()).build()?)
}

/// See the module documentation. `memory`: measure memory only (one codec per
/// process, so none inherits another's heap).
#[allow(clippy::too_many_arguments)]
pub fn survey(mut items: Vec<Item>, specs: &str, threads: usize, repeat: usize, memory: bool, label: &str, out: &Path) -> Result<()> {
    os::polite();
    if items.is_empty() {
        bail!("no chunks");
    }
    items.sort_by_key(|i| std::cmp::Reverse(i.len));
    let raw: usize = items.iter().map(|i| i.len).sum();
    let specs: Vec<(&str, Codec)> = specs.split(',').map(|s| Ok((s, parse(s, &items)?))).collect::<Result<_>>()?;
    let mut sink = std::fs::OpenOptions::new().create(true).append(true).open(out)?;
    eprintln!("{label}: {} chunks, {:.0} MB", items.len(), raw as f64 / 1e6);
    if memory {
        let [(name, c)] = specs.as_slice() else { bail!("one codec per process for memory") };
        let pool = workers(threads)?;
        let enc = peak(|| {
            drive(&pool, items.len(), |i| drop(std::hint::black_box(encode(c, &items[i]))));
        });
        drop(pool);
        // Encoded on threads that end before decoding is measured.
        let pool = workers(threads)?;
        let es: Vec<Mutex<Option<Enc>>> = items.iter().map(|_| Mutex::new(None)).collect();
        drive(&pool, items.len(), |i| *es[i].lock().unwrap() = Some(encode(c, &items[i])));
        drop(pool);
        std::thread::sleep(Duration::from_millis(200));
        let es: Vec<Enc> = es.into_iter().map(|e| e.into_inner().unwrap().unwrap()).collect();
        let pool = workers(threads)?;
        let dec = peak(|| {
            drive(&pool, items.len(), |i| drop(std::hint::black_box(decode(c, &es[i], &items[i]))));
        });
        let chunk = items[0].len as f64 / 1e6;
        let row = json!({"kind": "memory", "data": label, "codec": name, "threads": threads, "chunks": items.len(), "chunk_mb": chunk,
            "enc_ws_mb": enc[0], "enc_commit_mb": enc[1], "dec_ws_mb": dec[0], "dec_commit_mb": dec[1]});
        writeln!(sink, "{row}")?;
        eprintln!("{label} {name}: encode +{:.0} MB, decode +{:.0} MB ({threads} chunks of {chunk:.1} MB at once)", enc[0], dec[0]);
        return Ok(());
    }
    let pool = workers(threads)?;
    for round in 0..repeat {
        for (name, c) in &specs {
            let es: Vec<Mutex<Option<Enc>>> = items.iter().map(|_| Mutex::new(None)).collect();
            let (ew, eb) = drive(&pool, items.len(), |i| *es[i].lock().unwrap() = Some(encode(c, &items[i])));
            let es: Vec<Enc> = es.into_iter().map(|e| e.into_inner().unwrap().unwrap()).collect();
            let (dw, db) = drive(&pool, items.len(), |i| drop(std::hint::black_box(decode(c, &es[i], &items[i]))));
            if round == 0 {
                // Untimed: exactness.
                let bad = AtomicUsize::new(0);
                drive(&pool, items.len(), |i| {
                    if decode(c, &es[i], &items[i]).bytes() != items[i].bytes() {
                        bad.fetch_add(1, Ordering::Relaxed);
                    }
                });
                for (e, it) in es.iter().zip(&items) {
                    let row = json!({"kind": "size", "data": label, "codec": name, "run": it.run, "image": it.image, "chunk": it.index,
                        "dtype": it.dtype.name(), "raw": it.len, "enc": e.size(), "stored": it.stored});
                    writeln!(sink, "{row}")?;
                }
                let bad = bad.into_inner();
                writeln!(sink, "{}", json!({"kind": "exact", "data": label, "codec": name, "chunks": items.len(), "bad": bad}))?;
                if bad > 0 {
                    eprintln!("{label} {name}: {bad} chunks NOT LOSSLESS");
                }
            }
            let enc: usize = es.iter().map(Enc::size).sum();
            let mb = raw as f64 / 1e6;
            let t = threads as f64;
            let row = json!({"kind": "speed", "data": label, "codec": name, "threads": threads, "round": round, "raw": raw, "enc": enc,
                "enc_mb_s": mb * t / eb, "dec_mb_s": mb * t / db, "enc_wall_mb_s": mb / ew, "dec_wall_mb_s": mb / dw});
            writeln!(sink, "{row}")?;
            eprintln!("{label} r{round} {name}: ratio {:.3}, enc {:.0}, dec {:.0} MB/s", raw as f64 / enc as f64, mb * t / eb, mb * t / db);
        }
    }
    Ok(())
}
