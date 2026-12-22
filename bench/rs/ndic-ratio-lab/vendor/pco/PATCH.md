# Changes to pco 1.1.0

This is [pcodec](https://github.com/pcodec/pcodec)'s `pco` crate, version 1.1.0, Apache-2.0 (see `LICENSE`), with one change: large
working buffers are kept per thread and reused for the next chunk. The compressed bytes are the same.

- New: `src/pool.rs`
- Changed: `src/lib.rs`, `src/chunk_latent_compressor.rs`, `src/compression_intermediates.rs`, `src/mode/classic.rs`,
  `src/wrapped/chunk_compressor.rs`

It is here only for the prototype and is meant to be offered upstream.
