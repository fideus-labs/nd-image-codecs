---
title: Zarr & OME-Zarr
description: Choosing between the nd-delta, nd-lift-ht, and nd-zfp families and wiring the resulting codec series into a Zarr v3 or OME-Zarr array.
---

# Zarr & OME-Zarr

:::{note} Status
All three families work: the builder and nd-delta from stock codecs, the
nd-lift-ht family (`transpose → nd_lift → htj2k`), and nd-zfp
(`transpose → reshape → zfp`) — each round-tripping across zarrs,
zarr-python, and zarrita.js.
:::

## The three families

nd-image-codecs authors Zarr v3 **codec series** — short pipelines of
array→array and array→bytes codecs — tuned per use case:

| Family | Series | Best for |
| --- | --- | --- |
| **nd-delta** | `transpose → numcodecs.delta → bytes → blosc(bitshuffle, zstd/lz4)` | Fast lossless storage; works today with stock codecs |
| **nd-lift-ht** | `transpose → nd_lift → htj2k` | Scalable microscopy; streaming thumbnails and progressive resolution |
| **nd-zfp** | `transpose → reshape → zfp` | GPU volume rendering, O(1) random brick access, predictable memory |

## The `codec_series` builder

Don't hand-write the JSON — describe your array and let the builder derive the
transpose order, decorrelation axes, and codec configuration. It is implemented
natively in [Rust](./rust.md), [Python](./python.md), and
[TypeScript](./typescript.md), with byte-identical output.

```python
import numpy as np
import zarr
from nd_image_codecs import codec_series

codecs = codec_series(
    axes=list("tczyx"),       # one name per dimension, e.g. ["t","c","z","y","x"]
    chunk_shape=[2, 1, 8, 64, 64],
    dtype="uint16",
    family="nd-lift-ht",      # "nd-delta" | "nd-lift-ht" | "nd-zfp"
)

# zarr-python wants the flat list split at the array→bytes codec.
SERIALIZERS = {"bytes", "htj2k", "zfp"}
at = next(i for i, codec in enumerate(codecs) if codec["name"] in SERIALIZERS)

store: dict = {}
arr = zarr.create_array(
    store, shape=(2, 1, 8, 64, 64), chunks=(2, 1, 8, 64, 64), dtype="uint16",
    filters=codecs[:at], serializer=codecs[at], compressors=codecs[at + 1:],
    fill_value=0,
)
```

Builder behavior (full spec:
[codec series](../architecture/codec-series.md)):

- The fastest-moving dimensions are transposed into `(z-)yx` order; `t` is
  placed before `z`/`y` when its chunk extent is > 1.
- By default, decorrelation (delta/lift) is applied along `z` (chunk > 1) and
  `t` (chunk > 1); other axes can be added and defaults removed with the
  exact `decorrelate` index list or `add`/`remove` adjustments. `y`/`x` are
  never decorrelation targets.
- nd-delta places its (single) delta axis fastest-moving instead, because
  `numcodecs.delta` differences the flattened C-order stream.
- nd-zfp maps up to 4 non-singleton chunk dimensions onto ZFP block dimensions.

### Precincts, for stores read by region

By default each resolution of an nd-lift-ht plane up to 32768 samples a side is
one packet, which is what thumbnails and whole-chunk reads want. A client that
fetches a viewport of a plane by byte range wants each resolution cut into
rectangles it can fetch one by one. Those are **precincts**, and the builder's `precincts` option sets
their size:

```python
region_codecs = codec_series(
    axes=list("tczyx"),
    chunk_shape=[1, 1, 8, 1024, 1024],
    dtype="uint16",
    family="nd-lift-ht",
    precincts=[[256, 256]],   # [width, height] in samples
)
assert region_codecs[-1] == {
    "name": "htj2k",
    "configuration": {
        "xy_levels": 5, "reversible": True, "progression": "RPCL", "index": True,
        "precincts": [[256, 256]],
    },
}
```

The list holds one `[width, height]` pair per resolution, **coarsest first**:
entry 0 is the lowest resolution, and each next entry the next finer one. A
list shorter than `xy_levels + 1` repeats its last entry for every finer
resolution, so `[[256, 256]]` means 256×256 everywhere and
`[[128, 128], [256, 256]]` means 128×128 at the lowest resolution and 256×256
above it. Each side is a power of two from 1 to 32768, and at least 2 above the
lowest resolution. The builder copies the list
into the `htj2k` configuration as given, after checking it against the
`xy_levels` it emits. It lowers `xy_levels` for a small chunk plane (3 levels
for 64×64, 4 for 128×128), so a list with one entry per resolution of the
default 5 levels is refused there, with a message that says how many entries
fit. A single entry always fits.

Leave the option unset unless a client reads by region: the output, and every
encoded byte, is then what it was before the option existed. Sizes and
measurements are in
[byte-range access](../architecture/range-access.md#precincts-measured-guidance-for-region-plans).
The member only steers the encoder; a reader takes the partition from each
codestream. nd-image-codecs 0.3 and earlier can decode such chunks, but their
Rust and Python codecs refuse array metadata that carries a member they do not
know. Removing `precincts` from the `htj2k` configuration in `zarr.json` is a
metadata-only edit that makes the array readable to them again, and changes
nothing about the stored chunks. (The exception is a `progression` of `PCRL`
or `CPRL`, which those versions do not decode with explicit precincts.)

## Example configurations

nd-lift-ht array→bytes stage:

```json
{ "name": "htj2k",
  "configuration": { "xy_levels": 5, "reversible": true,
                     "progression": "RPCL", "index": true } }
```

The same stage with 128×128 precincts at the lowest resolution and 256×256 at
every finer one:

```json
{ "name": "htj2k",
  "configuration": { "xy_levels": 5, "reversible": true,
                     "progression": "RPCL", "index": true,
                     "precincts": [[128, 128], [256, 256]] } }
```

nd-zfp:

```json
{ "name": "zfp",
  "configuration": { "mode": "fixed_rate", "rate": 8.0, "dims": 3 } }
```

## Chunking guidance

- **Volumetric zyx data:** chunks like `(32, 1024, 1024)` — decorrelation happens
  inside each chunk; chunks stay independent.
- **Time series:** give `t` a chunk extent > 1 (e.g. 8) to group time into the
  decorrelation set.
- **Very large planes:** pair with sharding (`sharding_indexed`) — many
  sub-chunks per shard object; byte-range reads then hit sub-chunks directly.
- **Leading singleton axes** (OME-Zarr `t`/`c` of size 1) are left in place; no
  transform is placed on them.
- **Family choice:** integers + speed → nd-delta; integers + streaming/pyramids →
  nd-lift-ht; floats or GPU bricks → nd-zfp.

## Validating with independent implementations

Cross-validate pipelines with third-party codecs via
[imagecodecs](https://pypi.org/project/imagecodecs/) rather than our own
implementations:

```python
# Decode an nd-zfp chunk with imagecodecs' ZFP instead of ndic-zfp. A zfp
# chunk is a standard ZFP stream, header and all, so nothing is unwrapped
# first — and the stream carries its own shape and dtype.
import imagecodecs
from nd_image_codecs import _nd_image_codecs as native

field = (np.arange(4 * 16 * 16, dtype=np.float32) / 7.0).reshape(4, 16, 16)
chunk_bytes = native.nd_zfp_encode(
    field.tobytes(), [4, 16, 16], "float32", mode="reversible"
)
plain = imagecodecs.zfp_decode(chunk_bytes)
np.testing.assert_array_equal(plain, field)
```

The third-party interop tests
([`test_imagecodecs_interop.py`](https://github.com/fideus-labs/nd-image-codecs/blob/main/bindings/python/nd-image-codecs/tests/test_imagecodecs_interop.py)
and [`test_nd_zfp_roundtrip.py`](https://github.com/fideus-labs/nd-image-codecs/blob/main/bindings/python/nd-image-codecs/tests/test_nd_zfp_roundtrip.py))
automate this in the `python` CI job for ZFP, JPEG 2000, and delta.

## OME-Zarr

The families complement OME-Zarr multiscales
([OME-NGFF spec](https://ngff.openmicroscopy.org/latest/)): pyramid levels give
coarse zoom steps; within each nd-lift-ht chunk, RPCL + the coefficient-plane
index enable partial low-resolution decode where the store supports byte-range
reads ([partial-read synergy](../architecture/zarr-codec.md)). Compared with the
common blosc/zstd defaults, expect substantially smaller lossless volumes on
natural images — tracked continuously in the
[bench suite](../development/benchmarking.md).

Writing a multiscales store takes two libraries — ngff-zarr for the OME
metadata, zarr-python for the codec-bearing arrays; see
[Python → OME-Zarr](./python.md#ome-zarr) for the recipe and why the split is
needed.

### Derived resolution levels

**A level derived from the reduced resolutions of nd-lift-ht chunks needs a
signed data type when its codecs include `nd_lift`.** Such a level is built
without resampling: each coefficient plane of a chunk is decoded to a lower
resolution and coded again as a plane of the smaller level. Its values do not
stay inside the base array's range. A reduced resolution is the low-pass (LL)
band of the reversible 5/3 wavelet, and that filter has negative taps, so the
band falls below zero where samples approach zero beside brighter structure and
rises above the input maximum beside the brightest samples. In
[issue #35](https://github.com/fideus-labs/nd-image-codecs/issues/35) a `uint16`
volume spanning `[91, 2557]` gave derived levels spanning `[-418, 2850]` and
`[-279, 2907]`.

Check the `codecs` list in the level's `zarr.json` before you edit anything.
`nd_lift` codes a signed `int32` plane, and a reduced resolution of a signed
plane is not clamped. The builder emits `nd_lift` only for an axis it
decorrelates, by default `z` and `t` when their chunk extent is above 1, so
with the defaults a `(y, x)` chunk, or a `(1, y, x)` chunk of a `zyx` array, is
coded by `htj2k` alone:

- An unsigned `htj2k`-only level keeps its base's data type. `htj2k` codes its
  samples as an unsigned plane, and the reader clamps an unsigned plane decoded
  at a reduced resolution to the bit depth it was coded with, as JPEG 2000
  decoders do. Nothing needs to change.
- A signed `htj2k`-only level is not clamped. Beside samples near its type's
  limits it can leave the type, and `htj2k` refuses it with a message of the
  same form (`htj2k decode: samples span …`). The remedy below applies: declare
  the wider signed type the message names, such as `int32` for an `int16`
  level.

A derived level with `nd_lift` that inherits `data_type: uint16` from its base
cannot hold the values of issue #35, and `nd_lift` refuses every chunk that
leaves the range:

```text
nd_lift decode: coefficients span [-279, 2907], which int16 holds but uint16 does not; the array's data_type is too narrow for this chunk, or the chunk is corrupt
```

The message names the smallest data type that holds the chunk being decoded
and is no narrower than the declared one (and signed, if the declared one is).
Another chunk can need a wider type. Declare the level with a signed type that
holds all of its chunks and its `fill_value`:

- `int32` holds any level whose base has at most 32 bits. It is the type of
  `nd_lift`'s coefficient plane, so nothing is narrowed and nothing can be
  refused. `htj2k` codes samples of at most 32 bits, so no nd-lift-ht level
  has a wider base.
- `int16` is enough when the level's values and its `fill_value` fit it, as
  they do above with a `fill_value` of 0. A `uint16` level whose `fill_value`
  is 65535 needs `int32`: zarr-python rejects `int16` metadata with that fill
  before it reads a chunk, and `int32` keeps both the stored samples and what a
  missing chunk reads as.
- A `uint32` level whose `fill_value` lies above the `int32` range, such as
  4294967295, has no data type that holds that fill and reads its chunks:
  `int32` cannot hold the fill, and `htj2k` refuses `int64`. Change
  `fill_value` to one `int32` holds along with `data_type`; a missing chunk
  then reads as the new fill.

The fix is a metadata edit, and no chunk is rewritten: change `data_type` (and,
in that last case, `fill_value`) in the level's `zarr.json`. Every data type
of at most 32 bits reads the same `int32` coefficient plane, so among them the
declared type selects only what the decoded values are narrowed to, never how
the stored bytes are read. A base level whose samples fit the signed type can
declare it too, which keeps one data type across the pyramid.

A hierarchy with consolidated metadata, such as the one the
[Python OME-Zarr recipe](./python.md#ome-zarr) writes, keeps a second copy of
the level's metadata in the group's `zarr.json`, and zarr-python reads a level
opened through the group from that copy. Run `zarr.consolidate_metadata(store)`
after the edit, or the group still reads the level as `uint16` and refuses it.

Only the chunks whose values leave the range are refused, so one chunk that
reads does not show that the others do. After changing the data type, read
every chunk of the level through the group, which uses the metadata a viewer
will. Read one chunk at a time and keep none: a level can be larger than
memory, the more so once it is widened to `int32`, and `level[...]` would
build it as one array. On a sharded level a chunk is an inner chunk:
`level.cdata_shape` counts them and `level.chunks` gives their shape, but
`level.blocks` indexes whole shards. The check therefore reads each chunk by
its slices.

```python
def check_level(store, path):
    """Read every chunk of the level at `path` through its group, one at a time."""
    level = zarr.open_group(store, mode="r")[path]
    for index in np.ndindex(level.cdata_shape):
        chunk = tuple(slice(i * n, (i + 1) * n) for i, n in zip(index, level.chunks))
        level[chunk]   # refused if the data type does not hold this chunk
```

Call it with the repaired store and the level's path, such as
`check_level("volume.ome.zarr", "s3")`. It opens the store read-only, so it
cannot change the pyramid it checks. The example below builds a small pyramid
of its own to check. It creates the group with `zarr.create_group`, which
refuses a store that already holds a group, so pointed at a real pyramid it
stops before writing anything.

```python
# A stand-in for a repaired pyramid: level s3 declared int16, with nd_lift in
# its codecs, in a group whose metadata was consolidated again. The level is
# one shard of eight chunks.
pyramid: dict = {}
level_codecs = codec_series(axes=list("zyx"), chunk_shape=[4, 32, 32],
                            dtype="int16", family="nd-lift-ht")
at = next(i for i, codec in enumerate(level_codecs) if codec["name"] in SERIALIZERS)
level = zarr.create_group(pyramid).create_array(
    "s3", shape=(8, 64, 64), shards=(8, 64, 64), chunks=(4, 32, 32), dtype="int16",
    filters=level_codecs[:at], serializer=level_codecs[at],
    compressors=level_codecs[at + 1:], fill_value=0,
)
level[...] = (np.arange(8 * 64 * 64) * 13 % 3187 - 279).reshape(8, 64, 64)
zarr.consolidate_metadata(pyramid)

check_level(pyramid, "s3")
```

A level that reads shows that its data type holds every chunk, not that no
chunk is damaged: a damaged chunk can decode to values that fit, and the span
in a refusal cannot tell the two apart either. That takes evidence from outside
the values, such as a checksum codec (`crc32c`) in the level's codecs or a
comparison with the level derived again from its base.

## Migration

```python
# Re-encode an existing blosc dataset (per-chunk; use dask for large volumes).
volume = (np.arange(4 * 64 * 64, dtype=np.uint16) * 13 % 4096).reshape(4, 64, 64)
old_store: dict = {}
old = zarr.create_array(old_store, shape=volume.shape, chunks=(4, 32, 32),
                        dtype="uint16", fill_value=0)
old[...] = volume

pipeline = codec_series(axes=["z", "y", "x"], chunk_shape=[4, 32, 32],
                        dtype="uint16", family="nd-lift-ht")
at = next(i for i, codec in enumerate(pipeline) if codec["name"] in SERIALIZERS)
new_store: dict = {}
new = zarr.create_array(
    new_store, shape=old.shape, chunks=(4, 32, 32), dtype=old.dtype,
    filters=pipeline[:at], serializer=pipeline[at], compressors=pipeline[at + 1:],
    fill_value=0,
)
new[...] = old[...]
np.testing.assert_array_equal(new[...], volume)   # reversible: bit-exact
```

Bit-exactness on the reversible paths means migration is lossless and verifiable
with a checksum pass.
