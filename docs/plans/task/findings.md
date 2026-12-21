# Findings: nd-delta and floats (issue #48)

## The dataset has no floating-point images

Census of [fideus-labs/open-ome-zarr-compression-benchmark](https://huggingface.co/datasets/fideus-labs/open-ome-zarr-compression-benchmark)
at revision `1d6dd3c` (last modified 2026-11-05), from the `metadata.json` of each of its
33 entries:

| Field | Values |
| --- | --- |
| `dtype` | `uint8` × 30, `uint16` × 3 |
| `modality` | `histology` × 33 (brightfield whole-slide images) |
| `size_z`, `size_t` | 1 for all 33 |
| `size_c` | 3 for all 33 |

- No entry is `float32` or `float64`, so no image in the dataset reaches the code path the
  issue is about.
- No entry has a `z` or a `t` axis either. The issue's case for keeping a delta on floats is
  the gradient along `z`/`t`; on this dataset nd-delta can only difference along `x`.

## The remap, measured on float images derived from the dataset's slides

Since the dataset holds no float image, the remap was measured on float images computed
from three of its slides (two scanners at 8 bits, one at 16): the float images a
brightfield pipeline produces. `remap_experiment.py`, beside this file, is the whole
method; `slides` and `zstack` are its two runs.

- Slides: `CMU-1-Small-Region.svs` (Aperio, `uint8`), `Zeiss-5-SlidePreview-Zstd0.czi`
  (`uint16`), `Huron-1.tif` (`uint8`, a centred 6144-row window). One chunk per channel
  tile, 512² or 1024².
- Float images: `cast` (the integers as floats), `unit` (divided by the type's maximum),
  `od` (optical density), `stains` (colour deconvolution of the density, signed),
  `stains>=0` (the same, clipped at zero as `skimage.color.rgb2hed` does), `bgsub` (minus
  a Gaussian background: noise around zero).
- Each chunk stored as nd-delta stores it, `[delta] → bytes → blosc(bitshuffle, clevel 5)`:
  no delta; today's float delta; the float bits as unsigned with a wrapping delta (the
  issue's second option); an order-preserving map to unsigned with a wrapping delta (its
  third option, the remapping step). Both integer routes were checked lossless on every
  chunk before their size was counted.

Compression ratio, `float32`, zstd (higher is better). "Remap vs none" is the remap's ratio
against no delta's: negative means the remap compresses worse.

| Slide | Float image | No delta | Bits + delta | Remap + delta | Remap vs none | With lz4 | Float delta changes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Aperio | cast | 9.28 | 9.16 | 9.16 | −1.2% | −20.3% | 0.0% of values |
| Aperio | unit | 6.01 | 5.56 | 5.56 | −7.5% | −14.4% | 75.9% |
| Aperio | od | 2.87 | 2.75 | 2.75 | −4.1% | −7.3% | 82.7% |
| Aperio | stains | 2.72 | 2.56 | 2.51 | −7.5% | −11.6% | 92.8% |
| Aperio | stains>=0 | 2.83 | 2.61 | 2.61 | −7.7% | −8.8% | 86.5% |
| Aperio | bgsub | 1.32 | 1.40 | 1.40 | +5.6% | +4.5% | 98.5% |
| Zeiss | cast | 5.19 | 4.75 | 4.75 | −8.5% | −6.1% | 0.0% |
| Zeiss | unit | 5.18 | 3.15 | 3.15 | −39.2% | −10.8% | 0.0% |
| Zeiss | od | 1.34 | 1.34 | 1.34 | +0.5% | −1.1% | 14.1% |
| Zeiss | stains | 1.28 | 1.19 | 1.19 | −7.4% | −0.7% | 61.9% |
| Zeiss | stains>=0 | 1.89 | 1.79 | 1.79 | −5.0% | +1.7% | 40.6% |
| Zeiss | bgsub | 1.14 | 1.01 | 1.01 | −12.1% | −6.5% | 99.4% |
| Huron | cast | 4.43 | 3.32 | 3.32 | −24.9% | −17.5% | 0.0% |
| Huron | unit | 2.36 | 2.38 | 2.38 | +1.0% | −9.7% | 87.7% |
| Huron | od | 1.21 | 1.04 | 1.04 | −13.9% | −2.0% | 99.2% |
| Huron | stains | 1.22 | 1.05 | 1.05 | −13.7% | −5.2% | 98.7% |
| Huron | stains>=0 | 1.38 | 1.20 | 1.20 | −12.8% | −4.7% | 98.3% |
| Huron | bgsub | 1.16 | 1.00 | 1.00 | −13.2% | −1.0% | 99.6% |

- The remap compresses better than no delta in 3 of 18 cases with zstd (by 5.6% at most)
  and 2 of 18 with lz4, and worse in the rest, its ratio up to 39% lower. Over all 18 its
  output is 13.7% more bytes (zstd) and 5.7% more (lz4).
- `float64` (`--dtype float64`) says the same: better in 3 of 18 (zstd, by 9.4% at most)
  and 1 of 18 (lz4), its ratio up to 21.6% and 24.4% lower in the rest.
- The order-preserving map buys nothing over reading the bits as unsigned: the two
  columns differ only on the signed images, and there the map is the larger one.
- The last column is the bug of the issue on real pixels. Of the 15 images that are not
  integer-valued, today's series changes a majority of the values in 12; the other three
  are Zeiss unit (0.0%), od (14.1%) and stains>=0 (40.6%). A rounding error does not always
  reach the end of the chunk: a later rounding can cancel it (`float32` `[1e8, 1, 1e8]`
  reads back as `[1e8, 0, 1e8]`).

## Along z, on the repository's synthetic stacks

The dataset cannot say anything about `z`, so this part is synthetic
(`bench/py/synthetic.py`, `remap_experiment.py zstack`) and is context, not the basis of the
decision. Ratio, `float32`, zstd:

| Stack | Float image | No delta, `zyx` | No delta, z fastest | Remap + delta, z fastest |
| --- | --- | --- | --- | --- |
| `microscopy_volume` | cast | 3.61 | 3.14 | 3.15 |
| `microscopy_volume` | unit | 2.40 | 2.19 | 1.57 |
| `microscopy_volume` | bgsub | 2.20 | 1.68 | 1.29 |
| `microscopy_volume` | flatfield | 1.38 | 1.32 | 1.34 |
| `correlated_zstack` | cast | 4.44 | 3.67 | 4.45 |
| `correlated_zstack` | unit | 2.75 | 2.34 | 2.51 |
| `correlated_zstack` | bgsub | 2.82 | 2.15 | 2.08 |
| `correlated_zstack` | flatfield | 1.49 | 1.42 | 1.50 |

- With the delta axis fastest, the remap's ratio against no delta's runs from −28.3%
  (`unit`, noisy stack) to +21.5% (integer-valued floats, low-noise stack): better in 5 of
  8, by more than 2% in 3.
- Without a delta, the plain `zyx` order compresses better than the z-fastest order in all
  16 `float32` cases (zstd and lz4), its ratio 3% to 31% higher. In `float64` the four
  flatfield cases are within 2% either way and the other 12 are 7% to 38% higher.
- No delta in `zyx` order is what a float series now is. Over the 16 `float32` cases it is
  never more than 1.7% behind the remap, and 3% to 70% ahead of it in 12. `float64` is
  alike: 1.6% behind at most.

## Decision

The issue's first suggestion: nd-delta emits no `numcodecs.delta` for `float32` and
`float64`.

- On the dataset the request names, the remap has nothing to act on (no float image) and,
  on float images made from its slides, it is larger than no delta in 15 of 18 cases.
- It would cost nd-delta its defining property, a series of stock codecs any Zarr v3
  reader has: the remap needs a new codec in zarrs, zarr-python and zarrita.
- The second option needs no new codec but does not read back in zarr-python, which
  casts the decoded integers to float instead of reinterpreting them (the issue records
  this).

Two details follow from the measurements rather than from the issue's text:

- A float series also skips the move of the delta axis to the fastest position. The move
  exists for `numcodecs.delta`; without the delta it is a transpose that makes the chunk
  larger (the `zyx` column above).
- A float series decorrelates no axis: its decorrelation set is empty whatever the
  overrides, which are still checked. So a chunked `t` stays leading rather than being
  grouped next to `z`, and a `tczyx` array needs no transpose (next section). Added after
  the Claude review asked whether the grouping still served a purpose.
- `DeltaCodec` (Rust) and `DenseDeltaZarrita` (TypeScript) keep their float paths. They
  implement `numcodecs.delta` as numcodecs defines it, and stores written before this
  change carry it; a test now pins that arithmetic against numcodecs' own output.

## Leading axes of a float series

The transpose rule groups a chunked `t` next to `z` (and an extra decorrelated axis before
them) because the cross-axis codec works along it. A float nd-delta series has no such
codec, so the grouping can only matter through blosc. `remap_experiment.py lead-axes`
stores one synthetic `(t, c, z, y, x)` chunk as it is and in the order grouping gives,
`[c, t, z, y, x]`: four chunk shapes from `4x3x16x128x128` (1 MiB per `zyx` volume) down to
`8x3x4x32x32` (16 KiB), the four float images of the `zstack` run, zstd and lz4.

- 128 cases (64 `float32`, 64 `float64`): 118 within 0.5%, the other 10 from 7.4% larger
  to 2.6% smaller with `t` grouped. All together the two orders store the same bytes
  (`-0.00%` and `-0.01%`).
- Where a `zyx` volume is at least a blosc block, the sizes are identical: blosc
  compresses its blocks one by one, so which volume follows which does not matter.
- The grouping costs a copy of the chunk on every write and read: 0.9 ms against 7.1 ms
  for the blosc encode of a 12 MiB `float32` chunk in NumPy, and a JavaScript loop over
  every element in the zarrita adapter.

## Other things the measurements show

- `zfp` in reversible mode takes more bytes than no delta on these 2D float images: over
  the 18 cases together, 19.3% more than zstd without a delta (21.7% in `float64`). The
  documentation therefore points to nd-zfp for what it adds (cross-axis decorrelation of
  floats, and the lossy modes), not as the smaller lossless choice.
- On the integer originals of the three slides, the delta along `x` changes nd-delta's
  ratio by +0.8%, −22.9% and −10.7% (zstd). Not this issue's subject: 2D slides have no
  `z`/`t` for nd-delta to work on.

## Environment

- The sandbox venv has `nd_image_codecs` 0.3.0 installed as a wheel, and an installed
  package wins over the source tree in the Python tests' `conftest.py`. Run
  `maturin develop --release` in `bindings/python/nd-image-codecs` before `pytest`, or the
  tests exercise the old builder.
- `bindings/typescript` and `docs` have no `node_modules` in the image: `npm ci` first.
