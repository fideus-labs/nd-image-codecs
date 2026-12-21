"""nd-delta end-to-end round-trip via ``zarr-python``.

Authors nd-delta pipelines with :func:`nd_image_codecs.codec_series`, writes
OME-Zarr-shaped arrays through ``zarr-python`` v3, and asserts bit-exact
round-trips on realistic microscopy-like data. Every codec in the nd-delta
family already exists (``transpose``, ``numcodecs.delta``, ``bytes``,
``blosc``), so this validates the builder's output against real
implementations. Float arrays, which the builder gives no delta, must read
back bit for bit as well.
"""

from __future__ import annotations

import numpy as np
import pytest

zarr = pytest.importorskip("zarr", minversion="3.0")

from nd_image_codecs import codec_series  # noqa: E402
from synthetic import microscopy_volume  # noqa: E402


def write_and_read(
    data: np.ndarray,
    axes: list[str],
    chunks: tuple[int, ...],
    pipeline: list[dict],
    fill_value: float = 0,
    config: dict | None = None,
) -> np.ndarray:
    """Write `data` through `pipeline` with zarr-python and read it back."""
    # Split the flat codec list at the array→bytes boundary the way
    # zarr-python's create_array expects: filters (array→array),
    # serializer (array→bytes), compressors (bytes→bytes).
    serializer_at = next(i for i, c in enumerate(pipeline) if c["name"] == "bytes")
    store: dict = {}
    arr = zarr.create_array(
        store,
        shape=data.shape,
        chunks=chunks,
        dtype=data.dtype,
        filters=pipeline[:serializer_at],
        serializer=pipeline[serializer_at],
        compressors=pipeline[serializer_at + 1 :],
        dimension_names=axes,
        fill_value=fill_value,
        config=config,
    )
    arr[:] = data
    return zarr.open_array(store, mode="r")[:]


@pytest.mark.parametrize("backend", ["zstd", "lz4"])
def test_tczyx_microscopy_roundtrip(backend: str) -> None:
    axes = ["t", "c", "z", "y", "x"]
    chunks = (4, 1, 16, 32, 32)
    data = microscopy_volume(shape=(4, 2, 16, 32, 32))
    pipeline = codec_series(axes, list(chunks), "uint16", "nd-delta", delta_backend=backend)
    assert [c["name"] for c in pipeline] == [
        "transpose",
        "numcodecs.delta",
        "bytes",
        "blosc",
    ]
    back = write_and_read(data, axes, chunks, pipeline)
    np.testing.assert_array_equal(back, data)


def test_zyx_volume_roundtrip() -> None:
    axes = ["z", "y", "x"]
    chunks = (16, 32, 32)
    data = microscopy_volume(shape=(1, 1, 16, 32, 32))[0, 0]
    pipeline = codec_series(axes, list(chunks), "uint16", "nd-delta")
    back = write_and_read(data, axes, chunks, pipeline)
    np.testing.assert_array_equal(back, data)


def test_yx_plane_no_transpose_roundtrip() -> None:
    # With no grouped z/t there is no delta axis to move: the pipeline is
    # transpose-free and must still round-trip.
    axes = ["y", "x"]
    chunks = (32, 32)
    data = microscopy_volume(shape=(1, 1, 1, 32, 32))[0, 0, 0]
    pipeline = codec_series(axes, list(chunks), "uint16", "nd-delta")
    assert pipeline[0]["name"] == "numcodecs.delta"
    back = write_and_read(data, axes, chunks, pipeline)
    np.testing.assert_array_equal(back, data)


def test_partial_edge_chunks_roundtrip() -> None:
    # Array extent not divisible by the chunk shape exercises edge chunks.
    axes = ["z", "y", "x"]
    chunks = (16, 32, 32)
    data = microscopy_volume(shape=(1, 1, 24, 50, 50))[0, 0]
    pipeline = codec_series(axes, list(chunks), "uint16", "nd-delta")
    back = write_and_read(data, axes, chunks, pipeline)
    np.testing.assert_array_equal(back, data)


def test_extreme_values_roundtrip() -> None:
    # Delta wraps around at the dtype boundary; wrap-around must be exact.
    axes = ["z", "y", "x"]
    chunks = (8, 16, 16)
    rng = np.random.default_rng(11)
    data = rng.integers(0, 2**16, size=(8, 16, 16), dtype=np.uint16)
    data[0] = 0
    data[1] = np.iinfo(np.uint16).max
    pipeline = codec_series(axes, list(chunks), "uint16", "nd-delta")
    back = write_and_read(data, axes, chunks, pipeline)
    np.testing.assert_array_equal(back, data)


def _float_images(shape: tuple[int, ...], dtype: str) -> dict[str, np.ndarray]:
    """Float images a delta does not survive (issue #48): its differences can
    round once neighbours are more than a factor of two apart, and the running
    sum that undoes them can carry the error on into later values."""
    rng = np.random.default_rng(48)
    spots = rng.random(shape) < 0.02
    special = rng.normal(0.0, 3.0, shape)
    special.flat[:6] = [0.0, -0.0, np.nan, np.inf, -np.inf, np.finfo(dtype).tiny / 4]
    images = {
        "noise around zero": rng.normal(0.0, 3.0, shape),
        "zeros and bright spots": np.where(spots, rng.uniform(100.0, 4000.0, shape), 0.0),
        "uniform random": rng.uniform(0.0, 1000.0, shape),
        "signed zero, nan, infinities, subnormal": special,
    }
    return {name: image.astype(dtype) for name, image in images.items()}


@pytest.mark.parametrize("dtype", ["float32", "float64"])
@pytest.mark.parametrize("backend", ["zstd", "lz4"])
@pytest.mark.parametrize(
    ("axes", "chunks", "names"),
    [
        (["z", "y", "x"], (16, 32, 32), ["bytes", "blosc"]),
        # Nothing is transformed, so a chunked `t` stays leading: no transpose.
        (["t", "c", "z", "y", "x"], (4, 1, 8, 16, 16), ["bytes", "blosc"]),
        (["z", "c", "y", "x"], (8, 2, 16, 16), ["transpose", "bytes", "blosc"]),
    ],
)
def test_float_roundtrip_is_bit_exact(
    dtype: str, backend: str, axes: list[str], chunks: tuple[int, ...], names: list[str]
) -> None:
    pipeline = codec_series(axes, list(chunks), dtype, "nd-delta", delta_backend=backend)
    # No delta for a float dtype: the series is bitshuffle + blosc alone.
    assert [c["name"] for c in pipeline] == names
    bits = f"u{np.dtype(dtype).itemsize}"
    for name, data in _float_images(chunks, dtype).items():
        back = write_and_read(data, axes, chunks, pipeline)
        assert back.dtype == data.dtype
        # Bit patterns, not values: `==` passes a 0.0 read back for -0.0 and
        # fails a NaN read back intact.
        np.testing.assert_array_equal(back.view(bits), data.view(bits), err_msg=name)


@pytest.mark.parametrize(
    ("dtype", "payload", "fill"),
    [
        ("float32", 0x7FC00123, np.nan),
        ("float64", 0x7FF8000000000123, np.nan),
        ("float32", 0x80000000, 0.0),
        ("float64", 0x8000000000000000, 0.0),
    ],
)
def test_float_chunk_equal_to_fill_kept_with_write_empty_chunks(
    dtype: str, payload: int, fill: float
) -> None:
    # By default zarr-python stores no chunk that is all fill value. It
    # counts any NaN equal to a NaN fill value, and 3.1.0 counts -0.0 equal
    # to a 0.0 one, so the payload or the sign is lost before the codecs see
    # it; `write_empty_chunks` keeps both (codec-series.md). Only the
    # `write_empty_chunks` half is asserted: the default is zarr-python's
    # (NaN lost in 3.1.0 and 3.4.2, -0.0 only in 3.1.0), and the test extra
    # does not pin zarr.
    axes, chunks = ["z", "y", "x"], (2, 2, 2)
    pipeline = codec_series(axes, list(chunks), dtype, "nd-delta")
    bits = f"u{np.dtype(dtype).itemsize}"
    data = np.full(chunks, payload, dtype=bits).view(dtype)
    kept = write_and_read(
        data, axes, chunks, pipeline, fill_value=fill, config={"write_empty_chunks": True}
    )
    np.testing.assert_array_equal(kept.view(bits), data.view(bits))


def test_nd_delta_beats_raw_on_correlated_data() -> None:
    # Sanity-check the premise, not just correctness: on smooth volumetric
    # data the nd-delta pipeline must compress.
    axes = ["z", "y", "x"]
    chunks = (16, 64, 64)
    data = microscopy_volume(shape=(1, 1, 16, 64, 64))[0, 0]
    pipeline = codec_series(axes, list(chunks), "uint16", "nd-delta")
    serializer_at = next(i for i, c in enumerate(pipeline) if c["name"] == "bytes")
    store: dict = {}
    arr = zarr.create_array(
        store,
        shape=data.shape,
        chunks=chunks,
        dtype=data.dtype,
        filters=pipeline[:serializer_at],
        serializer=pipeline[serializer_at],
        compressors=pipeline[serializer_at + 1 :],
        fill_value=0,
    )
    arr[:] = data
    stored = sum(len(v) for k, v in store.items() if k.startswith("c/"))
    assert stored < data.nbytes, f"nd-delta did not compress: {stored} >= {data.nbytes}"
