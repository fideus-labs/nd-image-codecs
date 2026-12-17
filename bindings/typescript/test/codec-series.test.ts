/**
 * Shared fixture-matrix test for the pure-TypeScript `codecSeries` builder.
 *
 * Runs every case in `fixtures/codec-series/matrix.json` — the cross-language
 * fixture matrix shared with the Rust and Python builders — and asserts the
 * produced pipeline JSON matches the committed expected output (or that the
 * case throws when marked `error`).
 *
 * The matrix records that a case is refused, not why. The tests after it pin
 * the wording of the `precincts` refusals, which the Rust (`series.rs`) and
 * Python (`test_codec_series_matrix.py`) suites pin to the same text, and the
 * inputs only JavaScript has: `null`, and values the option's type rules out.
 */

import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { codecSeries, type CodecSeriesOptions, type Family } from "../src/index.ts";

interface MatrixCase {
  name: string;
  axes: string[];
  chunk_shape: number[];
  dtype: string;
  family: Family;
  options?: Record<string, unknown>;
  expected?: unknown[];
  error?: boolean;
}

const matrixPath = fileURLToPath(
  new URL("../../../fixtures/codec-series/matrix.json", import.meta.url),
);
const cases: MatrixCase[] = JSON.parse(readFileSync(matrixPath, "utf8")).cases;

/** Map the fixture's snake_case option names onto {@link CodecSeriesOptions}. */
function toOptions(raw: Record<string, unknown> = {}): CodecSeriesOptions {
  const opts: CodecSeriesOptions = {};
  if (raw.decorrelate !== undefined) opts.decorrelate = raw.decorrelate as number[];
  if (raw.add_decorrelate !== undefined) opts.addDecorrelate = raw.add_decorrelate as number[];
  if (raw.remove_decorrelate !== undefined) opts.removeDecorrelate = raw.remove_decorrelate as number[];
  if (raw.lift !== undefined) opts.lift = raw.lift as CodecSeriesOptions["lift"];
  if (raw.xy_levels !== undefined) opts.xyLevels = raw.xy_levels as number;
  if (raw.precincts !== undefined) opts.precincts = raw.precincts as [number, number][];
  if (raw.reversible !== undefined) opts.reversible = raw.reversible as boolean;
  if (raw.delta_backend !== undefined) opts.deltaBackend = raw.delta_backend as "zstd" | "lz4";
  if (raw.zfp_rate !== undefined) opts.zfpRate = raw.zfp_rate as number;
  return opts;
}

describe("codecSeries fixture matrix", () => {
  it("is not truncated", () => {
    expect(cases.length).toBeGreaterThan(100);
  });

  for (const c of cases) {
    it(c.name, () => {
      const build = () => codecSeries(c.axes, c.chunk_shape, c.dtype, c.family, toOptions(c.options));
      if (c.error) {
        expect(build).toThrow();
        return;
      }
      expect(build()).toEqual(c.expected);
    });
  }
});

/** The `htj2k` configuration of an nd-lift-ht `uint16` series over `chunks`. */
function htj2k(chunks: number[], options: CodecSeriesOptions = {}): Record<string, unknown> {
  const series = codecSeries(["z", "y", "x"], chunks, "uint16", "nd-lift-ht", options);
  const last = series[series.length - 1] as { name: string; configuration: Record<string, unknown> };
  expect(last.name).toBe("htj2k");
  return last.configuration;
}

describe("codecSeries precincts option", () => {
  it("copies the list into the htj2k configuration unchanged", () => {
    const given: [number, number][] = [[32, 32], [64, 64], [128, 128]];
    const configuration = htj2k([32, 256, 256], { precincts: given });
    // Not expanded to one entry per resolution: the repeat rule is the codec's.
    expect(configuration).toEqual({
      xy_levels: 5,
      reversible: true,
      progression: "RPCL",
      index: true,
      precincts: [[32, 32], [64, 64], [128, 128]],
    });
    // A copy: editing the pipeline does not reach back into the caller's list.
    (configuration.precincts as number[][])[0][0] = 1;
    expect(given).toEqual([[32, 32], [64, 64], [128, 128]]);
  });

  it("keeps width before height", () => {
    expect(htj2k([32, 256, 256], { precincts: [[64, 128]] }).precincts).toEqual([[64, 128]]);
  });

  it("leaves the list unchanged when xy_levels is lowered", () => {
    // A 64 x 64 chunk plane gets three levels where five were asked for.
    const configuration = htj2k([16, 64, 64], { precincts: [[16, 16], [32, 32]] });
    expect(configuration.xy_levels).toBe(3);
    expect(configuration.precincts).toEqual([[16, 16], [32, 32]]);
  });

  it("emits no member unless the option is set", () => {
    expect(htj2k([32, 256, 256])).not.toHaveProperty("precincts");
    expect(htj2k([32, 256, 256], { precincts: undefined })).not.toHaveProperty("precincts");
  });

  it.each([
    ["nd-delta", "uint16"],
    ["nd-zfp", "float32"],
  ] as [Family, string][])("is not read by %s", (family, dtype) => {
    const build = (options: CodecSeriesOptions = {}) =>
      codecSeries(["z", "y", "x"], [32, 256, 256], dtype, family, options);
    const plain = build();
    // Not read at all, so not even an invalid list is refused.
    for (const precincts of [[[128, 128]], [], [[3, 3]]] as [number, number][][]) {
      expect(build({ precincts })).toEqual(plain);
    }
    expect(JSON.stringify(plain)).not.toContain("precincts");
  });

  // `[chunk shape, options, the whole message]`. The same text as the Rust
  // `SeriesError::InvalidPrecincts` and the Python `ValueError`.
  const repeat = (pair: [number, number], n: number): [number, number][] =>
    Array.from({ length: n }, () => pair);
  const refusals: [number[], CodecSeriesOptions, string][] = [
    [
      [32, 256, 256],
      { precincts: [] },
      "precincts must not be empty; leave it unset for maximal precincts",
    ],
    [
      [32, 256, 256],
      { precincts: [[0, 64]] },
      "precincts[0] = [0, 64]: each side must be a power of two from 1 to 32768",
    ],
    // The level count is checked first, as the builder emits it. Rust's `u8`
    // rules these out. A `NaN` would otherwise skip every check after it.
    [
      [32, 256, 256],
      { xyLevels: 1.5, precincts: [[128, 128]] },
      "xy_levels must be an integer in 0..=32, got 1.5",
    ],
    [
      [32, 256, 256],
      { xyLevels: -1, precincts: [[128, 128]] },
      "xy_levels must be an integer in 0..=32, got -1",
    ],
    [
      [32, 256, 256],
      { xyLevels: Number.NaN, precincts: [[3, 3]] },
      "xy_levels must be an integer in 0..=32, got NaN",
    ],
    [
      [32, 256, 256],
      { precincts: [[100, 128]] },
      "precincts[0] = [100, 128]: each side must be a power of two from 1 to 32768",
    ],
    [
      [32, 256, 256],
      { precincts: [[65536, 65536]] },
      "precincts[0] = [65536, 65536]: each side must be a power of two from 1 to 32768",
    ],
    [
      [32, 256, 256],
      { precincts: [[64, 64], [1, 64]] },
      "precincts[1] = [1, 64] applies to resolution 1: a side of 1 is allowed only at " +
        "resolution 0",
    ],
    [
      [32, 256, 256],
      { precincts: [[1, 1]] },
      "precincts[0] = [1, 1] applies to resolution 1 (the last entry repeats for every " +
        "finer resolution): a side of 1 is allowed only at resolution 0",
    ],
    [
      [32, 256, 256],
      { precincts: repeat([64, 64], 7) },
      "precincts has 7 entries, but xy_levels = 5 gives 6 resolutions; give at most one " +
        "[width, height] per resolution, coarsest first",
    ],
    [
      [32, 256, 256],
      { xyLevels: 0, precincts: repeat([64, 64], 2) },
      "precincts has 2 entries, but xy_levels = 0 gives 1 resolution; give at most one " +
        "[width, height] per resolution, coarsest first",
    ],
    // Five entries fit the five levels asked for; the three levels a 64 x 64
    // chunk plane gets allow four. The message states the emitted count.
    [
      [16, 64, 64],
      { precincts: [[4, 4], [8, 8], [16, 16], [32, 32], [64, 64]] },
      "precincts has 5 entries, but the builder lowers xy_levels from 5 to 3 for the " +
        "64 x 64 (y, x) chunk plane, and a list for xy_levels = 3 has at most 4; shorten " +
        "it, or give a single entry to use one size at every resolution",
    ],
    // The plane is (y, x): height first.
    [
      [1, 16, 1024],
      { precincts: repeat([16, 16], 6) },
      "precincts has 6 entries, but the builder lowers xy_levels from 5 to 4 for the " +
        "16 x 1024 (y, x) chunk plane, and a list for xy_levels = 4 has at most 5; shorten " +
        "it, or give a single entry to use one size at every resolution",
    ],
  ];

  it.each(refusals)("refuses an invalid list with the shared message (%#)", (chunks, options, message) => {
    let thrown: unknown;
    try {
      htj2k(chunks, options);
    } catch (error) {
      thrown = error;
    }
    expect(thrown).toBeInstanceOf(Error);
    expect((thrown as Error).message).toBe(message);
  });

  // Values the option's type rules out, which untyped JavaScript and parsed
  // JSON can still hand over.
  it.each([
    [null, "precincts must be a list of [width, height] pairs, got null"],
    ["128x128", 'precincts must be a list of [width, height] pairs, got "128x128"'],
    [128, "precincts must be a list of [width, height] pairs, got 128"],
    [[128, 128], "precincts[0] = 128: each entry must be a [width, height] pair of integers"],
    [[[128]], "precincts[0] = [128]: each entry must be a [width, height] pair of integers"],
    [
      [[64, 64], [128, 128, 128]],
      "precincts[1] = [128,128,128]: each entry must be a [width, height] pair of integers",
    ],
    [
      [[128.5, 128]],
      "precincts[0] = [128.5,128]: each entry must be a [width, height] pair of integers",
    ],
    [
      [["128", "128"]],
      'precincts[0] = ["128","128"]: each entry must be a [width, height] pair of integers',
    ],
    // Values JSON.stringify cannot show: the message falls back to String().
    [
      [[128n, 128n]],
      "precincts[0] = 128,128: each entry must be a [width, height] pair of integers",
    ],
    [
      [undefined],
      "precincts[0] = undefined: each entry must be a [width, height] pair of integers",
    ],
  ] as [unknown, string][])("refuses a value that is not a list of pairs (%#)", (precincts, message) => {
    expect(() => htj2k([32, 256, 256], { precincts: precincts as [number, number][] })).toThrow(
      new Error(message),
    );
  });

  it("refuses a list too long before reading its entries", () => {
    // At most 33 entries ever fit, so the length is checked first: entries past
    // it are neither checked nor copied, and the refusal is the length's, even
    // when they are not pairs at all.
    const precincts = [...repeat([64, 64], 6), ...Array.from({ length: 100_000 }, () => "not a pair")];
    expect(() =>
      htj2k([32, 256, 256], { precincts: precincts as unknown as [number, number][] }),
    ).toThrow(
      new Error(
        "precincts has 100006 entries, but xy_levels = 5 gives 6 resolutions; give at most one " +
          "[width, height] per resolution, coarsest first",
      ),
    );
    // A lowered level count keeps its own message.
    expect(() =>
      htj2k([16, 64, 64], {
        precincts: [...repeat([4, 4], 4), null] as unknown as [number, number][],
      }),
    ).toThrow(
      new Error(
        "precincts has 5 entries, but the builder lowers xy_levels from 5 to 3 for the " +
          "64 x 64 (y, x) chunk plane, and a list for xy_levels = 3 has at most 4; shorten " +
          "it, or give a single entry to use one size at every resolution",
      ),
    );
  });

  it("never finds one entry too long", () => {
    // An 8 x 8 chunk plane gets no decomposition: one resolution, one entry.
    const configuration = htj2k([1, 8, 8], { precincts: [[64, 64]] });
    expect(configuration.xy_levels).toBe(0);
    expect(configuration.precincts).toEqual([[64, 64]]);
  });
});
