---
title: CLI — ndic
short_title: CLI
description: 'The ndic command-line tool: build a codec series from an array''s axis metadata, then encode, decode, and inspect nd-image-codecs data.'
---

# CLI — `ndic`

:::{note} Status
All subcommands work: `series`, `compress`/`expand`/`inspect`,
`index`/`thumbnail` with HTTP Range execution, and `zarr`. Every command line
on this page is executed by CI.
:::

<!-- docs-check: skip — installs into the user's cargo bin; the checker uses the workspace build -->
```bash
cargo install --path crates/ndic-cli   # or a released binary, post-1.0
```

## Sample data

The examples below work on one small raw plane. Make one with any tool that
writes little-endian samples:

```bash
python3 -c "
import sys
w, h = 512, 512
sys.stdout.buffer.write(b''.join(
    ((3 * x + 5 * y) % 4096).to_bytes(2, 'little')
    for y in range(h) for x in range(w)))
" > input.raw
```

## Series — build Zarr codec pipelines

Describe the array; get the Zarr v3 codec JSON for a family:

```bash
ndic series --axes t,c,z,y,x --chunks 8,1,32,256,256 --dtype uint16 --family nd-lift-ht
ndic series --axes x,y,z   --chunks 256,256,32     --dtype float32 --family nd-zfp
ndic series --axes t,c,z,y,x --chunks 8,1,32,256,256 --dtype uint16 --family nd-delta
```

Output is the `codecs` JSON array to paste into (or pipe through) your Zarr
tooling — identical to what the [Python](./python.md) and
[TypeScript](./typescript.md) builders produce. See
[Zarr & OME-Zarr](./zarr.md) for the builder's transpose/decorrelation rules.

`--precincts` sets the precinct sizes of the `htj2k` plane codec, for a store
that a client reads by region. It takes a comma-separated list of `WxH` in
samples, coarsest resolution first; the last entry repeats for every finer
resolution, so one entry means that size everywhere:

```bash
ndic series --axes z,y,x --chunks 8,1024,1024 --dtype uint16 --family nd-lift-ht --precincts 256x256
ndic series --axes z,y,x --chunks 8,1024,1024 --dtype uint16 --family nd-lift-ht --precincts 128x128,256x256
```

Without the flag the output has no `precincts` member. The rules, and when the
option is worth setting, are in
[Zarr & OME-Zarr](./zarr.md#precincts-for-stores-read-by-region).

A single codec object can be checked against the codec that owns it. Each
configuration type rejects unknown keys, so this catches a typo before it
reaches a store:

```bash
ndic series --validate-codec '{"name": "zfp", "configuration": {"mode": "fixed_rate", "rate": 8.0}}'
```

An `htj2k` object is also validated as the codec validates it when an array is
opened, so a `precincts` list is held against its `xy_levels`:

```bash
ndic series --validate-codec '{"name": "htj2k", "configuration": {"xy_levels": 2, "precincts": [[64, 64], [128, 128]]}}'

# Four entries for the three resolutions of two levels: refused.
! ndic series --validate-codec '{"name": "htj2k", "configuration": {"xy_levels": 2, "precincts": [[16, 16], [32, 32], [64, 64], [128, 128]]}}'
```

## Compress

```bash
# Defaults: RPCL, 5 xy levels, 64×64 HT code-blocks, reversible 5/3, TLM/PLT on.
ndic compress -i input.raw --raw-size 512x512 --raw-dtype u16 -o out.jph
```

`--precincts` partitions each resolution into precincts, one packet each, so
that a region plan (see "Index" below) can fetch part of a
resolution. It takes the list `ndic series --precincts` takes:

```bash
ndic compress -i input.raw --raw-size 512x512 --raw-dtype u16 --precincts 128x128 -o precincts.jph
```

## Expand

```bash
ndic expand -i out.jph -o out.raw                    # full decode
ndic expand -i out.jph --resolution 2 -o small.raw   # 1/4-scale (2 levels down)
```

## Inspect

```bash
ndic inspect -i out.jph             # markers, resolutions, layers, tile-parts
ndic inspect -i out.jph --packets   # every packet from the TLM/PLT index
```

The `COD` line ends with `maximal precincts`, or with the precinct size of
each resolution, coarsest first, in the form `--precincts` takes:

```bash
ndic inspect -i out.jph | grep -q 'maximal precincts'
ndic inspect -i precincts.jph | grep 'precincts 128x128,128x128,128x128,128x128,128x128,128x128'
```

## Index — byte-range plans

```bash
ndic index out.jph --target thumbnail          # ranges for a 2D thumbnail
ndic index out.jph --target region --rect 128,128,256,256 --level 1
```

A `region` plan holds the headers and the packets of every precinct the
rectangle touches, at resolutions `0..=level`. With maximal precincts that is
each of those resolutions whole. With `--precincts` it is a part of them:

```bash
plan_bytes() {
  ndic index "$1" --target region --rect 128,128,128,128 --level 5 |
    python3 -c 'import json, sys; print(json.load(sys.stdin)["total_bytes"])'
}
# A 128×128 viewport at full resolution: fewer bytes from the partitioned stream.
test "$(plan_bytes precincts.jph)" -lt "$(plan_bytes out.jph)"
```

The sample plane is a ramp that codes to 2 KB, most of it headers and the
lowest resolution, so the two plans here are 1,139 and 1,997 bytes. On a
textured 2048×2048 plane with 256×256 precincts, a 256×256 viewport plans
4.5 % of the stream against all of it
([measurements](../architecture/range-access.md#precincts-measured-guidance-for-region-plans)).
`ndic` plans these ranges; decoding a viewport from them is the client's part.

`--target thumbnail-3d` plans a low-resolution, low-pass-z preview of an
`ndht` chunk instead; it reads the chunk's `nd_lift` configuration from
`--series`, so see [thumbnails & streaming](./thumbnails-and-streaming.md)
for that flow.

Output is a JSON list of `{start, end}` ranges; execute them with any HTTP
client against a host that honors `Range:` — S3, GCS, and nginx all do. For
a local server use the repository's `scripts/range-server.py`
(`python3 -m http.server` ignores `Range:` and would return whole files):

```bash
# CI passes its own port; pick any free one when following along.
port="${DOCS_HTTP_PORT:-8000}"
repo="$(git rev-parse --show-toplevel)"
python3 "$repo/scripts/range-server.py" "$port" &
trap 'kill %1' EXIT
url="http://127.0.0.1:$port/out.jph"
sleep 1

ranges=$(ndic index "$url" --target thumbnail --format curl)
curl -s -H "Range: bytes=$ranges" "$url" -o thumb.part
ndic expand -i thumb.part --partial -o thumb.raw

# The fetch really was partial: fewer bytes than the whole codestream.
test "$(stat -c%s thumb.part)" -lt "$(stat -c%s out.jph)"
```

## Thumbnail

```bash
ndic thumbnail out.jph --max 256 -o thumb.png       # 2D, local file
ndic thumbnail "$url" --max 128 -o remote.png       # the same, over HTTP Range
```

`thumbnail` plans (like `index`) and then executes the fetch + partial decode in
one step. See [thumbnails & streaming](./thumbnails-and-streaming.md) for
the full workflow and [byte-range access](../architecture/range-access.md) for why
this works.

## Zarr stores

`ndic zarr` writes and reads Zarr v3 stores through the registered codecs —
the Rust corner of the [cross-ecosystem validation
matrix](https://github.com/fideus-labs/nd-image-codecs/blob/main/scripts/ci/check-cross-validation.py),
and a quick way to produce a store that any zarr-python or zarrita.js reader
can open.
It is behind a feature flag because it pulls in `zarrs`:

<!-- docs-check: skip — builds the workspace; the checker's ndic already carries the feature -->
```bash
cargo build -p ndic-cli --features zarr
```

`write` takes a JSON spec carrying the array `shape` alongside the same
`axes`, `chunk_shape`, `dtype`, `family`, and builder `options` that `ndic
series` accepts, plus the raw little-endian samples; `read` decodes the whole
array back to raw bytes:

```bash
cat > case.json <<'JSON'
{
  "shape": [8, 512, 512],
  "axes": ["z", "y", "x"],
  "chunk_shape": [4, 256, 256],
  "dtype": "uint16",
  "family": "nd-lift-ht",
  "options": { "xy_levels": 2 }
}
JSON

# One 512×512 plane repeated 8 times, so the input matches `shape`.
for _ in $(seq 8); do cat input.raw; done > volume.raw

ndic zarr write --store volume.zarr --spec case.json --input volume.raw
ndic zarr read  --store volume.zarr --output roundtrip.raw
cmp volume.raw roundtrip.raw && echo "store round-trips exactly"
```

`options` takes the builder's options under the names the
[Python builder](./python.md) uses, `precincts` among them:

```bash
python3 - <<'PY'
import json

spec = json.load(open("case.json"))
spec["options"]["precincts"] = [[128, 128]]   # [width, height], coarsest resolution first
json.dump(spec, open("precincts.json", "w"))
PY

ndic zarr write --store precincts.zarr --spec precincts.json --input volume.raw
grep -q '"precincts"' precincts.zarr/zarr.json
ndic zarr read  --store precincts.zarr --output precincts.raw
cmp volume.raw precincts.raw && echo "store with precincts round-trips exactly"
```
