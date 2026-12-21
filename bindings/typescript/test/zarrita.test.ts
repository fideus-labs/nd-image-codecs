// The zarrita.js adapters: full store round-trips through zarrita's own
// pipeline (create → set → get) for each codec family, exercising the
// registered adapter classes — including the transpose and delta
// replacements — against an in-memory store. WASM-backed families skip
// cleanly when the core has not been built.

import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import * as zarrita from "zarrita";

import {
  codecSeries,
  DenseDeltaZarrita,
  registerZarritaCodecs,
  type Family,
  type ZarritaChunk,
} from "../src/index.ts";

const wasmBuilt = existsSync(
  fileURLToPath(new URL("../src/wasm/ndic_zarr_bg.wasm", import.meta.url)),
);

registerZarritaCodecs(zarrita.registry);

/** Round-trip `data` through a zarrita store with a codec-series pipeline. */
async function roundtrip(
  family: Family,
  dtype: string,
  data: { length: number },
  options: Record<string, unknown> = {},
): Promise<{ data: Record<number, unknown>; shape: number[]; stride: number[] }> {
  const axes = ["z", "c", "y", "x"];
  const shape = [4, 2, 8, 8];
  const chunkShape = [2, 1, 8, 8];
  const codecs = codecSeries(axes, chunkShape, dtype, family, options);
  const store = new Map<string, Uint8Array>();
  const arr = await zarrita.create(store, {
    shape,
    chunkShape,
    dtype: dtype as never,
    codecs,
    fillValue: 0,
  });
  const stride = [128, 64, 8, 1];
  await zarrita.set(arr as never, null, { data, shape, stride } as never);
  return (await zarrita.get(await zarrita.open(store, { kind: "array" }))) as never;
}

/** Read a strided zarrita result in C order. */
function cOrder(result: { data: Record<number, unknown>; shape: number[]; stride: number[] }) {
  const n = result.shape.reduce((a, b) => a * b, 1);
  const out: unknown[] = new Array(n);
  const index = new Array(result.shape.length).fill(0);
  for (let c = 0; c < n; c++) {
    let offset = 0;
    for (let d = 0; d < result.shape.length; d++) offset += index[d] * result.stride[d];
    out[c] = result.data[offset];
    for (let d = result.shape.length - 1; d >= 0; d--) {
      if (++index[d] < result.shape[d]) break;
      index[d] = 0;
    }
  }
  return out;
}

describe("zarrita adapters (nd-delta, pure JS)", () => {
  it("round-trips a transposed + delta + blosc store", async () => {
    const data = Uint16Array.from({ length: 512 }, (_, i) => (i * 7) % 4000);
    const result = await roundtrip("nd-delta", "uint16", data);
    expect(cOrder(result)).toEqual([...data]);
  });

  it("round-trips 64-bit deltas through BigInt", async () => {
    const data = BigUint64Array.from({ length: 512 }, (_, i) => BigInt(i) * 3_000_000_000n);
    const result = await roundtrip("nd-delta", "uint64", data);
    expect(cOrder(result)).toEqual([...data]);
  });

  it("round-trips floats bit for bit, without a delta", async () => {
    // What a float delta does not survive: zeros of both signs, sign changes
    // and neighbours far more than a factor of two apart; infinities and a
    // subnormal (`2 ** -140`). And NaNs, quiet and signalling: any copy
    // through a JavaScript number quiets the latter.
    const special = (i: number) => [-Infinity, Infinity, 2 ** -140][(i >> 3) % 3];
    const values = (i: number) =>
      [0, -0, i / 7 - 30, 4000 / 3 + i, -1e-30 * (i + 1), 1e30 / (i + 1), NaN, special(i)][i % 8];
    const data = Float32Array.from({ length: 512 }, (_, i) => values(i));
    const bits = new Uint32Array(data.buffer);
    for (let i = 6; i < bits.length; i += 16) bits[i] = 0x7f800123;
    const codecs = codecSeries(["z", "c", "y", "x"], [2, 1, 8, 8], "float32", "nd-delta");
    expect(codecs.map((c) => c.name)).toEqual(["transpose", "bytes", "blosc"]);
    const result = await roundtrip("nd-delta", "float32", data);
    // Compare the words the result holds, never values made from them.
    const floats = result.data as unknown as Float32Array;
    const words = new Uint32Array(floats.buffer, floats.byteOffset, floats.length);
    expect(cOrder({ ...result, data: words })).toEqual([...bits]);
  });

  // A store written with a float `numcodecs.delta` must read back the values
  // it always gave, rounding included. The expected values are numcodecs
  // 0.17.1's own, as in the Rust test `float_delta_rounds_as_numcodecs_does`:
  // `1 - 1e8` rounds to `-1e8` in float32 (`1 - 1e17` in float64), and a
  // leading `-0` is copied, not added to `0`.
  it.each([
    ["float32", [1e8, 1, 0.5, -3.25], [1e8, -1e8, -0.5, -3.75], [1e8, 0, -0.5, -4.25]],
    ["float32", [-0, 2], [-0, 2], [-0, 2]],
    ["float64", [1e17, 1, 0.5, -3.25], [1e17, -1e17, -0.5, -3.75], [1e17, 0, -0.5, -4.25]],
    ["float64", [-0, 2], [-0, 2], [-0, 2]],
  ] as const)("reads a %s delta as numcodecs does: %o", async (dataType, input, encoded, decoded) => {
    const Float = dataType === "float32" ? Float32Array : Float64Array;
    const words = (data: ZarritaChunk["data"]) => [...new Uint32Array(data.buffer, data.byteOffset, data.byteLength / 4)];
    const chunk = (values: readonly number[]) => ({ data: Float.from(values), shape: [values.length], stride: [1] });
    const delta = new DenseDeltaZarrita({ dataType, shape: [input.length] });
    const stored = await delta.encode(chunk(input));
    expect(words(stored.data)).toEqual(words(chunk(encoded).data));
    expect(words((await delta.decode(stored)).data)).toEqual(words(chunk(decoded).data));
  });

  it.each(["float32", "float64"] as const)("keeps a leading %s signalling NaN as numcodecs does", async (dataType) => {
    // numcodecs copies the first element of a chunk both ways, so its bits
    // survive; every later element is arithmetic on a NaN, which may give any
    // NaN, so only that it is one is checked.
    const Float = dataType === "float32" ? Float32Array : Float64Array;
    // `0x7f800123` and `0x7ff0000000000123`, little-endian.
    const nan = dataType === "float32" ? [0x23, 0x01, 0x80, 0x7f] : [0x23, 0x01, 0, 0, 0, 0, 0xf0, 0x7f];
    const input = new Float(2);
    new Uint8Array(input.buffer).set(nan);
    input[1] = 1.5;
    const delta = new DenseDeltaZarrita({ dataType, shape: [2] });
    const stored = await delta.encode({ data: input, shape: [2], stride: [1] });
    const decoded = await delta.decode(stored);
    for (const { data } of [stored, decoded]) {
      expect([...new Uint8Array(data.buffer, data.byteOffset, nan.length)]).toEqual(nan);
      expect((data as Float32Array | Float64Array)[1]).toBeNaN();
    }
  });

  it("reads a store with the float delta series the builder used to write", async () => {
    // The `float32` `(z, y, x)` series from before issue #48, through an
    // array: the transpose puts `z` fastest, so the delta runs down the
    // column `x = 0`, then on into `x = 1`. The values read back are
    // zarr-python 3.4.2's with numcodecs 0.17.1, as in the Rust test
    // `reads_a_float_delta_store_as_numcodecs_does`.
    const store = new Map<string, Uint8Array>();
    const arr = await zarrita.create(store, {
      shape: [4, 1, 2],
      chunkShape: [4, 1, 2],
      dtype: "float32",
      codecs: [
        { name: "transpose", configuration: { order: [1, 2, 0] } },
        { name: "numcodecs.delta", configuration: { dtype: "<f4" } },
        { name: "bytes", configuration: { endian: "little" } },
        {
          name: "blosc",
          configuration: { cname: "zstd", clevel: 5, shuffle: "bitshuffle", typesize: 4, blocksize: 0 },
        },
      ],
      fillValue: 0,
    });
    const data = Float32Array.from([1e8, 2.5, 1, -0, 0.5, 7, -3.25, 0.25]);
    const read = new Uint32Array(Float32Array.from([1e8, 1.5, 0, -1, -0.5, 6, -4.25, -0.75]).buffer);
    await zarrita.set(arr, null, { data, shape: [4, 1, 2], stride: [2, 2, 1] });
    const opened = await zarrita.open(store, { kind: "array" });
    const words = (result: { data: unknown; shape: number[]; stride: number[] }) => {
      const floats = result.data as Float32Array;
      return cOrder({ ...result, data: new Uint32Array(floats.buffer, floats.byteOffset, floats.length) });
    };
    expect(words(await zarrita.get(opened))).toEqual([...read]);
    const sub = await zarrita.get(opened, [zarrita.slice(1, 3), null, null]);
    expect(words(sub)).toEqual([...read.subarray(2, 6)]);
  });
});

describe("zarrita transpose adapter", () => {
  it("reorders a bool chunk", async () => {
    // zarrita's `BoolArray` holds its bytes privately and has no indexed
    // elements: the adapter has to copy its buffer.
    const values = Array.from({ length: 24 }, (_, i) => i % 3 === 0 || i % 5 === 0);
    const store = new Map<string, Uint8Array>();
    const arr = await zarrita.create(store, {
      shape: [2, 3, 4],
      chunkShape: [2, 3, 4],
      dtype: "bool",
      codecs: [
        { name: "transpose", configuration: { order: [2, 0, 1] } },
        { name: "bytes", configuration: {} },
      ],
      fillValue: false,
    });
    const data = new zarrita.BoolArray(values);
    await zarrita.set(arr, null, { data, shape: [2, 3, 4], stride: [12, 4, 1] });
    const result = await zarrita.get(await zarrita.open(store, { kind: "array" }));
    expect(cOrder({ ...result, data: [...(result.data as zarrita.BoolArray)] })).toEqual(values);
  });

  it("reorders a plain-Array chunk", async () => {
    // zarrita keeps `v2:object` (and `string`) elements in a plain `Array`,
    // which has no buffer to copy; a Zarr v2 `order: "F"` reaches the
    // adapter as a `transpose`.
    const store = new Map<string, Uint8Array>();
    const meta = {
      zarr_format: 2,
      shape: [2, 3],
      chunks: [2, 3],
      dtype: "|O",
      compressor: null,
      fill_value: null,
      filters: [{ id: "json2", allow_nan: true, check_circular: true, encoding: "utf-8", ensure_ascii: true, indent: null, separators: [",", ":"], sort_keys: true, skipkeys: false }],
      order: "F",
    };
    store.set("/.zarray", new TextEncoder().encode(JSON.stringify(meta)));
    const arr = await zarrita.open.v2(store, { kind: "array" });
    const values = ["a", "b", "c", "d", "e", "f"];
    await zarrita.set(arr as never, null, { data: values, shape: [2, 3], stride: [3, 1] } as never);
    const result = await zarrita.get(await zarrita.open.v2(store, { kind: "array" }));
    expect(cOrder(result as never)).toEqual(values);
  });

  it.each(["|S3", "<U3"])("reorders a fixed-width %s string chunk", async (dtype) => {
    // zarrita's string arrays take the characters per element before the
    // length, so the adapter has to pass them on.
    const store = new Map<string, Uint8Array>();
    const meta = { zarr_format: 2, shape: [2, 3], chunks: [2, 3], dtype, compressor: null, fill_value: null, filters: null, order: "F" };
    store.set("/.zarray", new TextEncoder().encode(JSON.stringify(meta)));
    const arr = await zarrita.open.v2(store, { kind: "array" });
    const values = ["a", "bc", "def", "g", "hi", "jkl"];
    const data = dtype === "|S3" ? new zarrita.ByteStringArray(3, values) : new zarrita.UnicodeStringArray(3, values);
    await zarrita.set(arr as never, null, { data, shape: [2, 3], stride: [3, 1] } as never);
    const result = await zarrita.get(await zarrita.open.v2(store, { kind: "array" }));
    expect(cOrder({ ...result, data: [...(result.data as Iterable<string>)] })).toEqual(values);
  });
});

describe.skipIf(!wasmBuilt)("zarrita adapters (WASM families)", () => {
  it("round-trips an nd-lift-ht store", async () => {
    const data = Uint16Array.from({ length: 512 }, (_, i) => (i * 11) % 4000);
    const result = await roundtrip("nd-lift-ht", "uint16", data, { xyLevels: 2 });
    expect(cOrder(result)).toEqual([...data]);
  });

  it("round-trips an nd-zfp store reversibly", async () => {
    const data = Float32Array.from({ length: 512 }, (_, i) => Math.fround(i / 7 - 30));
    const result = await roundtrip("nd-zfp", "float32", data);
    expect(cOrder(result)).toEqual([...data]);
  });
});
