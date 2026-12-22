//! Kept buffers change nothing: chunks of mixed shapes, on a work-stealing
//! pool, with every kept buffer overwritten with garbage in between.
#![allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]

use ndic_ratio_lab::entropy::{PcoDelta, pco_compress, pco_compress_reuse, pco_decompress_into};
use ndic_ratio_lab::predict::{self as pr, e9};
use ndic_ratio_lab::{Shape, pool};
use rayon::prelude::*;

/// Smooth noise, whole numbers, or (kind 2) with NaN and infinity in it.
fn volume(s: &Shape, seed: u32, kind: u32) -> Vec<u32> {
    let mut r = seed.wrapping_mul(2_654_435_761) | 1;
    let mut last = 0f32;
    (0..s.len())
        .map(|i| {
            r ^= r << 13;
            r ^= r >> 17;
            r ^= r << 5;
            last = 0.9 * last + (r % 2001) as f32 / 1000.0 - 1.0;
            match kind {
                1 => (last * 20.0).round() + 0.0,
                2 if i % 7919 == 7 => f32::NAN,
                2 if i % 9973 == 11 => f32::INFINITY,
                _ => last,
            }
            .to_bits()
        })
        .collect()
}

#[test]
fn reuse_is_invisible() {
    let shapes = [(34, 40, 60), (17, 64, 72), (40, 33, 50), (3, 40, 300), (48, 70, 41)];
    let variants = ["f32g20x16w1sq:auto14w8:fir2:v3", "f32d20:ryz14w8:fir2:v2", "f32d20:rxz14w8:fir2:v4", "f32g20x16w1sq:auto14w8:fir2:w"];
    let jobs: Vec<_> = (0..90u32).map(|i| (shapes[i as usize % 5], variants[i as usize / 5 % 4], i, i / 15 % 3)).collect();
    // What fresh buffers give.
    pool::ENABLED.store(false, std::sync::atomic::Ordering::Relaxed);
    let code = |&((z, y, x), v, seed, kind): &((usize, usize, usize), &str, u32, u32)| {
        let s = Shape::new(z, y, x);
        let bits = volume(&s, seed, kind);
        let v = e9::Variant::parse(v).unwrap();
        let r = if pr::integer_valued(&bits) { pr::Resid::Int } else { pr::Resid::Smag };
        let o = e9::encode(v, &bits, &s, r, 0);
        (s, bits, v, r, o)
    };
    let want: Vec<Vec<u8>> = jobs.par_iter().map(|j| pco_compress(&code(j).4.words, false, 8, PcoDelta::None)).collect();
    pool::ENABLED.store(true, std::sync::atomic::Ordering::Relaxed);
    let threads = rayon::ThreadPoolBuilder::new().num_threads(4).build().unwrap();
    let poison = || {
        pool::poison(&0xDEAD_BEEFu32);
        pool::poison(&f32::NAN);
        pool::poison(&[f32::NAN; 8]);
    };
    threads.install(|| {
        jobs.par_iter().zip(&want).for_each(|(j, want)| {
            poison();
            let (s, bits, v, r, o) = code(j);
            let got = pco_compress_reuse(&o.words, 8);
            assert!(got == *want, "{j:?}: other bytes");
            poison();
            pool::give(o.words);
            poison();
            let mut words = pool::dirty::<u32>(s.len());
            pco_decompress_into(&got, &mut words);
            let mut out = vec![0x7FC0_1234u32; s.len()];
            e9::decode_into(v, o.fitted.as_ref().unwrap(), &words, &mut out, &s, r, 0);
            assert!(out == bits, "{j:?}: not lossless");
            pool::give(words);
        });
        assert!(threads.broadcast(|_| pool::kept()).into_iter().any(|k| k > 0), "nothing was kept");
    });
}
