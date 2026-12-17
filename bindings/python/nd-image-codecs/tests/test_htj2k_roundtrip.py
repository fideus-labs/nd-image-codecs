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


def _first_cod_payload(chunk: bytes) -> bytes:
    """The ``COD`` payload of the first codestream in an ``htj2k`` chunk."""
    pos = chunk.index(b"\xff\x4f\xff\x51") + 2  # SOC, then SIZ
    while True:
        marker = int.from_bytes(chunk[pos : pos + 2], "big")
        length = int.from_bytes(chunk[pos + 2 : pos + 4], "big")
        assert marker != 0xFF90, "reached SOT without a COD"
        if marker == 0xFF52:
            return chunk[pos + 4 : pos + 2 + length]
        pos += 2 + length


@needs_native
def test_a_series_built_with_precincts_round_trips_through_zarr(tmp_path) -> None:
    """``codec_series(..., precincts=...)`` authors a store zarr-python reads back.

    The builder is where a store gets its precincts: the option goes into the
    ``htj2k`` configuration, zarr writes that configuration to ``zarr.json``,
    and the chunks carry the partition. The 64 x 64 chunk plane also takes the
    path where the builder lowers ``xy_levels`` (five asked for, three emitted)
    and leaves the list alone.
    """
    axes, shape, chunks = ["z", "y", "x"], (4, 128, 128), (2, 64, 64)
    precincts = [[16, 16], [32, 32]]
    z, y, x = np.meshgrid(*[np.arange(n) for n in shape], indexing="ij")
    data = (z * 40 + (x * 3 + y * 5) % 251 + (x // 9) * 17).astype(np.uint16)

    # Tuples in, lists out: the pipeline equals its own JSON form.
    pipeline = codec_series(
        axes, list(chunks), "uint16", "nd-lift-ht", precincts=[tuple(p) for p in precincts]
    )
    assert pipeline == json.loads(json.dumps(pipeline))
    assert pipeline[-1] == {
        "name": "htj2k",
        "configuration": {
            "xy_levels": 3,
            "reversible": True,
            "progression": "RPCL",
            "index": True,
            "precincts": precincts,
        },
    }

    store = tmp_path / "precincts.zarr"
    array = zarr.create_array(
        str(store),
        shape=shape,
        chunks=chunks,
        dtype="uint16",
        filters=pipeline[:-1],
        serializer=pipeline[-1],
        compressors=[],
        fill_value=0,
    )
    array[...] = data

    back = zarr.open_array(str(store), mode="r")
    np.testing.assert_array_equal(back[...], data)
    # A window inside one chunk, and one across four.
    np.testing.assert_array_equal(back[1, 5:20, 40:60], data[1, 5:20, 40:60])
    np.testing.assert_array_equal(back[1:3, 50:80, 60:70], data[1:3, 50:80, 60:70])

    # The stored metadata carries the member, as given.
    stored = json.loads((store / "zarr.json").read_text())["codecs"]
    assert stored[-1]["name"] == "htj2k"
    assert stored[-1]["configuration"]["precincts"] == precincts
    assert stored[-1]["configuration"]["xy_levels"] == 3

    # Every chunk holds codestreams (container version 1, no stored plane)
    # whose COD declares the partition: Scod bit 0, then one precinct byte per
    # resolution, PPx in the low nibble. [16, 16] is exponent 4, [32, 32] is 5,
    # repeated for resolutions 2 and 3.
    chunk_files = sorted(p for p in (store / "c").rglob("*") if p.is_file())
    assert len(chunk_files) == 8
    for path in chunk_files:
        chunk = path.read_bytes()
        assert chunk[:4] == b"ndht" and chunk[4] == 1, path
        cod = _first_cod_payload(chunk)
        assert cod[0] & 1 == 1, "Scod bit 0: precincts are defined in the COD"
        assert cod[5] == 3, "three decomposition levels"
        assert cod[10:] == bytes([0x44, 0x55, 0x55, 0x55])

    # The same array without the option: maximal precincts, no member.
    plain = codec_series(axes, list(chunks), "uint16", "nd-lift-ht")
    assert "precincts" not in plain[-1]["configuration"]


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
def test_precinct_chunks_are_byte_identical_to_the_rust_codec_fixture() -> None:
    """Python encodes the committed precinct micro-fixture byte-for-byte.

    The Rust and TypeScript tests pin the same file
    (``fixtures/codestreams/tiny-chunk-32x32-precincts.ndht``). A binding that
    dropped ``precincts`` on its way to the encoder would still round-trip its
    own chunks, so this is what shows the member reaches the encoder, both
    through the native function and through the codec class zarr runs.
    """
    import asyncio

    from zarr.core.array_spec import ArrayConfig, ArraySpec
    from zarr.core.buffer import default_buffer_prototype
    from zarr.core.dtype import UInt16

    from conftest import REPO

    shape = [32, 32]
    data = (np.arange(32 * 32, dtype=np.uint32) * 7 % 4096).astype(np.uint16).reshape(shape)
    committed = (
        REPO / "fixtures" / "codestreams" / "tiny-chunk-32x32-precincts.ndht"
    ).read_bytes()
    assert committed[4] == 1, "the fixture plane is a codestream, not a stored plane"

    blob = _native.htj2k_encode(
        data.tobytes(), list(shape), "uint16", xy_levels=2, precincts=[[8, 8], [16, 16]]
    )
    assert blob == committed
    # Tuples arrive the same as lists.
    assert committed == _native.htj2k_encode(
        data.tobytes(), list(shape), "uint16", xy_levels=2, precincts=((8, 8), (16, 16))
    )
    # Without the member the chunk is a different one.
    assert _native.htj2k_encode(data.tobytes(), list(shape), "uint16", xy_levels=2) != committed

    # The codec class, as zarr calls it.
    codec = Htj2kCodec(xy_levels=2, precincts=[[8, 8], [16, 16]])
    prototype = default_buffer_prototype()
    spec = ArraySpec(
        shape=tuple(shape),
        dtype=UInt16(),
        fill_value=0,
        config=ArrayConfig(order="C", write_empty_chunks=True),
        prototype=prototype,
    )
    encoded = asyncio.run(
        codec._encode_single(prototype.nd_buffer.from_numpy_array(data), spec)
    )
    assert encoded.to_bytes() == committed

    back = _native.htj2k_decode(committed, list(shape), "uint16")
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


def test_precincts_round_trip_through_metadata() -> None:
    """Set, the member is written as given; unset, it is not written at all."""
    from nd_image_codecs import Htj2k

    # Unset: the four members metadata has always carried, for both classes.
    plain = {"xy_levels": 5, "reversible": True, "progression": "RPCL", "index": True}
    assert Htj2kCodec().precincts is None
    assert Htj2kCodec().to_dict() == {"name": "htj2k", "configuration": plain}
    assert Htj2k().to_dict() == {"name": "htj2k", "configuration": plain}
    assert Htj2k.from_config(plain).to_dict()["configuration"] == plain

    for precincts in ([[256, 256]], [[32, 64], [128, 128], [256, 512]]):
        configuration = {**plain, "precincts": precincts}
        metadata = {"name": "htj2k", "configuration": configuration}
        codec = Htj2kCodec.from_dict(metadata)
        # Not expanded to one entry per resolution, and JSON-shaped again on the way out.
        assert codec.to_dict() == metadata
        assert json.loads(json.dumps(codec.to_dict())) == metadata
        assert Htj2kCodec.from_dict(codec.to_dict()) == codec
        assert Htj2k.from_config(configuration).to_dict() == metadata
        assert Htj2k(precincts=precincts).to_dict() == metadata

    # NumPy integers are sizes too, and leave as plain `int`, which JSON can carry.
    sides = [[np.int32(256), np.int64(256)]]
    assert json.loads(json.dumps(Htj2kCodec(precincts=sides).to_dict())) == Htj2kCodec(
        precincts=[[256, 256]]
    ).to_dict()
    assert Htj2k(precincts=sides).to_dict() == Htj2k(precincts=[[256, 256]]).to_dict()

    # Lists and tuples are the same configuration, and the codec stays hashable: zarr
    # hashes its codecs.
    as_lists = Htj2kCodec(precincts=[[64, 128], [256, 256]])
    as_tuples = Htj2kCodec(precincts=((64, 128), (256, 256)))
    assert as_lists == as_tuples
    assert hash(as_lists) == hash(as_tuples)
    assert as_lists.precincts == ((64, 128), (256, 256))
    assert as_lists != Htj2kCodec()
    assert len({as_lists, as_tuples, Htj2kCodec()}) == 2


#: ``(configuration, text the refusal must contain)``: the rules of
#: ``spec/codecs/htj2k/README.md``, which the Rust core states in
#: ``ndic_core::precinct_exponents``.
BAD_PRECINCTS = [
    ({"precincts": []}, "precincts must not be empty"),
    ({"precincts": [[0, 64]]}, "precincts[0] = [0, 64]: each side must be a power of two"),
    ({"precincts": [[64, 64], [64, 100]]}, "precincts[1] = [64, 100]: each side"),
    ({"precincts": [[65536, 65536]]}, "precincts[0] = [65536, 65536]: each side"),
    ({"precincts": [[-64, 64]]}, "precincts[0] = [-64, 64]: each side"),
    # A side of 1 above resolution 0, directly and through the repeat rule.
    (
        {"precincts": [[64, 64], [1, 64]]},
        "precincts[1] = [1, 64] applies to resolution 1: a side of 1",
    ),
    (
        {"precincts": [[1, 1]]},
        "precincts[0] = [1, 1] applies to resolution 1 (the last entry repeats",
    ),
    # More entries than resolutions.
    (
        {"xy_levels": 1, "precincts": [[8, 8], [16, 16], [32, 32]]},
        "precincts has 3 entries, but xy_levels = 1 gives 2 resolutions",
    ),
    ({"xy_levels": 0, "precincts": [[8, 8], [8, 8]]}, "gives 1 resolution;"),
    # Python's types do not make an entry a pair of integers, so the codec does.
    ({"precincts": [256, 256]}, "precincts[0] = 256: each entry must be a [width, height] pair"),
    ({"precincts": [[256]]}, "precincts[0] = [256]: each entry must be"),
    ({"precincts": [[256, 256, 256]]}, "precincts[0] = [256, 256, 256]: each entry must be"),
    ({"precincts": [[256.0, 256]]}, "precincts[0] = [256.0, 256]: each entry must be"),
    ({"precincts": [["256", "256"]]}, "each entry must be"),
    ({"precincts": [[True, 256]]}, "each entry must be"),
    ({"precincts": "256x256"}, "precincts must be a list of [width, height] pairs"),
    ({"precincts": 256}, "precincts must be a list of [width, height] pairs"),
]


@pytest.mark.parametrize(("configuration", "reason"), BAD_PRECINCTS, ids=range(len(BAD_PRECINCTS)))
def test_invalid_precincts_are_refused_when_the_codec_is_created(
    configuration: dict, reason: str
) -> None:
    """Both codec classes refuse the list at creation, not at the first encode."""
    from nd_image_codecs import Htj2k

    for create in (
        lambda: Htj2kCodec(**configuration),
        lambda: Htj2kCodec.from_dict({"name": "htj2k", "configuration": configuration}),
        lambda: Htj2k(**configuration),
        lambda: Htj2k.from_config(configuration),
    ):
        with pytest.raises(ValueError) as excinfo:
            create()
        assert str(excinfo.value).startswith("htj2k: precincts"), excinfo.value
        assert reason in str(excinfo.value), excinfo.value


@pytest.mark.parametrize("xy_levels", [33, 1.5, 10**18, -1, True, "5"])
def test_precincts_need_a_level_count_from_0_to_32(xy_levels: object) -> None:
    """The precinct rules run once per resolution, so the level count, as given, comes first.

    The plain :class:`Htj2k` checks nothing else about its levels: a fraction used to be
    truncated for the check and written as given, and a huge count to run the check that many
    times.
    """
    from nd_image_codecs import Htj2k

    configuration = {"xy_levels": xy_levels, "precincts": [[16, 16]]}
    for create in (
        lambda: Htj2kCodec(**configuration),
        lambda: Htj2kCodec.from_dict({"name": "htj2k", "configuration": configuration}),
        lambda: Htj2k(**configuration),
        lambda: Htj2k.from_config(configuration),
    ):
        with pytest.raises(ValueError, match=r"^htj2k: xy_levels must be"):
            create()
    # The bound itself is valid, and what is written is what was checked.
    configuration = {"xy_levels": 32, "precincts": [[16, 16]]}
    assert Htj2k.from_config(configuration).to_dict()["configuration"] == {
        "xy_levels": 32,
        "reversible": True,
        "progression": "RPCL",
        "index": True,
        "precincts": [[16, 16]],
    }
    assert Htj2kCodec(**configuration).to_dict() == Htj2k(**configuration).to_dict()


def test_a_null_precincts_member_is_refused() -> None:
    """Absent is how "unset" is spelled in metadata; ``null`` is not a list."""
    from nd_image_codecs import Htj2k

    with pytest.raises(ValueError, match="precincts must be a list"):
        Htj2kCodec.from_dict({"name": "htj2k", "configuration": {"precincts": None}})
    with pytest.raises(ValueError, match="precincts must be a list"):
        Htj2k.from_config({"precincts": None})
    # In code, `None` is the default and means maximal precincts.
    assert Htj2kCodec(precincts=None) == Htj2kCodec()


def test_valid_precinct_edge_cases_are_accepted() -> None:
    # A side of 1 when resolution 0 is the only resolution, and at resolution 0 of several.
    assert Htj2kCodec(xy_levels=0, precincts=[[1, 1]]).precincts == ((1, 1),)
    assert Htj2kCodec(xy_levels=1, precincts=[[1, 2], [2, 2]]).precincts == ((1, 2), (2, 2))
    # The largest side, and a full list.
    full = [[1, 1], [2, 2], [4, 4], [8, 8], [16, 16], [32768, 32768]]
    assert Htj2kCodec(precincts=full).to_dict()["configuration"]["precincts"] == full


@pytest.mark.parametrize("dtype", [np.uint8, np.int64, np.uint64])
def test_a_numpy_level_count_is_checked_as_an_integer(dtype: type) -> None:
    # Under NumPy 1.x, `np.uint64(2) + 1` is a float, which `range` refuses.
    from nd_image_codecs._precincts import check_precincts

    assert check_precincts([[8, 8]], dtype(2)) == [[8, 8]]
    with pytest.raises(ValueError, match="gives 3 resolutions"):
        check_precincts([[8, 8]] * 4, dtype(2))


@pytest.mark.parametrize("precincts", [[[32, 32]], None])
@pytest.mark.parametrize("dtype", [np.uint8, np.int64, np.uint64])
def test_a_numpy_level_count_is_written_as_json(dtype: type, precincts: list | None) -> None:
    """Codec metadata is JSON, and ``json.dumps`` refuses a NumPy integer."""
    from nd_image_codecs import Htj2k

    expected = {"xy_levels": 2, "reversible": True, "progression": "RPCL", "index": True}
    if precincts is not None:
        expected["precincts"] = precincts
    for metadata in (
        Htj2k(xy_levels=dtype(2), precincts=precincts).to_dict(),
        Htj2kCodec(xy_levels=dtype(2), precincts=precincts).to_dict(),
    ):
        assert json.loads(json.dumps(metadata)) == {"name": "htj2k", "configuration": expected}
        assert type(metadata["configuration"]["xy_levels"]) is int
    # The builder, both when it emits the count asked for and when it lowers it for a small plane.
    for shape, levels in (([256, 256], 2), ([16, 16], 1)):
        series = codec_series(
            ["y", "x"], shape, "uint16", "nd-lift-ht", xy_levels=dtype(2), precincts=precincts
        )
        configuration = json.loads(json.dumps(series))[-1]["configuration"]
        assert configuration["xy_levels"] == levels
        assert type(series[-1]["configuration"]["xy_levels"]) is int


@needs_native
def test_the_native_encoder_refuses_invalid_precincts_too() -> None:
    """The core applies the same rules at encode time, with the same words."""
    data = np.zeros((16, 16), dtype=np.uint16)
    with pytest.raises(ValueError, match=r"htj2k: precincts\[0\] = \[100, 128\]: each side"):
        _native.htj2k_encode(data.tobytes(), [16, 16], "uint16", precincts=[[100, 128]])
    with pytest.raises(ValueError, match="htj2k: precincts must not be empty"):
        _native.htj2k_encode(data.tobytes(), [16, 16], "uint16", precincts=[])


@needs_native
@pytest.mark.parametrize(
    ("precincts", "reason"),
    [
        ([[True, 8], [8, 8]], "a precinct side must be an integer, not a bool"),
        (((8, 8), (8, False)), "a precinct side must be an integer, not a bool"),
        ([[np.True_, 8], [8, 8]], "a precinct side must be an integer, not a bool"),
        ([[8, 8], [np.False_, 8]], "a precinct side must be an integer, not a bool"),
    ],
)
def test_the_native_encoder_refuses_a_bool_side(precincts: object, reason: str) -> None:
    """``bool`` is an ``int`` in Python, but ``True`` is not a precinct side of 1.

    The codec classes and the builder refuse it in Python; the native function, which
    ``nd_image_codecs`` documents for direct use, refuses it with the ``TypeError`` it gives
    any side that is not an integer. ``[[1, 8], [8, 8]]`` is valid at one level, so the first
    case would encode if ``True`` were taken as 1.
    """
    data = np.zeros((64, 64), dtype=np.uint16).tobytes()
    with pytest.raises(TypeError, match=rf"^argument 'precincts': .*{reason}"):
        _native.htj2k_encode(data, [64, 64], "uint16", xy_levels=1, precincts=precincts)
    assert _native.htj2k_encode(data, [64, 64], "uint16", xy_levels=1, precincts=[[1, 8], [8, 8]])
    # NumPy integers are integers, not booleans.
    assert _native.htj2k_encode(
        data, [64, 64], "uint16", xy_levels=1, precincts=[[np.uint16(1), 8], [8, np.int64(8)]]
    ) == _native.htj2k_encode(data, [64, 64], "uint16", xy_levels=1, precincts=[[1, 8], [8, 8]])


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
