# nd-predict proof of concept

An experiment to read and measure, **not meant to be merged**. It predicts each value of a 3D chunk from neighbours that are already
coded, stores only the miss, and compresses the misses with [pcodec](https://github.com/pcodec/pcodec).

![How nd-predict works](docs/how.svg)

![How much smaller nd-predict files are than those of the best other codec](docs/size.svg)

## Where to look

| File | Content |
|---|---|
| `src/e9_multi.rs` | The fast coder: 16-bit sums over earlier slices, eight rows at a time |
| `src/e9.rs`, `src/e9_gram.rs` | Choosing the neighbours and fitting their weights |
| `src/predict.rs` | Storing the miss as a whole number, for integer and float data |
| `src/survey.rs` | Size, speed and memory of all codecs on one sample |
| `tests/` | Round trips, including NaN, infinities, −0 and subnormals |
| `vendor/pco/` | pcodec with reused buffers, see its `PATCH.md` |

The other files hold earlier ideas, most of which did not work out. In the code, nd-predict is called "E9".

## Running it

Needs an x86-64 CPU with AVX2; without the flag below it falls back to code about ten times slower. The program is Windows only.

```sh
export RUSTFLAGS="-C target-cpu=x86-64-v3"
cargo test --release -p ndic-ratio-lab
cargo run --release -p ndic-ratio-lab -- survey --root <data> --runs 999 --images "" --max-chunks 4 --label test --out out.jsonl \
  --codecs "f32g20x16w1:sn60d16w8:fir2:i3+pco8,repo:nd-lift-ht,repo:blosc-lz4-shuffle-5"
```

`<data>` holds `<run>/<image>.zarr/0`, Zarr v2 arrays in z, y, x order. nd-lift-ht reads integer data only.

- nd-predict with the default 60 neighbours: `f32g20x16w1:sn60d16w8:fir2:i3+pco8`
- on single images, 6 neighbours: `f32g20x16w1sq:auto14w8:fir2:i3+pco8`

## What is missing

The neighbours and weights are counted in the size but not yet written into the output. There is no Zarr codec, no run-time choice of
the fast code, and no ARM or WASM version.
