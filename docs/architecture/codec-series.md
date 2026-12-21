---
title: Codec Series (the builder)
short_title: Codec Series
description: A codec series is a complete Zarr v3 codec pipeline assembled from an array's axis metadata; the codec_series builder is the primary entry point for users.
---

**Crate:** [`ndic-zarr`](https://github.com/fideus-labs/nd-image-codecs/tree/main/crates/ndic-zarr) (`series` module) · mirrored in
the Python and TypeScript bindings

A **codec series** is a complete Zarr v3 codec pipeline — a `transpose`
followed by decorrelation and a plane/block codec — that nd-image-codecs
assembles from an array's axis metadata. The `codec_series` builder is pure
metadata, implemented three times over and cross-checked byte-identical in CI,
and it is the primary entry point for users.

## Inputs

| Input | Meaning |
| --- | --- |
| **axes** | One `(index, name)` pair per array dimension. `index` is the dimension's position in the array shape; `name` is its axis identifier (`"t"`, `"c"`, `"z"`, `"y"`, `"x"`, or any custom NGFF axis name). `x` and `y` are required. |
| **chunk_shape** | Chunk size per dimension (indexed by dimension index). A chunk size of 1 means the axis is *not grouped* within a chunk. |
| **dtype** | Zarr v3 data-type name, e.g. `"uint16"`, `"float32"`. |
| **family** | `nd-delta`, `nd-lift-ht`, or `nd-zfp`. |
| **decorrelate** | Optional override of which dimensions get a cross-axis transform (see below). |
| family tuning | `lift` kind, `xy_levels`, `reversible`, `delta_backend`, `zfp_rate`. |

## Axis roles

| Axis | Role | Default treatment |
| --- | --- | --- |
| `x` | Fastest spatial axis | Innermost; decorrelated by the 2D plane codec — **never** a cross-axis transform target |
| `y` | Second spatial axis | Second-innermost; likewise off-limits to `nd_lift` |
| `z` | Depth / slices | Grouped just above `yx`; **decorrelated by default** when chunk size > 1 |
| `t` | Time | Grouped just above `z` **only when its chunk size > 1**; decorrelated by default in that case; otherwise kept leading and untouched |
| `c` | Channel | Leading, untransformed by default (channels are often uncorrelated); opt in with a decorrelation override |
| other | Custom NGFF axes | Leading, untransformed by default |

## Transpose rule

The builder targets the order

```text
[ leading dims (original order) … , extra decorrelated dims … , (t), (z), y, x ]
```

- The fastest-moving dimensions are moved into `(z)yx` order.
- `t` is placed immediately before `z` (or before `y` if there is no `z`)
  **only when its chunk size is not 1** *and* it is in the decorrelation set —
  i.e. when it is actually being grouped and transformed. Otherwise `t` stays
  with the leading dimensions.
- If the target order equals the identity, **no `transpose` codec is emitted**.

## Decorrelation-axis selection

By default the decorrelation set is: `z` (when its chunk size > 1), and `t`
(when its chunk size > 1). Overrides:

| Override | Effect |
| --- | --- |
| **Defaults** | `z` and grouped `t`, as above. |
| **Exact([indices])** | Use exactly these dimension indices; replaces the defaults. Use this to, e.g., decorrelate a correlated channel axis only. |
| **Adjust{add, remove}** | Start from the defaults, add the `add` indices, drop the `remove` indices. |

`x` and `y` can never be decorrelation targets — the 2D plane codec already
decorrelates them — and the builder returns an error if they are requested.

## Per-family tails

**nd-delta** — built entirely from existing Zarr codecs:

```text
transpose → numcodecs.delta → bytes(little) → blosc(cname=zstd|lz4, shuffle=bitshuffle, clevel=5)
```

> **numcodecs.delta caveat.** `numcodecs.delta` differences the *flattened*
> chunk in C order, so it only decorrelates along the **fastest** axis. The
> builder therefore places the single chosen delta axis **last** (fastest) in
> the transpose — a different placement than nd-lift-ht/nd-zfp, which keep the
> spatial `yx` innermost. The default delta axis is `z` if grouped, else `t` if
> grouped. This is a deliberate trade-off: nd-delta reuses a stock, portable
> codec at the cost of decorrelating only one axis.

For `float32` and `float64` the series has no `numcodecs.delta`:

```text
transpose → bytes(little) → blosc(cname=zstd|lz4, shuffle=bitshuffle, clevel=5)
```

`numcodecs.delta` subtracts and adds back in IEEE arithmetic, which is sure to
be exact only while neighbouring values stay within a factor of two of each
other. Beyond that a difference can round, and because decoding is a running
sum, the error can carry on into later values of the chunk until another
rounding happens to cancel it. Zeros, sign changes and large jumps all set it
off: on float images computed from real slides, a majority of the values read
back changed in 12 of 15 cases. Without the delta a float chunk reads back bit
for bit, signed zeros and NaN included, but nothing decorrelates it across `z`
or `t`.

That holds for every chunk the writer passes to the codecs. By default
zarr-python stores no chunk whose values all equal the fill value, and it counts
any NaN equal to a NaN `fill_value`. A chunk of NaNs then reads back as the fill
value's NaN, whatever payload it was written with. zarr-python 3.1.0 also
counts `-0.0` equal to a `0.0` fill value, so a chunk of `-0.0` reads back as
`+0.0`; 3.4.2 compares zeros by bit pattern and keeps the sign.
Pass `config={"write_empty_chunks": True}` to `zarr.create_array` to keep the
payloads and the signs. zarrs skips a chunk only when its bytes equal the fill
value's, and zarrita writes every chunk, so neither of them loses either.

With no delta, a float series transforms no axis, so its decorrelation set is
empty whatever the overrides. They are still checked (`x` or `y` is an error,
as for every family) but change nothing. By the transpose rule `t` then stays
with the leading dimensions, and the only reorder left brings `(z)yx` last: a
`tczyx` array needs no `transpose` at all. Grouping the leading axes would
cost a copy of the chunk on every write and read, for no gain: blosc
compresses its blocks one by one, and on synthetic float stacks the two orders
store the same bytes in total.

For float data whose `z`/`t` correlation should be used, choose **nd-zfp**: its
default `reversible` mode is also bit-for-bit lossless and its block transform
spans up to four axes. Reading it needs a `zfp` codec implementation, where a
float nd-delta series needs only stock Zarr codecs.

**nd-lift-ht**:

```text
transpose → nd_lift{transforms:[…per decorrelation axis…]} → htj2k{xy_levels, reversible, progression:RPCL, index:true}
```

Each `nd_lift` transform records the axis **name**, its **post-transpose
dimension index**, the lift **kind**, the number of **levels**, and a **group**
size. If the decorrelation set is empty, the `nd_lift` codec is omitted and the
series is just the `htj2k` plane codec.

`xy_levels` is a maximum. The builder lowers it for a small chunk plane to
`floor(log2(y × x) / 2) − 3` levels, so the lowest resolution keeps about 64
samples: 3 levels for a 64×64 plane, 4 for 128×128, and the requested 5 from
256×256. Deeper levels leave bands so small that their fixed costs outweigh
their bits, and the plane codes slower and larger. A 64×64 plane codes 7%
faster and decodes 9% faster at 3 levels than at 5, and slightly smaller.

**nd-zfp**:

```text
transpose → reshape{shape}? → zfp{mode, [rate]}
```

The `reshape` codec appears when the (post-transpose) chunk shape contains
singleton dimensions: its `shape` is a list of contiguous input-dimension
groups, one per non-singleton dimension, each absorbing the singletons
before it (trailing singletons merge into the final group) — so the chunk
reaching `zfp` is a direct 1–4D field, as the registered codec specifies.
Requesting more than 4 non-singleton chunk dimensions is an error — reduce
the chunking or split the array.

## Output

`codec_series` returns a list of Zarr v3 codec metadata objects, in application
order, ready to serialize into array metadata. Example (`t,c,z,y,x` uint16,
chunks `8,1,32,256,256`, nd-lift-ht):

```json
[
  { "name": "transpose", "configuration": { "order": [1, 0, 2, 3, 4] } },
  { "name": "nd_lift", "configuration": { "version": "0.1", "transforms": [
      { "axis": "t", "dimension": 1, "kind": "lift53", "levels": 2, "group": 0 },
      { "axis": "z", "dimension": 2, "kind": "lift53", "levels": 2, "group": 0 }
  ] } },
  { "name": "htj2k", "configuration": { "xy_levels": 5, "reversible": true, "progression": "RPCL", "index": true } }
]
```

## Three implementations, one behavior

The builder exists in Rust (`ndic_zarr::series::codec_series`), pure Python
(`nd_image_codecs.codec_series`), and pure TypeScript (`codecSeries`). The
Python and TypeScript versions work with **no native module built**, so metadata
authoring and pipeline validation are available everywhere. CI runs the same
matrix of inputs through all three and asserts byte-identical JSON — any change
to one must be mirrored in the others.

## Testing

- Rust unit tests in `series.rs` cover: t/z grouping, t-chunk-of-1 staying
  leading, XYZ→ZYX transpose, delta-axis-moves-fastest, no delta and no
  decorrelation for floats, exact/remove overrides, rejection of `x`/`y`
  decorrelation, and the ZFP dimension cap.
- The shared fixture matrix (`fixtures/codec-series/matrix.json`, generated by
  `scripts/gen-series-fixtures.py`) runs through all three implementations:
  Rust (`crates/ndic-zarr/tests/series_matrix.rs`), Python
  (`bindings/python/nd-image-codecs/tests/test_codec_series_matrix.py`), and
  TypeScript (`bindings/typescript/test/codec-series.test.ts`), plus the
  three-way equality check `scripts/ci/check-series-equality.py` in CI.
- nd-delta pipelines authored by the builder round-trip real data through
  `zarr-python` (`tests/test_nd_delta_roundtrip.py`), float arrays bit for
  bit, and the third-party
  `imagecodecs` lanes (`tests/test_imagecodecs_interop.py`) run alongside them
  in the `python` CI job.
