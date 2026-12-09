"""The ``htj2k`` zarr-python codec: full nd-lift-ht series round-trips.

Needs the native extension module (``maturin develop`` / an installed
wheel); the whole module is skipped when it is absent, like the other
optional-dependency lanes.
"""

from __future__ import annotations

import json

import numpy as np
import pytest

zarr = pytest.importorskip("zarr", reason="zarr-python v3 not installed")

from nd_image_codecs import codec_series  # noqa: E402
from nd_image_codecs.zarr_codec import Htj2kCodec  # noqa: E402

try:
    from nd_image_codecs import _nd_image_codecs as _native
except ImportError:  # pragma: no cover - source-tree run without the wheel
    _native = None

needs_native = pytest.mark.skipif(
    _native is None or not hasattr(_native, "htj2k_encode"),
    reason="native extension module not built (run `maturin develop`)",
)

AXES = ["t", "c", "z", "y", "x"]
SHAPE = (2, 2, 8, 32, 32)
CHUNKS = (2, 1, 4, 32, 32)


def smooth_volume(dtype: str) -> np.ndarray:
    """Smooth-in-z data inside every dtype's lift budget."""
    t, c, z, y, x = np.meshgrid(*[np.arange(s) for s in SHAPE], indexing="ij")
    base = z * 13 + (x + y) % 7 + t * 5 + c
    info = np.iinfo(dtype)
    scale = max(1, (min(int(info.max), 2**26) - 1) // int(base.max()))
    data = base * scale
    if info.min < 0:
        data = data - (data.max() // 2)
    return data.astype(dtype)


@needs_native
@pytest.mark.parametrize(
    "dtype", ["uint8", "int8", "uint16", "int16", "uint32", "int32"]
)
def test_nd_lift_ht_series_roundtrips(dtype: str) -> None:
    data = smooth_volume(dtype)
    pipeline = codec_series(AXES, list(CHUNKS), dtype, "nd-lift-ht", xy_levels=2)
    # The array-to-bytes serializer is htj2k itself: no "bytes" codec.
    assert pipeline[-1]["name"] == "htj2k"
    store: dict = {}
    array = zarr.create_array(
        store,
        shape=SHAPE,
        chunks=CHUNKS,
        dtype=dtype,
        filters=pipeline[:-1],
        serializer=pipeline[-1],
        compressors=[],
        fill_value=0,
    )
    array[...] = data
    np.testing.assert_array_equal(zarr.open_array(store, mode="r")[...], data)
    # A sub-chunk read (the partial-decode path).
    np.testing.assert_array_equal(array[1, 0, 2:5, 4:9, 3:7], data[1, 0, 2:5, 4:9, 3:7])
    # Every stored chunk is an htj2k container.
    chunks = [v.to_bytes() for k, v in store.items() if k.startswith("c/")]
    assert chunks and all(v[:4] == b"ndht" for v in chunks)


@needs_native
def test_a_derived_level_reads_once_its_data_type_is_signed(tmp_path) -> None:
    """A level holding values below zero, declared with its base's ``uint16``.

    That is a reduced-resolution level derived from an unsigned nd-lift-ht
    array: the 5/3 low-pass is not bounded by its input's range. The refusal
    names the data type that holds the values, and declaring a signed type in
    the array metadata is the whole remedy. Every data type of at most 32 bits
    shares the int32 coefficient plane, so the stored chunks are untouched.

    The level sits in a group with consolidated metadata, as an OME-Zarr
    pyramid does, so the edit is followed by a reconsolidation and the level
    is read through the group, as the usage page says.
    """
    shape = chunks = (4, 32, 32)
    z, y, x = np.meshgrid(*[np.arange(n) for n in shape], indexing="ij")
    level = ((x * 97 + y * 31 + z * 5) % 3187 - 279).astype(np.int16)
    assert (level.min(), level.max()) == (-279, 2907)
    pipeline = codec_series(["z", "y", "x"], list(chunks), "int16", "nd-lift-ht", xy_levels=2)
    assert [c["name"] for c in pipeline][-2:] == ["nd_lift", "htj2k"]
    store = tmp_path / "volume.zarr"
    array = zarr.open_group(str(store), mode="w").create_array(
        "s3",
        shape=shape,
        chunks=chunks,
        dtype="int16",
        filters=pipeline[:-1],
        serializer=pipeline[-1],
        compressors=[],
        fill_value=0,
    )
    array[...] = level

    def edit(data_type: str) -> None:
        metadata = json.loads((store / "s3" / "zarr.json").read_text())
        metadata["data_type"] = data_type
        (store / "s3" / "zarr.json").write_text(json.dumps(metadata))

    def read() -> np.ndarray:
        return zarr.open_group(str(store), mode="r")["s3"][...]

    edit("uint16")
    zarr.consolidate_metadata(str(store))
    with pytest.raises(OverflowError, match="which int16 holds but uint16 does not"):
        read()
    # The level's own metadata alone: the group reads it from the consolidated copy.
    edit("int16")
    with pytest.raises(OverflowError, match="which int16 holds but uint16 does not"):
        read()
    for data_type in ("int16", "int32"):
        edit(data_type)
        zarr.consolidate_metadata(str(store))
        back = read()
        assert back.dtype == np.dtype(data_type)
        np.testing.assert_array_equal(back, level)


def _mixed_fixture_data() -> np.ndarray:
    """Plane 0 a ramp HT coding shrinks, plane 1 hashed noise it cannot."""
    i = np.arange(16 * 16, dtype=np.uint32)
    ramp = (i * 7 % 4096).astype(np.uint16)
    h = (i + 1) * np.uint32(0x9E3779B1)
    h ^= h >> 16
    h *= np.uint32(0x85EBCA6B)
    h ^= h >> 13
    noise = (h & 0xFFFF).astype(np.uint16)
    return np.stack([ramp, noise]).reshape(2, 16, 16)


@needs_native
def test_chunks_are_byte_identical_to_the_rust_codec_fixture() -> None:
    """Python encodes the committed micro-fixture byte-for-byte.

    The Rust `zarrs` codec pins the same file
    (``fixtures/codestreams/tiny-chunk-2x16x16-mixed.ndht``), so this is the
    cross-ecosystem byte-identity gate.
    """
    from conftest import REPO

    shape = [2, 16, 16]
    data = _mixed_fixture_data()
    blob = _native.htj2k_encode(data.tobytes(), list(shape), "uint16", xy_levels=2)
    committed = (
        REPO / "fixtures" / "codestreams" / "tiny-chunk-2x16x16-mixed.ndht"
    ).read_bytes()
    assert blob == committed
    back = _native.htj2k_decode(blob, list(shape), "uint16")
    np.testing.assert_array_equal(np.frombuffer(back, dtype=np.uint16), data.ravel())


@needs_native
def test_version_1_chunks_still_decode() -> None:
    """Chunks written before stored planes existed stay readable."""
    from conftest import REPO

    shape = [4, 8, 8]
    data = np.arange(np.prod(shape), dtype=np.uint16) * 7 % 4096
    committed = (REPO / "fixtures" / "codestreams" / "tiny-chunk-4x8x8.ndht").read_bytes()
    back = _native.htj2k_decode(committed, list(shape), "uint16")
    np.testing.assert_array_equal(np.frombuffer(back, dtype=np.uint16), data)


@needs_native
def test_metadata_round_trips_and_bad_configs_are_refused() -> None:
    codec = Htj2kCodec.from_dict(
        {"name": "htj2k", "configuration": {"xy_levels": 3}}
    )
    assert codec.to_dict() == {
        "name": "htj2k",
        "configuration": {
            "xy_levels": 3,
            "reversible": True,
            "progression": "RPCL",
            "index": True,
        },
    }
    with pytest.raises(ValueError, match="progression"):
        Htj2kCodec(progression="SNAKE")
    with pytest.raises(ValueError, match="xy_levels"):
        Htj2kCodec(xy_levels=40)


@needs_native
def test_float_dtypes_are_refused_with_guidance() -> None:
    import zarr.core.dtype as zdt

    codec = Htj2kCodec()
    with pytest.raises(ValueError, match="nd-zfp"):
        codec.validate(
            shape=(4, 8, 8),
            dtype=zdt.Float32(),
            chunk_grid=None,
        )
