// The htj2k codec: config validation always; WASM round-trips when the
// core has been built (`npm run build:wasm`), skipped cleanly otherwise.

import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";

import { Htj2k } from "../src/index.js";

const wasmBuilt = existsSync(
  fileURLToPath(new URL("../src/wasm/ndic_zarr_bg.wasm", import.meta.url)),
);

describe("Htj2k configuration", () => {
  it("serializes the full configuration with defaults", () => {
    expect(Htj2k.fromConfig({ name: "htj2k" }).toDict()).toEqual({
      name: "htj2k",
      configuration: { xy_levels: 5, reversible: true, progression: "RPCL", index: true },
    });
  });

  it("refuses malformed configurations, matching the Rust codec", () => {
    expect(() =>
      Htj2k.fromConfig({ name: "htj2k", configuration: { progression: "SNAKE" } }),
    ).toThrow(/progression/);
    expect(() => Htj2k.fromConfig({ name: "htj2k", configuration: { xy_levels: 40 } })).toThrow(
      /xy_levels/,
    );
    expect(() => Htj2k.fromConfig({ name: "htj2k" }, { shape: [8], dtype: "uint8" })).toThrow(
      /2D/,
    );
  });

  it("writes precincts to the metadata only when they are set", () => {
    // Unset: the four members metadata has always carried.
    const plain = { xy_levels: 5, reversible: true, progression: "RPCL", index: true };
    expect(Htj2k.fromConfig({ name: "htj2k", configuration: plain }).toDict()).toEqual({
      name: "htj2k",
      configuration: plain,
    });
    expect(
      Object.keys(Htj2k.fromConfig({ name: "htj2k" }).toDict().configuration),
    ).toEqual(["xy_levels", "reversible", "progression", "index"]);

    // Set: written as given, not expanded to one entry per resolution, after the
    // four other members, which is the order the Rust codec serializes.
    for (const precincts of [
      [[256, 256]],
      [
        [32, 64],
        [128, 128],
        [256, 512],
      ],
    ] as [number, number][][]) {
      const codec = Htj2k.fromConfig({ name: "htj2k", configuration: { precincts } });
      expect(codec.toDict()).toEqual({
        name: "htj2k",
        configuration: { ...plain, precincts },
      });
      expect(JSON.stringify(codec.toDict().configuration)).toBe(
        JSON.stringify({ ...plain, precincts }),
      );
      // A round trip through its own metadata is the same codec.
      expect(Htj2k.fromConfig(codec.toDict()).toDict()).toEqual(codec.toDict());
    }

    // Edge cases the rules allow: a side of 1 when resolution 0 is the only resolution,
    // and at resolution 0 of several; the largest side; a full list.
    for (const configuration of [
      { xy_levels: 0, precincts: [[1, 1]] },
      {
        xy_levels: 1,
        precincts: [
          [1, 2],
          [2, 2],
        ],
      },
      {
        precincts: [
          [1, 1],
          [2, 2],
          [4, 4],
          [8, 8],
          [16, 16],
          [32768, 32768],
        ],
      },
    ] as { xy_levels?: number; precincts: [number, number][] }[]) {
      expect(
        Htj2k.fromConfig({ name: "htj2k", configuration }).toDict().configuration.precincts,
      ).toEqual(configuration.precincts);
    }
  });

  it("refuses invalid precincts when the codec is created", () => {
    // [configuration, text the refusal must contain]: the rules of
    // spec/codecs/htj2k/README.md, worded as the Rust core words them.
    const bad: [Record<string, unknown>, string][] = [
      [{ precincts: [] }, "precincts must not be empty"],
      [{ precincts: [[0, 64]] }, "precincts[0] = [0, 64]: each side must be a power of two"],
      [
        {
          precincts: [
            [64, 64],
            [64, 100],
          ],
        },
        "precincts[1] = [64, 100]: each side",
      ],
      [{ precincts: [[65536, 65536]] }, "precincts[0] = [65536, 65536]: each side"],
      [{ precincts: [[-64, 64]] }, "precincts[0] = [-64, 64]: each side"],
      // Far past 32 bits, where a bitwise power-of-two test alone would wrap.
      [{ precincts: [[2 ** 40, 64]] }, "each side must be a power of two"],
      // A side of 1 above resolution 0, directly and through the repeat rule.
      [
        {
          precincts: [
            [64, 64],
            [1, 64],
          ],
        },
        "precincts[1] = [1, 64] applies to resolution 1: a side of 1",
      ],
      [
        { precincts: [[1, 1]] },
        "precincts[0] = [1, 1] applies to resolution 1 (the last entry repeats",
      ],
      // More entries than resolutions.
      [
        {
          xy_levels: 1,
          precincts: [
            [8, 8],
            [16, 16],
            [32, 32],
          ],
        },
        "precincts has 3 entries, but xy_levels = 1 gives 2 resolutions",
      ],
      [
        {
          xy_levels: 0,
          precincts: [
            [8, 8],
            [8, 8],
          ],
        },
        "gives 1 resolution;",
      ],
      // The type does not hold at run time, where metadata is parsed JSON.
      [{ precincts: [256, 256] }, "precincts[0] = 256: each entry must be a [width, height] pair"],
      [{ precincts: [[256]] }, "precincts[0] = [256]: each entry must be"],
      [{ precincts: [[256, 256, 256]] }, "precincts[0] = [256,256,256]: each entry must be"],
      [{ precincts: [[256.5, 256]] }, "precincts[0] = [256.5,256]: each entry must be"],
      [{ precincts: [["256", "256"]] }, "each entry must be"],
      [{ precincts: "256x256" }, "precincts must be a list of [width, height] pairs"],
      // `null` is not a second spelling of "unset".
      [{ precincts: null }, "precincts must be a list of [width, height] pairs, got null"],
    ];
    for (const [configuration, reason] of bad) {
      let message = "";
      try {
        Htj2k.fromConfig({ name: "htj2k", configuration } as never);
      } catch (error) {
        message = (error as Error).message;
      }
      expect(message, JSON.stringify(configuration)).toContain(reason);
      expect(message.startsWith("htj2k: precincts"), message).toBe(true);
    }
  });

  it("demands chunk meta before coding", async () => {
    await expect(Htj2k.fromConfig({ name: "htj2k" }).encode(new Uint8Array(4))).rejects.toThrow(
      /shape and dtype/,
    );
  });
});

describe.skipIf(!wasmBuilt)("Htj2k WASM core", () => {
  it("round-trips a uint16 chunk and writes the ndht container magic", async () => {
    const shape = [3, 16, 16];
    const n = shape.reduce((a, b) => a * b, 1);
    const samples = Uint16Array.from({ length: n }, (_, i) => (i * 7) % 4096);
    const bytes = new Uint8Array(samples.buffer.slice(0));
    const codec = Htj2k.fromConfig(
      { name: "htj2k", configuration: { xy_levels: 2 } },
      { shape, dtype: "uint16" },
    );
    const chunk = await codec.encode(bytes);
    expect(Array.from(chunk.slice(0, 4))).toEqual([0x6e, 0x64, 0x68, 0x74]); // "ndht"
    expect(await codec.decode(chunk)).toEqual(bytes);
  });

  it("round-trips int32 coefficient planes (the post-nd_lift shape)", async () => {
    const shape = [2, 8, 8];
    const samples = Int32Array.from({ length: 128 }, (_, i) => ((i * 11) % 61) - 30);
    const bytes = new Uint8Array(samples.buffer.slice(0));
    const codec = Htj2k.fromConfig({ name: "htj2k" }, { shape, dtype: "int32" });
    expect(await codec.decode(await codec.encode(bytes))).toEqual(bytes);
  });

  it("reports dtypes without an integer path", async () => {
    const codec = Htj2k.fromConfig({ name: "htj2k" }, { shape: [4, 4], dtype: "float32" });
    await expect(codec.encode(new Uint8Array(64))).rejects.toThrow(/no integer path/);
  });

  it("encodes the committed micro-fixture byte-for-byte", async () => {
    // The Rust `zarrs` codec and the Python extension pin the same file
    // (`fixtures/codestreams/tiny-chunk-2x16x16-mixed.ndht`), so this is the
    // TypeScript corner of the cross-ecosystem byte-identity gate. Plane 0 is
    // a ramp HT coding shrinks, plane 1 hashed noise it cannot.
    const shape = [2, 16, 16];
    const plane = 16 * 16;
    const samples = new Uint16Array(2 * plane);
    for (let i = 0; i < plane; i++) {
      samples[i] = (i * 7) % 4096;
      let h = Math.imul(i + 1, 0x9e3779b1);
      h ^= h >>> 16;
      h = Math.imul(h, 0x85ebca6b);
      h ^= h >>> 13;
      samples[plane + i] = h & 0xffff;
    }
    const bytes = new Uint8Array(samples.buffer.slice(0));
    const codec = Htj2k.fromConfig(
      { name: "htj2k", configuration: { xy_levels: 2 } },
      { shape, dtype: "uint16" },
    );
    const committed = readFileSync(
      fileURLToPath(
        new URL("../../../fixtures/codestreams/tiny-chunk-2x16x16-mixed.ndht", import.meta.url),
      ),
    );
    expect(await codec.encode(bytes)).toEqual(new Uint8Array(committed));
    expect(await codec.decode(new Uint8Array(committed))).toEqual(bytes);
  });

  it("encodes the committed precinct micro-fixture byte-for-byte", async () => {
    // `fixtures/codestreams/tiny-chunk-32x32-precincts.ndht`, which the Rust and
    // Python tests pin too. A binding that dropped `precincts` on its way to
    // the core would still round-trip its own chunks, so this is what shows the
    // member reaches the encoder.
    const shape = [32, 32];
    const samples = Uint16Array.from({ length: 32 * 32 }, (_, i) => (i * 7) % 4096);
    const bytes = new Uint8Array(samples.buffer.slice(0));
    const committed = new Uint8Array(
      readFileSync(
        fileURLToPath(
          new URL(
            "../../../fixtures/codestreams/tiny-chunk-32x32-precincts.ndht",
            import.meta.url,
          ),
        ),
      ),
    );
    expect(committed[4]).toBe(1); // version 1: the plane is a codestream, not stored
    const codec = Htj2k.fromConfig(
      {
        name: "htj2k",
        configuration: {
          xy_levels: 2,
          precincts: [
            [8, 8],
            [16, 16],
          ],
        },
      },
      { shape, dtype: "uint16" },
    );
    expect(await codec.encode(bytes)).toEqual(committed);
    expect(await codec.decode(committed)).toEqual(bytes);

    // Without the member the chunk is a different one.
    const plain = Htj2k.fromConfig(
      { name: "htj2k", configuration: { xy_levels: 2 } },
      { shape, dtype: "uint16" },
    );
    expect(await plain.encode(bytes)).not.toEqual(committed);
  });

  it("round-trips chunks with explicit precincts", async () => {
    const shape = [3, 70, 100];
    const n = shape.reduce((a, b) => a * b, 1);
    const samples = Uint16Array.from({ length: n }, (_, i) => (i * 7) % 4096);
    const bytes = new Uint8Array(samples.buffer.slice(0));
    const sizes: [number, number][][] = [
      [[32, 32]],
      [
        [16, 64],
        [64, 16],
      ],
      [
        [4, 4],
        [8, 8],
        [16, 16],
        [32, 32],
      ],
    ];
    let plainLength = 0;
    for (const progression of ["LRCP", "RLCP", "RPCL", "PCRL", "CPRL"]) {
      const plain = await Htj2k.fromConfig(
        { name: "htj2k", configuration: { xy_levels: 3, progression } },
        { shape, dtype: "uint16" },
      ).encode(bytes);
      plainLength = plain.length;
      for (const precincts of sizes) {
        const codec = Htj2k.fromConfig(
          { name: "htj2k", configuration: { xy_levels: 3, progression, precincts } },
          { shape, dtype: "uint16" },
        );
        const chunk = await codec.encode(bytes);
        expect(chunk[4]).toBe(1); // codestreams, not stored planes
        // More packets, so more bytes than the maximal-precinct chunk.
        expect(chunk.length).toBeGreaterThan(plainLength);
        expect(await codec.decode(chunk)).toEqual(bytes);
      }
    }
  });

  it("has the core refuse a precinct list the class never checked", async () => {
    // The class checks precincts before it calls the core, so call the WASM
    // export directly: the Rust codec must apply the same rules on its own.
    const mod = await import("../src/wasm/ndic_zarr.js");
    await mod.default({
      module_or_path: readFileSync(
        fileURLToPath(new URL("../src/wasm/ndic_zarr_bg.wasm", import.meta.url)),
      ),
    });
    const encode = (configuration: Record<string, unknown>) =>
      mod.htj2k_encode(
        new Uint8Array(512),
        Uint32Array.from([16, 16]),
        "uint16",
        JSON.stringify({ reversible: true, progression: "RPCL", index: true, ...configuration }),
      );
    expect(() =>
      encode({
        xy_levels: 0,
        precincts: [
          [16, 16],
          [16, 16],
        ],
      }),
    ).toThrow(/precincts has 2 entries, but xy_levels = 0 gives 1 resolution/);
    expect(() => encode({ xy_levels: 2, precincts: [[16, 24]] })).toThrow(/power of two/);
    // The same call with a valid list is coded, so the refusals are the rules'.
    expect(encode({ xy_levels: 2, precincts: [[16, 16]] })[4]).toBe(1);
  });

  it("checks a precinct list changed after creation again before encoding", async () => {
    const codec = Htj2k.fromConfig(
      { name: "htj2k", configuration: { xy_levels: 2, precincts: [[16, 16]] } },
      { shape: [16, 16], dtype: "uint16" },
    );
    (codec.config.configuration as { xy_levels: number }).xy_levels = 0;
    codec.config.configuration!.precincts = [
      [16, 16],
      [16, 16],
    ];
    await expect(codec.encode(new Uint8Array(512))).rejects.toThrow(/precincts has 2 entries/);
  });

  it("decodes version-1 chunks written before stored planes", async () => {
    const shape = [4, 8, 8];
    const n = shape.reduce((a, b) => a * b, 1);
    const samples = Uint16Array.from({ length: n }, (_, i) => (i * 7) % 4096);
    const codec = Htj2k.fromConfig(
      { name: "htj2k", configuration: { xy_levels: 2 } },
      { shape, dtype: "uint16" },
    );
    const committed = readFileSync(
      fileURLToPath(new URL("../../../fixtures/codestreams/tiny-chunk-4x8x8.ndht", import.meta.url)),
    );
    expect(await codec.decode(new Uint8Array(committed))).toEqual(new Uint8Array(samples.buffer));
  });

  it("refuses a plane that declares more than the chunk, without trapping", async () => {
    // An all-zero plane is one empty packet, so patched to 32768 x 32768 it is still valid, and
    // its 4 GiB of coefficients are past wasm32's 2 GiB allocation limit: an infallible
    // allocation traps the instance (`RuntimeError: unreachable`) where a decode should fail.
    const codec = Htj2k.fromConfig(
      { name: "htj2k", configuration: { xy_levels: 0 } },
      { shape: [16, 16], dtype: "uint16" },
    );
    const chunk = await codec.encode(new Uint8Array(16 * 16 * 2));
    const plane = chunk.findIndex(
      (_, i) => chunk[i] === 0xff && chunk[i + 1] === 0x4f && chunk[i + 2] === 0xff,
    );
    expect(plane).toBeGreaterThan(0);
    // `SIZ`'s `Xsiz` and `Ysiz`, then, past the image offsets, `XTsiz` and `YTsiz`.
    const siz = new DataView(chunk.buffer, chunk.byteOffset + plane);
    for (const at of [8, 12, 24, 28]) {
      expect(siz.getUint32(at)).toBe(16);
      siz.setUint32(at, 32768);
    }
    await expect(codec.decode(chunk)).rejects.toThrow(
      "plane declares 1x32768x32768, chunk header declares 16x16x1",
    );
    // The instance is still usable.
    expect(await codec.decode(await codec.encode(new Uint8Array(512)))).toEqual(
      new Uint8Array(512),
    );
  });
});
