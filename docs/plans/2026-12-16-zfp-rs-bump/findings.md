# Findings: `zfp-rs` 1.0.1 bump (issue #57)

## Where this record lives

- The run's plan slug is `task`, but `docs/plans/task/` already holds the planning record
  of pull request #53 (htj2k precincts): this run's branch was started on top of that
  pull request's branch, not on `main`. That record is left untouched and this one is in
  its own directory.
- Consequence for whoever opens the pull request: the branch diff against `main` contains
  all of #53 as well. Only the files listed in progress.md belong to this task.

## Scope

- `zfp_rs` is imported in one file: `crates/ndic-zfp/src/lib.rs`. `chunk.rs`, `ndic-zarr`,
  the bindings and the bench layer reach ZFP only through `ndic_zfp`.
- `zfp-rs` 1.0.1 declares `rust-version = 1.89`; the workspace MSRV is 1.98. It brings one
  new package into `Cargo.lock`: `inherent` 1.0.14, a proc macro (`rust-version = 1.71`).

## What the 1.0 API changed for this crate

| 0.1 | 1.0 | Port |
| --- | --- | --- |
| `ZfpScalarType::{Int32, Int64, Float, Double}` | `{I32, I64, F32, F64}` | renamed |
| `ZfpStreamAlignment::None` | `Unaligned` | renamed |
| `ZfpConfig::fixed_rate` returns `ZfpConfig` | `Result<_, ZfpConfigError>` | `ZfpMode::config` returns `Result`; the error is `Error::InvalidArgument` |
| `ZfpField::new`, `ZfpFieldMut::new` return the field | `Result<_, ZfpFieldError>` | `Error::InvalidArgument` |
| the field constructors need a `[usize; N]` of the field's rank | accept the zero-padded `[usize; 4]` | the two `match shape.len()` are gone: `rev_dims(shape)` is passed as it is |
| `maximum_size(ty, &[usize])` returns `0` on failure | `maximum_size(ty, impl ZfpDims)` returns `None` | `rev_dims(shape)`, `ok_or_else` |
| `ZfpBitStream::new` returns the stream | `Result<_, ZfpAllocError>` | `Error::InvalidArgument` |
| `write_header(&config, &field, mask)` returns `0` on failure | takes `&field.metadata()`, returns `Result` | `Error::InvalidArgument` |
| `from_buffer`, `into_vec` | `from_words`, `into_bytes` (a `Result`) | renamed |

`read_header`, `decompress`, `seek_read`, `mode_bits`, `max_bits` and the `ZfpHeader`
fields are unchanged. `ndic-zfp`'s own items are unchanged, but its public `ZfpElement`
has `zfp_rs::ZfpScalar` as its supertrait, and 1.0 replaced that trait's `scalar_type()`
with the constant `SCALAR_TYPE`. Generic code calling `T::scalar_type()` on a
`T: ZfpElement` no longer compiles, so the bump is a breaking change.

## Byte identity and decode behaviour (checked against the old build)

A scratch crate outside the repository linked both builds of `ndic-zfp` (HEAD over
`zfp-rs` 0.1.1, the working tree over 1.0.1) and compared them over `i32`, `i64`, `f32`,
`f64` × six shapes (1D to 4D, with partial blocks, a single full `4⁴` block and
`[1, 1, 1, 1]`) × reversible, fixed precision, fixed accuracy and 30 fixed rates from
0.001 to 1e300:

- **Encode:** 602 configurations both builds accept, 602 byte-identical streams.
- **Decode:** for each of those streams, the stream itself, every truncation of it (each
  byte length from 0 up), a flipped byte at each of the first 48 offsets, and 8 bytes of
  padding: 794 812 decodes, each with the same outcome in both builds (both an error, or
  both the same samples). No panic in either.
- **Refused now, accepted before:** 190 configurations, all of them fixed rates. See below.

The scratch crate is not committed: it needs the old source tree beside the new one.
`fixtures/zfp/checksums.json` and the pinned chunk fixture pass unchanged.

## Fixed rates 1.0 refuses

`ZfpConfig::fixed_rate` computes a block's budget as `floor(rate × 4^d + 0.5)` bits,
raised to the block header for float types, and returns `ZfpConfigError::InvalidRate`
unless it is in `1..=16658` (`ZFP_MAX_BITS`). `ZfpMode::validate` already refuses a rate
that is not positive and finite, so what is newly refused is:

- an integer type at a rate that rounds to no bits (`rate × 4^d < 0.5`): 0.1 wrote a
  stream with a zero budget, whose header its own changelog says did not round-trip;
- a budget above 16658 bits: a rate above about 4164 in 1D, 1041 in 2D, 260 in 3D and
  65 in 4D. Each is more bits per value than any sample type holds.

A stream 0.1 wrote at such a rate is no longer readable: the decoder builds the same
configuration and gets the same error. `validate` does not know the type or the rank, so
it still passes these rates, and the error comes from `compress`, `decompress`,
`BrickIndex::fixed_rate` and `BrickReader::fixed_rate`. The Python and TypeScript codecs
check only "positive and finite" themselves and report the Rust error as an exception.

0.1 did write and read back budgets of 16659 to 32768 bits (4D `f64` at rates 66 and
128, checked in the Codex review). The Codex pass kept them with a fallback to
`ZfpConfig::expert`; the Claude pass removed it again: the issue asks for these rates to
become `InvalidArgument`, such a chunk is larger than its raw samples, and the fallback
copied a private rounding formula of `zfp-rs`.

The 602 byte-identical streams above have no lossy float block below 2^-98 (`f32`) or
2^-962 (`f64`). Such a block is a documented difference in 1.0 (its
`docs/differences-from-c.md`, zfp issue #119): 0.1 and C lose its values, 1.0 keeps
them, so the bytes differ. The decoder, unchanged and matching C, still gives zeros for a
lossy block below 2^-120 (`f32`) or 2^-1013 (`f64`). Four `f32` samples of 2^-110 at rate 8 decode to −2^-108 from
0.1's stream and to 2^-110 from 1.0's, in either build and in C.

## Truncated streams

1.0's `decompress` returns `ZfpDecompressionError::Truncated` when decoding loads a word
past the end of the buffer. `padded_stream` still zero-pads the buffer to
`maximum_size`, the most the configuration can write, so decoding never leaves it and
`Truncated` does not fire: a truncated stream behaves exactly as it did (the decode
comparison above includes every truncation length). A fixed-rate stream of the wrong
length is refused by the exact-size check before decoding; in the other modes the missing
tail reads as zeros, as before.

Not done, on purpose: dropping the padding so that 1.0 reports truncation in the
variable-rate modes. It would turn some decodes that succeed today into errors, which is
a behaviour change this bump does not need. If it is wanted, `padded_stream` shrinks to
`ZfpBitStream::from_bytes` and the `Truncated` error maps to `Error::Codestream`.

## The 4D benchmark

- The Python lane the issue names (`nd_zfp/encode_tczyx_corrf32_32mib`) chunks
  `(t, c, z, y, x)` as `(4, 1, 16, 128, 128)`; `reshape` drops the singleton, so ZFP sees a
  4D field `[4, 16, 128, 128]`.
- `zfp/chunk_encode_f32_tzyx_4x16x64x64` encodes that field with `y` and `x` halved: two
  of the bench's `[32, 64, 64]` volumes back to back, which differ in their noise.
  `correlated_volume_f32_bytes(1)` returns the bytes it always did, so the three existing
  `zfp/*` records are still comparable with the base.
- A new benchmark is ungated in the pull request that adds it
  (`docs/development/benchmarking.md`), so no baseline file is added.

## Seen on the way, not changed

- `cargo doc --workspace --no-deps` passes, as CI runs it, but prints six rustdoc
  warnings in `ndic-lift` and `ndic-htj2k` (links to private or missing items). None is
  in a file this task touches.
