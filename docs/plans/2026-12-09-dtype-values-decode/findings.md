# Findings: issue #35

## What the issue asks

1. The `nd_lift` decode refusal should report the minimum, the maximum and the data type that
   would hold them, instead of "corrupt or mismatched chunk".
2. Document that a derived resolution level needs a signed data type.
3. Consider an opt-in saturating mode for viewers that only display the data.

## Where the refusal is raised

- `crates/ndic-zarr/src/lift.rs`, `narrow_error`, called from two `narrow_le` macros. This one
  core serves the zarrs codec (`lift_codec.rs`) and the WASM binding (`wasm.rs`), so
  TypeScript gets its text from here. It already printed the range, with Rust type names
  (`u16`).
- `bindings/python/nd-image-codecs/python/nd_image_codecs/_lift.py`, `inverse`. The NumPy
  port. It printed no numbers at all; this is the message quoted in the issue.

## Why a derived level goes out of range

- In `transpose -> nd_lift -> htj2k` the planes `htj2k` codes are `nd_lift`'s signed `int32`
  coefficient planes. A reduced resolution of a signed plane is not clamped.
- The reversible 5/3 low-pass has negative taps, so its output leaves the input's range in
  both directions.
- All data types of at most 32 bits share the `int32` plane (`LiftDtype::plane_size_bytes`,
  `_lift.plane_dtype`). The declared data type selects only the narrowing target. Changing it
  among those types does not change how stored bytes are read. `int32` is the plane's own
  type, so narrowing to it is the identity and cannot fail.

The mechanism is reproduced in the repository, not only reported. The test
`a_derived_level_needs_a_signed_data_type` (`lift.rs`) encodes a `uint16` volume through
`nd_lift` and `htj2k`, reduces every coefficient plane by one resolution with
`Codestream::decode_to_resolution`, and codes the result again as the smaller level's chunk.
The level decodes to negative values. `uint16` refuses it. `int16` and `int32` decode the same
bytes to the same values.

## The message

```text
nd_lift decode: coefficients span [-279, 2907], which int16 holds but uint16 does not; the array's data_type is too narrow for this chunk, or the chunk is corrupt
```

- The data type named is the smallest that holds the range, is no narrower than the declared
  type, and is signed when the declared type is or the minimum is negative (`holding_dtype` in
  `lift.rs`, `_holding_dtype` in `_lift.py`). The range's own smallest type can be narrower
  than the declared one or of the other sign, and then two refusals name each other:
  `[-5, 10]` under `uint16` named `int8`, and a chunk spanning `[0, 2907]` under `int8` named
  `uint16` back (`int8` and `uint8` did the same for `[0, 200]` and `[-5, 10]`). Under the rule
  each type named is at least as wide as the one before it and stays signed once it is, so no
  type is named twice. The example above still names `int16`.
- The type named reads the same plane as the declared one. For a declared type of at most
  32 bits the plane is `int32`, whose range a type of at most 32 bits holds. Of the 64-bit
  types only `uint64` refuses (a negative value), and the rule names `int64` for it, which an
  earlier version of this change had to special-case.
- It describes one chunk. Another chunk of the same level can need a wider type. The usage
  page says to pick a type that holds every chunk, and that `int32` always does.
- The range does not tell the two causes apart. A damaged chunk can decode to a range a valid
  one spans, and then reads under the type named as well. The range picks the type when the
  type is the cause; corruption takes evidence from outside the values (a `crc32c` codec, or
  a comparison with the data the level was derived from). The `nd_lift` spec and the usage
  page say so, and the usage page's check of a repaired level (`check_level`) reads it one
  chunk at a time, since a level can exceed memory: it builds each chunk's slices from
  `np.ndindex(level.cdata_shape)` and `level.chunks` and reads `level[slices]`. It does not use
  `level.blocks`, which on a sharded level indexes whole shards while `cdata_shape` counts inner
  chunks.
- The text exists twice, in `lift.rs` and `_lift.py`. A change to one must be made in the
  other. The tests that pin the whole string are named in task_plan.md, A3.

## The `htj2k` narrowing check

`htj2k::narrow_samples` had similar wording ("does not fit dtype U16 (corrupt or mismatched
chunk)", a Rust type name, under a "malformed codestream" prefix). It now gives the same two
causes as `nd_lift`, with Zarr names and the holding type
(`htj2k decode: samples span [-49151, 16384], which int32 holds but int16 does not; ...`):

- Inside an nd-lift-ht series `htj2k` narrows to `int32`, which cannot fail.
- In an `htj2k`-only array of an unsigned type the codestream component is unsigned, and the
  reader clamps a reduced resolution to the component's depth (`container.rs`,
  `decode_to_resolution`). The derivation in the issue cannot reach this check there, and the
  level keeps its unsigned type: `an_unsigned_derived_level_keeps_its_data_type` (`htj2k.rs`)
  derives one from samples at 0 and 65535 and reads it as `uint16`. The builder emits such a
  series whenever no axis is decorrelated (by default, no `z` or `t` chunk extent above 1), so
  the usage page tells readers to check a level's codecs before editing its data type.
- A signed component is not clamped (`reader.rs`, `container.rs`), so an `htj2k`-only `int16`
  level derived the same way can leave `int16` and reach this check. The test
  `a_signed_derived_level_names_the_data_type_that_holds_it` (`htj2k.rs`) derives one; the
  type the message names reads the same chunk. It needs samples near the type's limits beside
  a sharp edge, so it is rare in real images.
- The check runs plane by plane, but the message names a type for the whole chunk: on a refusal
  `decode_chunk` reports the joint range of every plane. A plane's own range can name a type
  that a later plane leaves (`[-1, 0]` under `uint16` gives `int16`, and a second plane holding
  −40000 then refuses `int16`). Both paths start the joint range from the refused plane, which
  is decoded whole already. `decode_chunk` reads the earlier planes back from its output, which
  holds them exactly, and decodes only the later ones (an earlier version decoded the earlier
  planes a second time). A stored plane is copied into that output unchecked, so a stored
  `uint32` sample above `i32::MAX` (which this encoder refuses, but another writer or a corrupt
  chunk can hold) does not read back; that plane is then decoded instead, and its decode error
  (`Error::Codestream`) is returned, the same error an `int32` read and the partial decoder give. The partial decoder narrowed only a window of each earlier plane, so
  it decodes every other plane once more. When a
  window is refused, the partial decoder fetches those planes through their index entries in
  requests of at most 16 MiB of coded planes (`REFUSAL_BATCH_BYTES`, a larger plane alone),
  decodes them one at a time and reports the same joint range. A one-plane chunk, such as a
  `(y, x)` or `(1, y, x)` chunk, needs no second read. Earlier versions fell back to a
  whole-chunk read (which reserved the chunk's decoded output), then fetched one plane per
  request (a round trip each, which a remote viewer pays per refused tile), then every plane in
  one request (which held the whole coded chunk, as large as the uncompressed chunk when its
  planes are stored). The bound keeps a usual chunk to one request or a few and a refused read
  to one batch of coded planes, however large the chunk. Only a refused chunk pays for the
  second decode.
  Every `retrieve_*` call in zarrs builds its own partial decoder, so a refusal cached on the
  decoder would not spare a later read. A plane that does not decode in the second pass makes
  the chunk malformed, and its decode error replaces the refusal: no data type fixes a corrupt
  chunk.
  Tests: `the_refusal_names_a_data_type_that_holds_every_plane`,
  `the_refusal_spans_the_planes_before_and_after_the_refused_one` and
  `a_refused_chunk_with_a_plane_that_does_not_decode_reports_the_plane` and
  `a_refused_chunk_with_an_earlier_stored_plane_that_does_not_decode_reports_the_plane`
  (`htj2k.rs`),
  `a_refused_sub_chunk_read_names_a_data_type_for_the_whole_chunk` (`tests/htj2k_zarrs.rs`,
  which also checks through a store usage log that the read makes four bounded requests: the
  header twice, the window's plane, then the chunk's three other planes in one),
  `a_refused_sub_chunk_read_of_a_one_plane_chunk_reads_no_further` (three requests, and a range
  that holds a sample outside the window),
  `a_refused_sub_chunk_read_reports_a_plane_that_does_not_decode` and
  `a_refused_sub_chunk_read_of_a_chunk_deleted_meanwhile_says_so` (the same file), and
  `a_refused_read_fetches_the_other_planes_in_bounded_batches` (`htj2k_codec.rs`, the batches
  under a 6-byte bound).
- Each refusing arm passes its Zarr name as a string literal, and `holding_dtype` parses the
  name back into a width and a sign. A name it does not know counts as a 64-bit type, so a
  mistyped literal would name `int64`, a type `htj2k` cannot read.
  `the_refusal_names_every_narrowing_data_type` (`htj2k.rs`) pins all five refusing arms, with
  the rows of the `lift.rs` test of the same name. It fails on a typo such as `unit8`, `u8`,
  `itn8` or `u32`.
- The refusal is `Error::InvalidArgument`, as `nd_lift`'s is. It was `Error::Codestream`, whose
  "malformed codestream at byte 0:" prefix contradicts a message whose likely cause is the data
  type. A Rust caller matching the old variant takes a different path now, so `CHANGELOG.md`
  carries it under 💥 Breaking Changes.

## The saturating mode

Considered and not built in this change. Reasons:

- The spec says decoders MUST reject coefficients that do not narrow
  (`spec/codecs/nd_lift/README.md`, "Overflow"). A saturating mode needs that sentence amended.
- "For viewers that only display the data" is a choice of the reader, not a property of the
  stored array, so it does not belong in the codec's configuration. Every ecosystem builds the
  codec from metadata alone (zarrs plugin registry, zarr-python registry, zarrita registry).
  A reader-side switch needs a new public interface in each of the three.
- The data-side remedy is a metadata edit and is exact: declare a signed data type.

A point in its favour, for whoever takes it up: an unsigned `htj2k`-only plane is already
clamped at reduced resolution by the codestream reader, as JPEG 2000 decoders do. A saturating
`nd_lift` narrow would make the two paths agree.

## Other things a future reader needs

- `CHANGELOG.md` is generated by commitizen from commit subjects (`.cz.toml`). Do not edit it
  by hand for a change like this one, except to list a breaking change: no commit shape
  reaches 💥 Breaking Changes, so those go in the hand-written Unreleased block.
- The Python package on the sandbox's path is a built copy in
  `/opt/ndic/venv/lib/python3.12/site-packages`, not this checkout, and `conftest.py` prefers
  an installed package. Run `cd bindings/python/nd-image-codecs && maturin develop --release`
  before testing a change to the Python source. Without it the old code is what gets tested.
- `bindings/typescript` and `docs` have no `node_modules` in the image. `npm ci` works in both.
  The TypeScript tests need `npm run build:wasm && npm run build` first.
- `cd docs && npm run check` fails in this sandbox for a reason unrelated to the pages: the
  book theme's server listens on `::1`, and mystmd fetches `127.0.0.1`. Run it as
  `NODE_OPTIONS=--dns-result-order=ipv4first npm run check`. A failed run leaves a
  `node ./server.js` process behind, which pushes the next run to port 3001. Stop it first.
