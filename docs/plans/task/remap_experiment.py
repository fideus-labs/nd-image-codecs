#!/usr/bin/env python3
"""Issue #48: is a float -> integer remap before delta worth a custom codec?

Stores float images the way nd-delta would, one chunk at a time
(`[delta] -> bytes(little) -> blosc(bitshuffle, clevel 5)`), and compares:

- none          no delta (the issue's first suggestion)
- float-delta   `numcodecs.delta` on the floats (what the builder emitted; lossy)
- bits-delta    float bits read as unsigned, wrapping delta (second suggestion)
- remap-delta   order-preserving float -> unsigned map, wrapping delta (third)
- zfp           the `zfp` codec, reversible mode (needs the native module)

    remap_experiment.py slides CMU-1-Small-Region.svs Zeiss-5-SlidePreview-Zstd0.czi Huron-1.tif
    remap_experiment.py zstack            # the repo's synthetic z-stacks, delta along z
    remap_experiment.py lead-axes         # float tczyx chunks: t grouped next to z, or not

The slides are files of https://huggingface.co/datasets/fideus-labs/open-ome-zarr-compression-benchmark
(revision 1d6dd3c). Needs numpy, numcodecs, scipy, scikit-image, tifffile, imagecodecs.
`--dtype float64` repeats either run in double precision.
"""

from __future__ import annotations

import argparse
import pathlib
import struct
import sys

import numpy as np
from numcodecs import Blosc, Delta

REPO = pathlib.Path(__file__).resolve().parents[3]
SIGN = {4: np.uint32(1 << 31), 8: np.uint64(1 << 63)}
PIPELINES = ("none", "float-delta", "bits-delta", "remap-delta", "zfp")


def remap(bits: np.ndarray) -> np.ndarray:
    """Float bits -> unsigned integers in the floats' own order."""
    sign = SIGN[bits.dtype.itemsize]
    return np.where(bits & sign != 0, ~bits, bits ^ sign)


def unmap(mapped: np.ndarray) -> np.ndarray:
    sign = SIGN[mapped.dtype.itemsize]
    return np.where(mapped & sign != 0, mapped ^ sign, ~mapped)


def stored_sizes(chunk: np.ndarray, cname: str) -> tuple[dict[str, int], int]:
    """Stored bytes per pipeline for one chunk, and how many values float-delta changes."""
    from nd_image_codecs import _nd_image_codecs as native

    blosc = Blosc(cname=cname, clevel=5, shuffle=Blosc.BITSHUFFLE, blocksize=0)
    values = np.ascontiguousarray(chunk).ravel()
    bits = values.view(f"<u{values.dtype.itemsize}")
    float_delta, int_delta = Delta(dtype=values.dtype), Delta(dtype=bits.dtype)
    mapped = np.ascontiguousarray(remap(bits))
    # Both integer routes are lossless; refuse to report a size for one that is not.
    assert np.array_equal(np.asarray(int_delta.decode(int_delta.encode(bits))), bits)
    assert np.array_equal(unmap(np.asarray(int_delta.decode(int_delta.encode(mapped)))), bits)
    encoded = float_delta.encode(values)
    changed = int(np.count_nonzero(np.asarray(float_delta.decode(encoded)).view(bits.dtype) != bits))
    zfp = native.nd_zfp_encode(
        chunk.tobytes(), list(chunk.shape), chunk.dtype.name,
        mode="reversible", rate=None, tolerance=None, precision=None, dims=None,
    )
    sizes = {
        "none": len(blosc.encode(values)),
        "float-delta": len(blosc.encode(np.ascontiguousarray(encoded))),
        "bits-delta": len(blosc.encode(np.ascontiguousarray(int_delta.encode(bits)))),
        "remap-delta": len(blosc.encode(np.ascontiguousarray(int_delta.encode(mapped)))),
        "zfp": len(zfp),
    }
    return sizes, changed


def report(label: str, chunks: list[np.ndarray]) -> None:
    raw = sum(c.nbytes for c in chunks)
    count = sum(c.size for c in chunks)
    for cname in ("zstd", "lz4"):
        total = dict.fromkeys(PIPELINES, 0)
        changed = 0
        for chunk in chunks:
            sizes, bad = stored_sizes(chunk, cname)
            changed += bad
            for name, size in sizes.items():
                total[name] += size
        ratios = "  ".join(f"{name} {raw / total[name]:6.2f}" for name in PIPELINES)
        gain = total["none"] / total["remap-delta"] - 1
        print(f"{label:44s} {cname:4s}  {ratios}  remap-delta vs none {gain:+6.1%}"
              f"  float-delta changes {changed / count:5.1%}", flush=True)


def read_slide(path: pathlib.Path) -> np.ndarray:
    """A slide's full-resolution image as a `(c, y, x)` integer array."""
    if path.suffix == ".czi":
        return read_czi(path)
    import tifffile

    with tifffile.TiffFile(path) as tif:
        image = tif.series[0].asarray()
    return np.ascontiguousarray(np.moveaxis(image[..., :3], -1, 0))


def read_czi(path: pathlib.Path) -> np.ndarray:
    """The first subblock of a CZI whose pixels are Bgr48, raw or zstd0."""
    import imagecodecs

    data = path.read_bytes()
    at = 0
    while data[at:at + 16].rstrip(b"\0") != b"ZISRAWSUBBLOCK":
        # A segment is a 32-byte header (id, allocated size, used size), then its data.
        size = struct.unpack_from("<q", data, at + 16)[0] if at + 32 <= len(data) else -1
        if not 0 <= size <= len(data) - at - 32:
            raise ValueError(f"{path.name}: no subblock segment (bad segment header at byte {at})")
        at += 32 + size
    body = at + 32
    metadata_size, _, data_size = struct.unpack_from("<iiq", data, body)
    entry = body + 16
    pixel_type, _, _, compression = struct.unpack_from("<iqii", data, entry + 2)
    ndim = struct.unpack_from("<i", data, entry + 28)[0]
    stored = {}
    for i in range(ndim):
        dim = entry + 32 + 20 * i
        stored[data[dim:dim + 4].rstrip(b"\0").decode()] = struct.unpack_from("<i", data, dim + 16)[0]
    start = body + max(256, 16 + 32 + 20 * ndim) + metadata_size
    pixels = data[start:start + data_size]
    if pixel_type != 4 or compression not in (0, 5):
        raise ValueError(f"{path.name}: pixel type {pixel_type}, compression {compression}")
    if compression == 5:
        pixels = imagecodecs.zstd_decode(pixels)
    bgr = np.frombuffer(pixels, "<u2").reshape(stored["Y"], stored["X"], 3)
    return np.ascontiguousarray(np.moveaxis(bgr[..., ::-1], -1, 0))


def float_images(image: np.ndarray, dtype: type) -> dict[str, np.ndarray]:
    """Float images people compute from a brightfield slide."""
    from scipy import ndimage
    from skimage.color import hed_from_rgb

    top = dtype(np.iinfo(image.dtype).max)
    cast = image.astype(dtype)
    density = -np.log10((cast + dtype(1)) / (top + dtype(1)))  # 0 on white glass
    stains = np.einsum("cyx,cs->syx", density.astype(np.float64), hed_from_rgb)
    background = np.stack([ndimage.gaussian_filter(plane, 25.0) for plane in cast.astype(np.float64)])
    return {
        "cast (integer-valued)": cast,
        "unit (x / max)": cast / top,
        "od (optical density)": density.astype(dtype),
        "stains (colour deconvolution, signed)": stains.astype(dtype),
        "stains>=0 (clipped at zero)": np.maximum(stains, 0).astype(dtype),
        "bgsub (x - gaussian background)": (cast.astype(np.float64) - background).astype(dtype),
    }


def slides(paths: list[pathlib.Path], dtype: type) -> None:
    for path in paths:
        image = read_slide(path)
        side = 512 if min(image.shape[1:]) < 4096 else 1024
        if image.shape[1] > 6144:  # bound the work: a centred window of a big slide
            top = (image.shape[1] - 6144) // 2
            image = image[:, top:top + 6144]
        height, width = (image.shape[1] // side) * side, (image.shape[2] // side) * side
        if not height or not width:
            raise SystemExit(f"{path.name}: {image.shape[1]} x {image.shape[2]} is smaller than one {side} x {side} tile")
        print(f"{path.name}: {image.dtype}, {image.shape[0]} x {height} x {width}, chunks 1 x {side} x {side}")
        image = np.ascontiguousarray(image[:, :height, :width])

        def tiles(array: np.ndarray) -> list[np.ndarray]:
            # One chunk per channel tile; no z or t, so the delta runs along x.
            return [
                np.ascontiguousarray(array[c, y:y + side, x:x + side])
                for c in range(array.shape[0])
                for y in range(0, height, side)
                for x in range(0, width, side)
            ]

        # Context: what the delta does to the integers the slide holds.
        for cname in ("zstd", "lz4"):
            blosc = Blosc(cname=cname, clevel=5, shuffle=Blosc.BITSHUFFLE, blocksize=0)
            delta = Delta(dtype=image.dtype)
            plain = sum(len(blosc.encode(tile)) for tile in tiles(image))
            differenced = sum(len(blosc.encode(np.ascontiguousarray(delta.encode(tile.ravel())))) for tile in tiles(image))
            print(f"{'integer original':44s} {cname:4s}  none {image.nbytes / plain:6.2f}  delta {image.nbytes / differenced:6.2f}"
                  f"  delta vs none {plain / differenced - 1:+6.1%}")
        for name, derived in float_images(image, dtype).items():
            report(name, tiles(derived))


def stack_images(volume: np.ndarray, dtype: type) -> dict[str, np.ndarray]:
    """Float images of a synthetic `(t, c, z, y, x)` stack."""
    cast = volume.astype(dtype)
    ramp = dtype(1) + dtype(0.3) * np.linspace(0, 1, cast.shape[-1], dtype=dtype)
    return {
        "cast": cast,
        "unit": cast / dtype(65535),
        "bgsub": cast - cast.mean(axis=(2, 3, 4), keepdims=True, dtype=dtype),
        "flatfield": cast / ramp,
    }


def zstack(dtype: type) -> None:
    sys.path.insert(0, str(REPO / "bench" / "py"))
    from synthetic import correlated_zstack, microscopy_volume

    volumes = {
        "microscopy_volume (Poisson noise)": microscopy_volume((2, 2, 32, 128, 128)),
        "correlated_zstack (sigma 2 noise)": correlated_zstack((2, 2, 32, 128, 128)),
    }
    for vname, volume in volumes.items():
        derived = stack_images(volume, dtype)
        print(vname)
        for name, data in derived.items():
            stacks = [data[t, c] for t in range(data.shape[0]) for c in range(data.shape[1])]
            # nd-delta's order for a (z, y, x) chunk: z fastest.
            report(f"{name}, z fastest", [np.ascontiguousarray(np.moveaxis(s, 0, -1)) for s in stacks])
            for cname in ("zstd", "lz4"):
                blosc = Blosc(cname=cname, clevel=5, shuffle=Blosc.BITSHUFFLE, blocksize=0)
                zyx = sum(len(blosc.encode(np.ascontiguousarray(s))) for s in stacks)
                print(f"{name + ', zyx order':44s} {cname:4s}  none {data.nbytes / zyx:6.2f}")


def lead_axes(dtype: type) -> None:
    """A float series has no delta: does grouping a chunked `t` next to `z` still pay?

    One `(t, c, z, y, x)` chunk stored as is, against the order `[c, t, z, y, x]`
    that grouping `t` gives; prints the cases more than 0.5% apart."""
    sys.path.insert(0, str(REPO / "bench" / "py"))
    from synthetic import correlated_zstack, microscopy_volume

    shapes = [(4, 3, 16, 128, 128), (4, 3, 1, 128, 128), (8, 3, 1, 64, 64), (8, 3, 4, 32, 32)]
    cases, worst, totals = 0, 0.0, [0, 0]
    for generate in (microscopy_volume, correlated_zstack):
        for shape in shapes:
            for name, data in stack_images(generate(shape), dtype).items():
                for cname in ("zstd", "lz4"):
                    blosc = Blosc(cname=cname, clevel=5, shuffle=Blosc.BITSHUFFLE, blocksize=0)
                    plain = len(blosc.encode(np.ascontiguousarray(data)))
                    grouped = len(blosc.encode(np.ascontiguousarray(data.transpose(1, 0, 2, 3, 4))))
                    change = plain / grouped - 1  # > 0: grouping `t` stores fewer bytes
                    cases, worst = cases + 1, max(worst, abs(change))
                    totals = [totals[0] + plain, totals[1] + grouped]
                    if abs(change) > 0.005:
                        print(f"{generate.__name__:18s} {'x'.join(map(str, shape)):14s} {name:9s} {cname:4s}"
                              f"  as is {plain:8d}  t grouped {grouped:8d}  {change:+.2%}")
    print(f"{cases} cases; the largest difference {worst:.2%}; "
          f"all together, grouping `t` stores {totals[1] / totals[0] - 1:+.2%} bytes")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--dtype", default="float32", choices=["float32", "float64"])
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("slides").add_argument("paths", nargs="+", type=pathlib.Path)
    commands.add_parser("zstack")
    commands.add_parser("lead-axes")
    args = parser.parse_args()
    dtype = np.dtype(args.dtype).type
    if args.command == "slides":
        slides(args.paths, dtype)
    elif args.command == "zstack":
        zstack(dtype)
    else:
        lead_axes(dtype)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
