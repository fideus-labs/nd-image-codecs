---
title: 'Byte-Range Access: Thumbnails Without a Smart Server'
short_title: Byte-Range Access
description: Thumbnails, single planes, and low-resolution 3D previews decode from plain HTTP Range requests against any static file server or object store — no JPIP, tile server, or sidecar index.
---

**Crate:** [`ndic-codestream`](https://github.com/fideus-labs/nd-image-codecs/tree/main/crates/ndic-codestream)

A core requirement of the nd-lift-ht family: **thumbnails, single planes, and
low-resolution 3D previews must decode from plain HTTP `Range:` requests**
against any static file server or object store (S3, GCS, nginx). No JPIP, no
tile server, no proprietary index sidecar required.

## Why RPCL makes prefixes meaningful

With **RPCL** (Resolution → Position → Component → Layer) progression, every
packet of resolution level 0 appears before any packet of resolution 1, and so
on. The first bytes of a plane's codestream body therefore *are* the thumbnail:

```text
byte 0                                                            EOF
│ main hdr │ R0 packets │ R1 packets │ R2 packets │ … │ R5 packets │
            ◄─ fetch this prefix ⇒ decode a 1/32-scale thumbnail
```

RPCL front-loads whole low-resolution levels so the prefix thumbnail is small
and useful; the same access pattern underlies HTJ2K's adoption for medical and
remote-sensing streaming
([JPEG HTJ2K white paper](https://ds.jpeg.org/whitepapers/jpeg-htj2k-whitepaper.pdf)).

## The index: TLM + PLT + the coefficient-plane index

Prefix reads alone only give whole leading resolutions. For *arbitrary* subsets
the reader needs byte offsets, provided by two layers without decoding:

- **Within a plane** — `TLM` (main header, tile-part lengths) + `PLT`
  (tile-part header, packet lengths) give the byte offset of every packet.
- **Across planes** — the `htj2k` codec's **coefficient-plane index** records
  the byte range of each trailing-2D plane's `.jph` codestream within the chunk,
  so a reader can locate plane *z* (and its low-resolution prefix) directly.

`ndic-codestream` exposes this as a `RangeIndex`:

```text
fetch(main header) ─► parse TLM ─► fetch(tile-part headers w/ PLT) ─► RangeIndex
RangeIndex::thumbnail(max_px)        → Vec<ByteRange>   (2D thumbnail)
RangeIndex::thumbnail_3d(max_px, …)  → Vec<ByteRange>   (low-res, low-pass planes)
RangeIndex::plane(z)                 → Vec<ByteRange>   (one plane)
RangeIndex::region(rect, level)      → Vec<ByteRange>   (precinct-aligned sub-region)
```

Each plan is a small list of contiguous ranges, deliberately coalesced (adjacent
packets merge into one range) so a whole thumbnail is typically **1–3 Range
requests**: one for the header, one for the R0…Rk prefix or the packet runs.

The `ndic index` CLI subcommand prints these plans so any HTTP client (or a
viewer's service worker) can execute them without linking nd-image-codecs's
decoder; the `ndic thumbnail` subcommand executes one directly.

## 3D thumbnails and the nd_lift low-pass

With `nd_lift` decorrelating z (and grouped t), each group's **low-pass band**
concentrates the coarse structure into a few planes whose low-resolution packets
sit early in each RPCL sequence. A 3D thumbnail plan selects, per group:
resolution levels 0…k of the low-pass plane(s) only. The result decodes into a
volume downsampled in x, y, *and* z — fetched with the same handful of Range
requests (see [the `nd_lift` transform](./nd-transform.md)).

## Precincts: measured guidance for `region` plans

Default precincts are **maximal**: one precinct, and so one packet, for each
resolution of a plane up to 32768 samples a side. A `RangeIndex::region` plan
over such a stream degrades to the resolution prefix: it fetches *all* of
resolutions `0..=level`, however small the viewport.

The `htj2k` codec's `precincts` member partitions each resolution into
rectangles of a given size, one packet each, and a region plan then holds the
headers and only the packets of the precincts the rectangle touches. Set it
through the `codec_series` builder's `precincts` option
([Codec Series](./codec-series.md)) or, for a single plane,
`ndic compress --precincts`; the
[codec specification](https://github.com/fideus-labs/nd-image-codecs/blob/main/spec/codecs/htj2k/README.md)
defines the list.

### What was measured

Every figure below comes from `ndic` on a generated 8-bit plane, coded with 5
levels and 64×64 code-blocks. This script writes the plane:

```python
# python3 plane.py 2048 2048 plane.pgm
import math, sys

w, h = int(sys.argv[1]), int(sys.argv[2])
samples = bytearray()
for y in range(h):
    for x in range(w):
        ramp = (x + y) // 64
        wave = int(40 * math.sin(x / 37) * math.cos(y / 53))
        texture = (x * 73 + y * 151 + (x * y) % 97) % 16
        samples.append((128 + ramp + wave + texture) % 256)
with open(sys.argv[3], "wb") as f:
    f.write(b"P5\n%d %d\n255\n" % (w, h) + bytes(samples))
```

and these commands give one row's two figures:

```bash
ndic compress -i plane.pgm -o maximal.j2c
ndic compress -i plane.pgm -o precincts.j2c --precincts 256x256
ndic index maximal.j2c --target region --rect 512,512,256,256 --level 5
ndic index precincts.j2c --target region --rect 512,512,256,256 --level 5
```

### One viewport, every level

The 2048×2048 plane is 2,449,803 bytes with maximal precincts (6 packets) and
2,450,329 bytes with 256×256 precincts (87 packets): 526 bytes more, 0.02 %. A
256×256 viewport at `(512, 512)`, 1.6 % of the area, plans:

| `--level` | decoded size | maximal precincts | 256×256 precincts | ranges |
| --- | --- | --- | --- | --- |
| 0 | 8×8 | 4,239 B (0.2 %) | 4,488 B (0.2 %) | 1 |
| 1 | 16×16 | 8,981 B (0.4 %) | 9,230 B (0.4 %) | 1 |
| 2 | 32×32 | 27,685 B (1.1 %) | 27,934 B (1.1 %) | 1 |
| 3 | 64×64 | 121,623 B (5.0 %) | 51,408 B (2.1 %) | 1 |
| 4 | 128×128 | 579,004 B (23.6 %) | 80,108 B (3.3 %) | 2 |
| 5 | 256×256 | 2,449,801 B (100 %) | 109,403 B (4.5 %) | 3 |

The share is of the stream; the range count is for the precinct stream, and a
maximal-precinct plan is always one range.

- **Levels 0 to 2** are 64, 128 and 256 samples a side, one 256×256 precinct
  each, so both streams plan the same prefix. The precinct stream's is 249
  bytes longer: its `PLT` lists 87 packets, not 6.
- **From level 3** the partition tells. At full resolution the plan is 4.5 % of
  the stream where maximal precincts fetch all of it. It is not 1.6 %, because
  resolutions 0 to 2 come whole and a precinct is fetched whole, at every
  resolution, when the viewport touches any of it.
- **Ranges stay few**: packets that are adjacent in the stream merge into one
  range, and RPCL keeps a resolution's packets together.

### Chunk-sized planes

The same viewport size at full resolution, `--rect 256,256,256,256 --level 5`,
on planes the size of a Zarr chunk:

| plane | precincts | stream | region plan | ranges |
| --- | --- | --- | --- | --- |
| 1024×1024 | maximal | 612,701 B | 612,699 B | 1 |
| 1024×1024 | 256×256 | 612,823 B | 88,443 B | 2 |
| 1024×1024 | 128×128 | 613,136 B | 49,582 B | 4 |
| 1024×1024 | 64×64 | 619,864 B | 42,396 B | 8 |
| 512×512 | maximal | 152,988 B | 152,986 B | 1 |
| 512×512 | 256×256 | 153,012 B | 65,444 B | 2 |
| 512×512 | 128×128 | 153,086 B | 44,117 B | 4 |
| 512×512 | 64×64 | 154,867 B | 40,250 B | 8 |

Smaller precincts plan fewer bytes in more ranges, and each range is a request
unless the client sends them as one multi-range request. The 64×64 rows are
about 1.2 % larger than maximal: above resolution 0 a precinct covers half its size
in each subband, so a 64×64 precinct holds 32×32 of a band and the 64×64
code-blocks shrink to fit. A precinct of at least twice the code-block leaves
the blocks alone, and then the partition costs only packet headers and `PLT`
entries: 0.02 % for 256×256 and about 0.07 % for 128×128.

### Guidance

- **The default is unchanged**: maximal precincts, the same bytes as before the
  member existed. Thumbnails, whole planes and whole chunks gain nothing from a
  partition, and those are the reads the zarrs, zarr-python and zarrita codecs
  in this repository make.
- **Set `precincts` for a store that a client reads by region plan**: a viewer
  that fetches a viewport of a plane larger than the viewport. `256x256` is a
  sound first choice: about 0.02 % in size and two or three ranges a viewport.
  Go down to `128x128` for viewports well under 256 samples. Below twice the
  code-block, which is `128x128` for the default 64×64 blocks, the stream
  itself grows: about 1.2 % at `64x64` here.
- **Tiny precincts cost the encoder, too.** A precinct no larger than twice
  the code-block holds one code-block per band, so below `16x16` the encoder
  codes a block, and writes a packet, every few samples. On the generated
  plane at 4000×4000 (15 MiB), `ndic compress` peaked at 156 MiB of resident
  memory and took 0.3 s with maximal precincts and with every size down to
  `16x16`. It took 194 MiB and 0.5 s at `8x8`, 460 MiB and 1.3 s at `4x4`,
  and 1.4 GiB and 4.2 s at `2x2`, where the stream was 9.4 times the
  maximal one. The memory figures are the "Maximum resident set size" that
  `/usr/bin/time -v` reports, and the times come from one machine. A zarr
  writer that encodes chunks in parallel needs that much per chunk at once.
- **One entry is usually enough.** It repeats at every resolution, and the low
  resolutions of a plane fit inside one precinct anyway. A per-resolution list
  matters when the coarse and fine resolutions should differ.
- **A region plan is a fetch list.** `RangeIndex::region` selects packets by
  intersection with the rectangle, and nothing in this repository decodes a
  sparse set of packets: that is the client's part. The 5/3 synthesis of a
  sample at the rectangle's edge also reads coefficients just across a precinct
  boundary, so a client that needs exact edge samples plans a slightly larger
  rectangle.
- **On a chunk**, plan the plane first (`ndic index --target plane --z K`).
  `RangeIndex::region` needs only that plane's headers
  (`Codestream::parse_prefix`), and `Plan::shifted` moves its ranges to the
  plane's offset in the chunk. `ndic index --target region` itself takes a
  single codestream.
- **PCRL and CPRL** order packets by position, so a precinct partition changes
  their packet order. The reader decodes all five progressions with explicit
  precincts. The builder emits RPCL, under which a thumbnail stays a prefix
  whatever the partition.

## nd-zfp random access

The nd-zfp family provides a different, complementary random-access story: in
fixed-rate mode every `4^d` brick has a constant byte size, so a renderer
computes any brick's offset arithmetically — no index fetch at all. The variable
modes carry an explicit brick index. See [the `zfp` codec](./zfp.md).
