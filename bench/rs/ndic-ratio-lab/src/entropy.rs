//! LZ backends, and pcodec.

/// zstd at `level`.
///
/// # Panics
/// On a zstd error, which only an invalid level produces.
#[must_use]
pub fn zstd_compress(data: &[u8], level: i32) -> Vec<u8> {
    zstd::bulk::compress(data, level).expect("zstd compress")
}

/// Inverse of [`zstd_compress`] for an output of `len` bytes.
///
/// # Panics
/// On a corrupt stream.
#[must_use]
pub fn zstd_decompress(data: &[u8], len: usize) -> Vec<u8> {
    zstd::bulk::decompress(data, len).expect("zstd decompress")
}

/// LZ4 block format with the decoded size prepended.
#[must_use]
pub fn lz4_compress(data: &[u8]) -> Vec<u8> {
    lz4_flex::block::compress_prepend_size(data)
}

/// Inverse of [`lz4_compress`].
///
/// # Panics
/// On a corrupt stream.
#[must_use]
pub fn lz4_decompress(data: &[u8]) -> Vec<u8> {
    lz4_flex::block::decompress_size_prepended(data).expect("lz4 decompress")
}

/// How pcodec chooses its delta encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcoDelta {
    /// pcodec's own choice (`DeltaSpec::Auto`, the default numcodecs uses).
    Auto,
    /// `DeltaSpec::TryConv1(order)`: a least-squares fitted 1D predictor over
    /// the previous `order` numbers.
    Conv1(usize),
    /// `DeltaSpec::NoOp`.
    None,
}

/// pcodec 8-style coding of prediction misses with the working buffers kept
/// per thread (the patched copy of `pco`; same format, same bytes).
///
/// # Panics
/// On a pcodec error.
#[must_use]
pub fn pco_compress_reuse(words: &[u32], level: usize) -> Vec<u8> {
    let mut c = pco_reuse::ChunkConfig::default();
    c.compression_level = level;
    c.delta_spec = pco_reuse::DeltaSpec::NoOp;
    pco_reuse::standalone::simple_compress(words, &c).expect("pco compress")
}

/// Decodes into a buffer of the known length.
///
/// # Panics
/// On a corrupt stream or another length.
pub fn pco_decompress_into(data: &[u8], out: &mut [u32]) {
    let p = pco_reuse::standalone::simple_decompress_into(data, out).expect("pco decompress");
    assert!(p.finished && p.n_processed == out.len(), "length");
}

fn pco_config(level: usize, delta: PcoDelta) -> pco::ChunkConfig {
    let mut c = pco::ChunkConfig::default();
    c.compression_level = level;
    c.delta_spec = match delta {
        PcoDelta::Auto => pco::DeltaSpec::Auto,
        PcoDelta::Conv1(k) => pco::DeltaSpec::TryConv1(k),
        PcoDelta::None => pco::DeltaSpec::NoOp,
    };
    // Mode and paging stay at their defaults: automatic mode detection, and
    // pages of up to 2^18 numbers, as `numcodecs.pcodec` writes them.
    c
}

/// pcodec (`pco` standalone format) over 32-bit words, read as `f32` when
/// `as_float` (so its float modes apply) and as `u32` otherwise.
///
/// # Panics
/// On a pcodec error.
#[must_use]
pub fn pco_compress(words: &[u32], as_float: bool, level: usize, delta: PcoDelta) -> Vec<u8> {
    let c = pco_config(level, delta);
    if as_float {
        let f: Vec<f32> = words.iter().map(|&w| f32::from_bits(w)).collect();
        pco::standalone::simple_compress(&f, &c).expect("pco compress")
    } else {
        pco::standalone::simple_compress(words, &c).expect("pco compress")
    }
}

/// Inverse of [`pco_compress`].
///
/// # Panics
/// On a corrupt stream.
#[must_use]
pub fn pco_decompress(data: &[u8], as_float: bool) -> Vec<u32> {
    if as_float {
        let f: Vec<f32> = pco::standalone::simple_decompress(data).expect("pco decompress");
        f.iter().map(|v| v.to_bits()).collect()
    } else {
        pco::standalone::simple_decompress(data).expect("pco decompress")
    }
}
