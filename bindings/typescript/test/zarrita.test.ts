// The zarrita.js adapters: full store round-trips through zarrita's own
// pipeline (create → set → get) for each codec family, exercising the
// registered adapter classes — including the transpose and delta
// replacements — against an in-memory store. WASM-backed families skip
// cleanly when the core has not been built.

import { existsSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import * as zarrita from "zarrita";

import { codecSeries, registerZarritaCodecs, type Family } from "../src/index.ts";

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
