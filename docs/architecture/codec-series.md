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
| **precincts** | Optional precinct sizes for the `htj2k` plane codec (nd-lift-ht): `[width, height]` pairs in samples, coarsest resolution first (see below). Unset by default. |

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

**nd-lift-ht**:

```text
transpose → nd_lift{transforms:[…per decorrelation axis…]} → htj2k{xy_levels, reversible, progression:RPCL, index:true, [precincts]}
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

`precincts` sets the precinct sizes of the `htj2k` plane codec, for stores a
client reads by region
([byte-range access](./range-access.md#precincts-measured-guidance-for-region-plans)).
It is the codec's `precincts` member under the same name and with the same
meaning: a list of `[width, height]` pairs in samples, entry `i` for
resolution `i`, resolution 0 being the coarsest, and a list shorter than
`xy_levels + 1` repeating its last entry for every finer resolution. Each side
is a power of two from 1 to 32768, and at least 2 above resolution 0.

| Where | How it is set |
| --- | --- |
| Rust | `spec.precincts = Some(vec![[256, 256]])` on `SeriesSpec` |
| Python | `codec_series(axes, chunk_shape, dtype, "nd-lift-ht", precincts=[[256, 256]])` |
| TypeScript | `codecSeries(axes, chunkShape, dtype, "nd-lift-ht", { precincts: [[256, 256]] })` |
| CLI | `ndic series --chunks 1,1,32,1024,1024 --precincts 256x256` |

- **Unset, nothing changes.** The `htj2k` configuration has no `precincts`
  member and the plane codec keeps maximal precincts. The builder never picks
  sizes from the chunk shape.
- **Set, the list is copied unchanged.** The builder does not expand it to one
  entry per resolution and does not clamp it to the chunk plane.
- **The builder checks it first**, with the codec's own rules, against the
  `xy_levels` it emits, so it never emits a configuration the codec refuses.
  An empty list, a side that is not a power of two in range, and a side of 1
  that would apply above resolution 0 are errors.
- **A list can be too long for a lowered `xy_levels`.** The emitted level
  count is the requested one lowered for a small chunk plane, as above. Five
  entries fit the default five levels, which allow six, but a 64×64 chunk
  plane gets three levels, which allow four, and the builder refuses the list.
  The message states the emitted level count, the chunk plane and the most
  entries allowed. A list of one entry is never too long.
- **Only nd-lift-ht reads it.** nd-delta and nd-zfp have no `htj2k` codec and
  ignore the option, as they ignore `xy_levels`.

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

With `precincts` set to `[[256, 256]]`, the last codec becomes:

```json
{ "name": "htj2k", "configuration": { "xy_levels": 5, "reversible": true, "progression": "RPCL", "index": true, "precincts": [[256, 256]] } }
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
  leading, XYZ→ZYX transpose, delta-axis-moves-fastest, exact/remove overrides,
  rejection of `x`/`y` decorrelation, the ZFP dimension cap, and `precincts`:
  copied unchanged, unchanged under a lowered `xy_levels`, absent when unset,
  ignored by the other families, and each refusal with its message.
- The shared fixture matrix (`fixtures/codec-series/matrix.json`, generated by
  `scripts/gen-series-fixtures.py`) runs through all three implementations:
  Rust (`crates/ndic-zarr/tests/series_matrix.rs`), Python
  (`bindings/python/nd-image-codecs/tests/test_codec_series_matrix.py`), and
  TypeScript (`bindings/typescript/test/codec-series.test.ts`), plus the
  three-way equality check `scripts/ci/check-series-equality.py` in CI.
- The matrix holds seven `precincts` cases (one entry, a short list, a full
  per-resolution list, a non-square entry, a lowered `xy_levels`, a side of 1
  at resolution 0, and nd-zfp ignoring the option) and eight that every
  builder must refuse (an empty list, a zero side, a side that is not a power
  of two, a side above 32768, a side of 1 above resolution 0 directly and by
  repetition, too many entries, and too many for a lowered `xy_levels`). The
  matrix records that a case is refused; the wording of each refusal is pinned
  to the same text by the three builders' own tests.
- Stores authored with the option round-trip through zarrs, zarr-python and
  zarrita with byte-identical chunks: the `lift-ht-precincts-uint16` case of
  `scripts/ci/check-cross-validation.py`.
- nd-delta pipelines authored by the builder round-trip real data through
  `zarr-python` (`tests/test_nd_delta_roundtrip.py`), and the third-party
  `imagecodecs` lanes (`tests/test_imagecodecs_interop.py`) run alongside them
  in the `python` CI job.
