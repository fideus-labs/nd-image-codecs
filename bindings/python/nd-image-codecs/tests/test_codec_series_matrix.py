"""Shared fixture-matrix test for the pure-Python `codec_series` builder.

Runs every case in `fixtures/codec-series/matrix.json` — the cross-language
fixture matrix shared with the Rust and TypeScript builders — and asserts the
produced pipeline JSON matches the committed expected output (or that the case
raises when marked `error`).

The matrix records that a case is refused, not why. The tests after it pin the
wording of the `precincts` refusals, which the Rust (`series.rs`) and
TypeScript (`codec-series.test.ts`) suites pin to the same text, and the
inputs only Python has: tuples, `None`, and values JSON cannot carry.
"""

from __future__ import annotations

import json

import pytest
from conftest import REPO
from nd_image_codecs import codec_series

MATRIX = json.loads((REPO / "fixtures" / "codec-series" / "matrix.json").read_text())
CASES = MATRIX["cases"]


def test_matrix_is_not_truncated() -> None:
    assert len(CASES) > 100


@pytest.mark.parametrize("case", CASES, ids=[c["name"] for c in CASES])
def test_matrix_case(case: dict) -> None:
    kwargs = case.get("options", {})
    if case.get("error"):
        with pytest.raises(ValueError):
            codec_series(case["axes"], case["chunk_shape"], case["dtype"], case["family"], **kwargs)
        return
    got = codec_series(case["axes"], case["chunk_shape"], case["dtype"], case["family"], **kwargs)
    assert got == case["expected"], f"{case['name']}: pipeline diverged from the committed fixture"


ZYX = ["z", "y", "x"]


def htj2k(chunks: list[int], **options) -> dict:
    """The `htj2k` configuration of an nd-lift-ht `uint16` series over `chunks`."""
    series = codec_series(ZYX, chunks, "uint16", "nd-lift-ht", **options)
    assert series[-1]["name"] == "htj2k"
    return series[-1]["configuration"]


def test_precincts_are_copied_into_the_htj2k_configuration_unchanged() -> None:
    given = [[32, 32], [64, 64], [128, 128]]
    configuration = htj2k([32, 256, 256], precincts=given)
    # Not expanded to one entry per resolution: the repeat rule is the codec's.
    assert configuration == {
        "xy_levels": 5,
        "reversible": True,
        "progression": "RPCL",
        "index": True,
        "precincts": [[32, 32], [64, 64], [128, 128]],
    }
    # A copy: editing the pipeline does not reach back into the caller's list.
    configuration["precincts"][0][0] = 1
    assert given == [[32, 32], [64, 64], [128, 128]]


def test_precincts_accept_tuples_and_emit_lists() -> None:
    configuration = htj2k([32, 256, 256], precincts=((64, 128), (128, 128)))
    assert configuration["precincts"] == [[64, 128], [128, 128]]
    assert all(type(pair) is list for pair in configuration["precincts"])
    assert type(configuration["precincts"]) is list
    # So the pipeline equals its own JSON form, like every other builder output.
    assert json.loads(json.dumps(configuration)) == configuration


def test_precincts_accept_numpy_integers_and_emit_ints() -> None:
    np = pytest.importorskip("numpy")
    configuration = htj2k([32, 256, 256], precincts=[[np.int64(256), np.uint16(128)]])
    assert configuration["precincts"] == [[256, 128]]
    assert all(type(side) is int for pair in configuration["precincts"] for side in pair)
    assert json.loads(json.dumps(configuration)) == configuration
    # A NumPy float or bool is no more a side than a Python one.
    for side in (np.float64(256.0), np.bool_(True)):
        with pytest.raises(ValueError, match="pair of integers"):
            htj2k([32, 256, 256], precincts=[[side, 256]])


def test_precincts_are_unchanged_when_xy_levels_is_lowered() -> None:
    # A 64 x 64 chunk plane gets three levels where five were asked for.
    configuration = htj2k([16, 64, 64], precincts=[[16, 16], [32, 32]])
    assert configuration["xy_levels"] == 3
    assert configuration["precincts"] == [[16, 16], [32, 32]]


def test_no_precincts_member_unless_the_option_is_set() -> None:
    assert "precincts" not in htj2k([32, 256, 256])
    assert "precincts" not in htj2k([32, 256, 256], precincts=None)
    assert htj2k([32, 256, 256], precincts=None) == htj2k([32, 256, 256])


@pytest.mark.parametrize(("family", "dtype"), [("nd-delta", "uint16"), ("nd-zfp", "float32")])
def test_other_families_ignore_precincts(family: str, dtype: str) -> None:
    plain = codec_series(ZYX, [32, 256, 256], dtype, family)
    # They do not read the option at all, so not even an invalid list is refused.
    for precincts in ([[128, 128]], [], [[3, 3]]):
        assert codec_series(ZYX, [32, 256, 256], dtype, family, precincts=precincts) == plain
    assert "precincts" not in json.dumps(plain)


#: `(chunk shape, options, the whole message)`. The same text as the Rust
#: `SeriesError::InvalidPrecincts` and the TypeScript `Error`.
PRECINCT_REFUSALS = [
    (
        [32, 256, 256],
        {"precincts": []},
        "precincts must not be empty; leave it unset for maximal precincts",
    ),
    (
        [32, 256, 256],
        {"precincts": [[0, 64]]},
        "precincts[0] = [0, 64]: each side must be a power of two from 1 to 32768",
    ),
    # The level count is checked first, as the builder emits it. Rust's `u8` rules these out.
    (
        [32, 256, 256],
        {"xy_levels": 1.5, "precincts": [[128, 128]]},
        "xy_levels must be an integer in 0..=32, got 1.5",
    ),
    (
        [32, 256, 256],
        {"xy_levels": -1, "precincts": [[128, 128]]},
        "xy_levels must be an integer in 0..=32, got -1",
    ),
    (
        [32, 256, 256],
        {"precincts": [[100, 128]]},
        "precincts[0] = [100, 128]: each side must be a power of two from 1 to 32768",
    ),
    (
        [32, 256, 256],
        {"precincts": [[65536, 65536]]},
        "precincts[0] = [65536, 65536]: each side must be a power of two from 1 to 32768",
    ),
    (
        [32, 256, 256],
        {"precincts": [[64, 64], [1, 64]]},
        "precincts[1] = [1, 64] applies to resolution 1: a side of 1 is allowed only at "
        "resolution 0",
    ),
    (
        [32, 256, 256],
        {"precincts": [[1, 1]]},
        "precincts[0] = [1, 1] applies to resolution 1 (the last entry repeats for every "
        "finer resolution): a side of 1 is allowed only at resolution 0",
    ),
    (
        [32, 256, 256],
        {"precincts": [[64, 64]] * 7},
        "precincts has 7 entries, but xy_levels = 5 gives 6 resolutions; give at most one "
        "[width, height] per resolution, coarsest first",
    ),
    (
        [32, 256, 256],
        {"xy_levels": 0, "precincts": [[64, 64]] * 2},
        "precincts has 2 entries, but xy_levels = 0 gives 1 resolution; give at most one "
        "[width, height] per resolution, coarsest first",
    ),
    # Five entries fit the five levels asked for; the three levels a 64 x 64
    # chunk plane gets allow four. The message states the emitted count.
    (
        [16, 64, 64],
        {"precincts": [[4, 4], [8, 8], [16, 16], [32, 32], [64, 64]]},
        "precincts has 5 entries, but the builder lowers xy_levels from 5 to 3 for the "
        "64 x 64 (y, x) chunk plane, and a list for xy_levels = 3 has at most 4; shorten "
        "it, or give a single entry to use one size at every resolution",
    ),
    # The plane is (y, x): height first.
    (
        [1, 16, 1024],
        {"precincts": [[16, 16]] * 6},
        "precincts has 6 entries, but the builder lowers xy_levels from 5 to 4 for the "
        "16 x 1024 (y, x) chunk plane, and a list for xy_levels = 4 has at most 5; shorten "
        "it, or give a single entry to use one size at every resolution",
    ),
]


@pytest.mark.parametrize(
    ("chunks", "options", "message"), PRECINCT_REFUSALS, ids=range(len(PRECINCT_REFUSALS))
)
def test_invalid_precincts_are_refused_with_the_shared_message(
    chunks: list[int], options: dict, message: str
) -> None:
    with pytest.raises(ValueError) as refusal:
        codec_series(ZYX, chunks, "uint16", "nd-lift-ht", **options)
    assert str(refusal.value) == message


@pytest.mark.parametrize(
    ("precincts", "message"),
    [
        ("128x128", "precincts must be a list of [width, height] pairs, got '128x128'"),
        (128, "precincts must be a list of [width, height] pairs, got 128"),
        ([128, 128], "precincts[0] = 128: each entry must be a [width, height] pair of integers"),
        ([[128]], "precincts[0] = [128]: each entry must be a [width, height] pair of integers"),
        (
            [[64, 64], [128, 128, 128]],
            "precincts[1] = [128, 128, 128]: each entry must be a [width, height] pair of integers",
        ),
        (
            [[128.0, 128]],
            "precincts[0] = [128.0, 128]: each entry must be a [width, height] pair of integers",
        ),
        (
            [["128", "128"]],
            "precincts[0] = ['128', '128']: each entry must be a [width, height] pair of integers",
        ),
        # `True` is an `int` in Python, and not a precinct side.
        (
            [[True, 2]],
            "precincts[0] = [True, 2]: each entry must be a [width, height] pair of integers",
        ),
    ],
)
def test_a_precincts_value_that_is_not_a_list_of_pairs_is_refused(
    precincts: object, message: str
) -> None:
    with pytest.raises(ValueError) as refusal:
        codec_series(ZYX, [32, 256, 256], "uint16", "nd-lift-ht", precincts=precincts)
    assert str(refusal.value) == message


def test_a_list_too_long_is_refused_before_its_entries_are_read() -> None:
    # At most 33 entries ever fit, so the length is checked first: entries past it are
    # neither checked nor copied, and the refusal is the length's, even when they are not
    # pairs at all.
    precincts = [[64, 64]] * 6 + ["not a pair"] * 100_000
    with pytest.raises(ValueError) as refusal:
        codec_series(ZYX, [32, 256, 256], "uint16", "nd-lift-ht", precincts=precincts)
    assert str(refusal.value) == (
        "precincts has 100006 entries, but xy_levels = 5 gives 6 resolutions; give at most one "
        "[width, height] per resolution, coarsest first"
    )
    # A lowered level count keeps its own message.
    with pytest.raises(ValueError) as refusal:
        codec_series(ZYX, [16, 64, 64], "uint16", "nd-lift-ht", precincts=[[4, 4]] * 4 + [None])
    assert str(refusal.value) == (
        "precincts has 5 entries, but the builder lowers xy_levels from 5 to 3 for the "
        "64 x 64 (y, x) chunk plane, and a list for xy_levels = 3 has at most 4; shorten "
        "it, or give a single entry to use one size at every resolution"
    )


def test_one_precinct_entry_is_never_too_long() -> None:
    # An 8 x 8 chunk plane gets no decomposition: one resolution, one entry.
    configuration = htj2k([1, 8, 8], precincts=[[64, 64]])
    assert configuration["xy_levels"] == 0
    assert configuration["precincts"] == [[64, 64]]
