# `htj2k` codec

Defines an `array -> bytes` codec that codes each trailing 2D plane of a chunk
as an independent High Throughput JPEG 2000 (HTJ2K) codestream — ITU-T T.800
Part 1 with the Part 15 (T.814) FBCOT block coder — and binds the planes
together with a byte index that makes low-resolution and single-plane reads
answerable from a byte range.

The point is not merely a good ratio. An HTJ2K codestream in `RPCL`
progression stores its lowest resolution first, so a *prefix* of the bytes
decodes a thumbnail; the index in this container records where those prefixes
end. A viewer over a store with byte-range reads (HTTP `Range`, S3, a sharded
Zarr store) gets progressive resolution and single-slice access without a tile
server and without decoding the chunk.

## Codec name

The value of the `name` member in the codec object MUST be `htj2k`.

## Configuration parameters

| Member | Type | Default | Meaning |
| --- | --- | --- | --- |
| `xy_levels` | unsigned integer | `5` | In-plane wavelet decomposition levels. Resolutions available = `xy_levels + 1`. MUST be ≤ 32 (the JPEG 2000 Part 1 `SPcod` bound). |
| `reversible` | boolean | `true` | `true` selects the reversible 5/3 wavelet (lossless). `false` selects the irreversible 9/7 wavelet (lossy). |
| `progression` | string | `"RPCL"` | Progression order: one of `"LRCP"`, `"RLCP"`, `"RPCL"`, `"PCRL"`, `"CPRL"`. `"RPCL"` is what makes a byte prefix a resolution prefix; other orders are conformant but forfeit that property. |
| `index` | boolean | `true` | Write the coefficient-plane index (and per-plane `TLM`/`PLT` marker segments). With `index: false` the chunk is a bare concatenation and only whole-chunk decode is possible. |
| `precincts` | array of `[width, height]` pairs | absent | Precinct sizes the encoder writes to each plane's `COD`: one pair per resolution, coarsest first, the last pair repeated. Absent means maximal precincts. See [Precincts](#precincts). |

All members are optional. Unknown members MUST be rejected.

## Example

```json
{
  "codecs": [
    {
      "name": "htj2k",
      "configuration": {
        "xy_levels": 5,
        "reversible": true,
        "progression": "RPCL",
        "index": true
      }
    }
  ]
}
```

With precincts, so that a region of a plane is a few byte ranges:

```json
{
  "codecs": [
    {
      "name": "htj2k",
      "configuration": {
        "xy_levels": 5,
        "reversible": true,
        "progression": "RPCL",
        "index": true,
        "precincts": [[128, 128], [256, 256]]
      }
    }
  ]
}
```

Here resolution 0 is partitioned into 128 × 128 precincts and resolutions 1 to
5 into 256 × 256.

## Precincts

A JPEG 2000 precinct is a rectangle of one resolution. The code-blocks inside
it, across that resolution's subbands, travel in one packet. With `precincts`
absent an encoder uses the maximal partition, 2^15 × 2^15 at every resolution,
so a resolution no more than 32768 samples a side is a single packet, and a
reader that wants a region of the plane fetches the whole resolution. A wider or
taller resolution is split into several maximal precincts. With `precincts`
set, every resolution is split into packets. In both cases a reader can fetch
the packets separately: only those of the precincts its region touches. The
wavelet synthesis of a sample at the region's edge also reads coefficients
just across a precinct boundary, so a reader that needs exact edge samples
widens the region by that margin before it selects precincts; see
[Range access](https://github.com/fideus-labs/nd-image-codecs/blob/main/docs/architecture/range-access.md#precincts-measured-guidance-for-region-plans).

The value is an array of `[width, height]` pairs.

- **Pair order.** A pair is `[width, height]`: the x extent, then the y extent.
  This is the order of `PPx` and `PPy` in `COD`. It is the reverse of a Zarr
  shape, which is `(y, x)`.
- **Units.** Samples of the resolution the pair applies to, on that
  resolution's own grid, not full-resolution samples. A side of 256 at
  resolution `r` spans `256 × 2^(xy_levels − r)` samples of the full plane.
- **Resolution order.** Entry `i` applies to resolution `i`. Resolution 0 is
  the coarsest, the `LL` band alone, and resolution `xy_levels` is the full
  plane. This is the order in which `COD` stores precinct sizes.
- **Repeat rule.** A list with fewer than `xy_levels + 1` entries repeats its
  last entry, unchanged, for every finer resolution. `[[256, 256]]` means
  256 × 256 at every resolution. The repeated entry is neither halved nor
  doubled.
- **Bounds.** Each side MUST be a power of two from 1 to 32768. A side of 1 is
  permitted only at resolution 0: a subband of a higher resolution has half the
  resolution's extent, so T.800 requires `PPx ≥ 1` and `PPy ≥ 1` there. The
  bound applies after the repeat rule, so `[[1, 1]]` is valid only when
  `xy_levels` is 0.
- **Length.** The list MUST NOT be empty; omit the member for maximal
  precincts. It MUST NOT have more than `xy_levels + 1` entries.

An implementation MUST reject a configuration that breaks any of these rules
when it creates the codec, not when it first encodes a chunk.

The member instructs the **encoder**. A decoder MUST take the precinct
partition of a plane from that plane's `COD` and MUST NOT rely on this member:
chunks written before the member was added to an array's metadata, or with a
different value, decode the same. Changing or removing the member is a
metadata-only edit that affects only the chunks written afterwards.

For each plane the encoder sets `Scod` bit 0 and writes `xy_levels + 1`
precinct bytes to `COD`, one per resolution with the repeat rule applied:
`log2(width)` in the low nibble (`PPx`) and `log2(height)` in the high nibble
(`PPy`). A code-block is never larger than its precinct in subband
coordinates (T.800 B.7). A precinct smaller than the code-block therefore
shrinks the code-blocks of its resolution, and above resolution 0, where a
subband has half the resolution's extent, so does a precinct smaller than
twice the code-block. A stored plane has no codestream and therefore no
precincts.

`precincts` combines with every `progression`. In `RPCL` a resolution's packets
follow the raster order of its precincts, so the packets of a rectangular
region are one contiguous byte run per precinct row the region touches.
Locating a packet takes the lengths in `PLT`, which are written when `index`
is `true`.

Smaller precincts mean more packets. Each packet costs at least one header
byte and one `PLT` byte, and a precinct that shrinks the code-block (64 × 64 in
the reference implementation) costs coding efficiency as well. It costs the
encoder too: a precinct no larger than twice the code-block holds one
code-block per band, so precincts of a few samples a side make a code-block
and a packet every few samples, and the reference encoder's time and memory
grow with their count. [Range access](https://github.com/fideus-labs/nd-image-codecs/blob/main/docs/architecture/range-access.md)
has measurements.

The reference encoder writes each plane as one tile-part, whose 256 `PLT`
segments hold at most 16,639,744 packet lengths, and fewer when packets of 128
bytes or more take entries of two bytes or more. With `index` set, the
reference codec stores a plane whose packet lengths those segments cannot
hold. When the packet count alone shows it, more packets than 16,639,744, the
plane is stored without coding it. Otherwise only coding shows it. The codec
also stores a plane without coding it when its packets are so many that their
minimum bytes, one each and two with `index`, reach the plane's sample bytes
(the `SOC` and `EOC` markers of the codestream match the stored plane's
four-byte header). Both bounds are on the packet count: the precincts of
every resolution, each about the resolution's area over the precinct's, summed.
The first therefore depends on the plane's size as well as on the precincts: a
16384 × 16384 plane at `xy_levels` 0 with 4 × 4 precincts has 16,777,216
packets, and with `index` set it is stored. The second needs at least a packet for
every two sample bytes, which only precincts of one or two samples a side
give. A plane stored this way is held to the sample range coding it would
accept, so every resolution of it reads back.

### Other tools' conventions

Encoders disagree about how a precinct list is written, so a list copied from
another tool's command line may mean something else here.

| | First entry | Missing entries |
| --- | --- | --- |
| This codec, `COD`, OpenJPH `ojph_compress -precincts` | coarsest resolution | the last entry, unchanged |
| OpenJPEG `opj_compress -c` | finest resolution | the last entry, halved for each coarser resolution |

OpenJPEG's `-c [256,256]` with two decomposition levels is 256 × 256 at the
full resolution, 128 × 128 at the next and 64 × 64 at the coarsest. Written
for this codec that is `[[64, 64], [128, 128], [256, 256]]`, while
`[[256, 256]]` here is 256 × 256 at all three.

## Supported chunk shapes

Two or more dimensions, up to 32. The **trailing two** dimensions are the 2D
plane `(y, x)`; every leading dimension indexes planes. A chunk of shape
`[c, z, y, x]` therefore holds `c × z` planes, each coded independently and
each individually addressable through the index.

Because the plane axes are the trailing two, a `transpose` codec upstream is
what puts the spatial axes there — see the reference implementation's
codec-series builder.

These rules apply to the inner chunk shape when this codec is used as the
array-to-bytes codec within `sharding_indexed`.

## Supported data types

`uint8`, `int8`, `uint16`, `int16`, `uint32`, `int32`.

Each plane declares its **actual** dynamic range in the codestream's `Ssiz`
field, not the storage type's nominal width. That is what lets the `int32`
coefficient planes produced by an upstream `nd_lift` codec fit the 32-bit HT
datapath: JPEG 2000 permits any per-component precision from 1 to 38 bits, and
the HT datapath admits declared depths up to `30 − X` bits where `X` is the
5/3 ranging gain (2–4 bits). A full 32-bit declaration is rejected; values that
*fit* a narrower declaration are not.

Floating-point types are not supported by the reversible path. (A lossy
floating-point path would quantize before coding; it is not specified here.)

## Format and algorithm

A chunk is `[header | coefficient-plane index | planes…]`. All integers
are little-endian. A plane is a codestream, or a
[stored plane](#stored-planes) of raw samples.

### Header

```text
offset  size    field
0       4       magic, the ASCII bytes "ndht"
4       1       version = 1, or 2 when any plane is stored
5       1       flags   (bit 0: coefficient-plane index present)
6       1       xy_levels
7       1       ndim    (2..=32)
8       4*ndim  dims, u32 each — chunk shape as this codec sees it,
                trailing two = (y, x)
```

### Coefficient-plane index

Present when flag bit 0 is set. One entry per plane, in plane order
(C order over the leading dimensions):

```text
size            field
8               offset — the plane's byte offset from the chunk's first byte
4               len — the plane's byte length
4*(xy_levels+1) prefix[r] — bytes from the plane's first byte that suffice to
                decode resolutions 0..=r
```

`prefix` is non-decreasing and `prefix[xy_levels] <= len`. A reader that wants
resolution `r` of plane `p` fetches `[offset_p, offset_p + prefix_p[r])` and
decodes that prefix; it never reads the rest of the chunk. The header parses
from a chunk *prefix*, so a remote reader bootstraps from one small ranged
fetch.

An implementation MUST bound `ndim` (≤ 32) and the plane count before sizing
the entry table, so a malformed header cannot induce a large allocation.

A stored plane's `prefix[r]` is its whole `len` at every resolution.

### Codestreams

Each plane is a complete, conforming single-component JPEG 2000 codestream:
`SOC`, `SIZ`, `COD`/`COC`, `QCD`/`QCC`, `CAP`, optional `COM`, optional `TLM`,
then tile-parts (`SOT`, optional `PLT`, `SOD`, packets), then `EOC`. HT block
coding is signalled through `CAP` — `Pcap` bit 15 set, and `Ccap15` carrying
the HT mode (`HTONLY` or `MIXED`) and `MAGB`.

Encoding one plane:

1. Level-shift and, when the array's samples are unsigned, offset to signed.
2. Apply `xy_levels` levels of the 2D wavelet (5/3 when `reversible`, 9/7
   otherwise).
3. Partition each subband into code-blocks and code each with the Part 15
   FBCOT block coder.
4. Emit packets in `progression` order, writing `TLM`/`PLT` when `index` is
   set.

Decoding reverses these steps. Decoding a *prefix* stops at the last complete
packet the bytes contain, which — in `RPCL` — is a complete lower resolution.

### Stored planes

An encoder MAY store any plane rather than code it, the way deflate falls back
to a stored block. The reference codec stores a plane when its codestream would
be at least as long as the stored plane, so noise and other incompressible
planes cost 4 bytes over their raw size and decode as a copy. With `index` set,
it also stores a plane whose packet lengths the `PLT` segments of one
tile-part cannot hold, although its codestream may be shorter; see
[Precincts](#precincts). A reader needs no reason: the magic below tells a
stored plane from a codestream. A chunk holding any stored plane MUST declare
version 2. A version-1 chunk holds only codestreams.

```text
offset  size    field
0       3       magic, the ASCII bytes "ndr"
3       1       kind: sample width in bytes (1, 2, or 4) in bits 0..6,
                bit 7 set for signed samples
4       w*h*n   samples, little-endian, C order over (y, x)
```

A codestream opens with `SOC` (`FF 4F`), so the magic distinguishes the two.

Resolution `r` of a stored plane is what resolution `r` of its reversible
codestream would decode. It is the LL band left by
`xy_levels − r` levels of the forward 5/3 wavelet over the samples. For
unsigned samples it is then clamped to `[0, 2^depth − 1]`, where `depth` is
the narrowest bit depth covering the plane's samples. A reader that wants a
thumbnail of a stored plane fetches the whole plane and computes it.

No JPEG 2000 Part 2 syntax is emitted or parsed. In particular, cross-component
or cross-axis decorrelation is never expressed as an MCT: it belongs to a
separate array-to-array codec upstream (see [`nd_lift`](../nd_lift/README.md)).

## Interoperability and compatibility

Each plane codestream is conforming Part 1 / Part 15, so any JPEG 2000
implementation that reads HT codestreams can decode it. A stored plane is not
a codestream, but it is raw samples a reader copies out. What the reference
implementation's CI actually pins is bit-exact plane decode through
`imagecodecs.jpeg2k_decode` (OpenJPEG); OpenJPH interop is exercised by
opt-in corpus and differential suites that fetch and build OpenJPH locally.
Extracting a plane needs only its `offset` and `len` from the index above.

What is specific to this codec is the *container*: the header and index that
bind a chunk's planes together. A third-party reader that wants whole planes
parses that fixed-size header; a reader that only wants pixels can rely on
this codec's implementations, which are byte-identical across ecosystems by
construction (one core, compiled natively and to WebAssembly).

Not currently implemented by the reference implementation: tiles beyond one
tile per plane, subsampled components, and multiple quality layers. These are
permitted by the format and are additive.

## Changelog

- **1** (container version) — initial version.
- **2** (container version) — stored planes. Encoders write version 1 when
  every plane is a codestream, so version-1 readers still read those chunks.
- The `precincts` configuration member. It needs no new container version: the
  header, the index and the stored-plane layout are unchanged, and a plane
  with explicit precincts is still a conforming Part 1 / Part 15 codestream.
  A reader that predates the member can decode such chunks, but rejects
  *metadata* that carries the member, as the unknown-member rule requires.
  Releases of the reference implementation up to 0.3 are such readers, with
  one exception: they refuse a plane that combines explicit precincts with the
  `PCRL` or `CPRL` progression.

## Maintainers

- [Fideus Labs LLC](https://github.com/fideus-labs) —
  [nd-image-codecs](https://github.com/fideus-labs/nd-image-codecs)
