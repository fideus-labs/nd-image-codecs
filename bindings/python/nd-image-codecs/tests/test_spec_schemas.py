"""The codec schemas must match the codecs they describe.

Two kinds of schema are held to account here. ``spec/codecs/<name>/schema.json``
is what this project would submit to
[zarr-extensions](https://github.com/zarr-developers/zarr-extensions) for its
own codecs (``nd_lift``, ``htj2k``); ``spec/vendor/*.schema.json`` are
verbatim copies of the *registered* ``zfp`` and ``reshape`` schemas, which
the nd-zfp family adopted instead of registering an ``nd_zfp`` name. A
specification that drifts from the implementation is worse than none, so:

- every codec object the committed fixture matrix produces validates against
  the schema for its name — the vendored upstream schema for ``zfp`` and
  ``reshape``, so the builders cannot emit anything the registered codecs
  would not accept, and
- every configuration the codecs *reject* is rejected by the schema too, so
  the schema is not merely permissive.
"""

from __future__ import annotations

import json
import pathlib

import pytest

jsonschema = pytest.importorskip("jsonschema")

from conftest import REPO  # noqa: E402
from nd_image_codecs._precincts import check_precincts  # noqa: E402

SPEC = REPO / "spec" / "codecs"
VENDOR = REPO / "spec" / "vendor"
MATRIX = REPO / "fixtures" / "codec-series" / "matrix.json"

#: The codecs this project specifies (stock Zarr codecs are out of scope).
OURS = {"nd_lift", "htj2k"}
#: Registered codecs the builders emit, validated against the vendored
#: upstream schemas.
ADOPTED = {"zfp", "reshape"}


def schema_for(name: str) -> dict:
    path = (VENDOR / f"{name}.schema.json") if name in ADOPTED else (
        SPEC / name / "schema.json"
    )
    assert path.is_file(), f"{name} has no schema at {path}"
    return json.loads(path.read_text())


def matrix_codecs() -> list[dict]:
    cases = json.loads(MATRIX.read_text())["cases"]
    return [
        codec
        for case in cases
        for codec in case.get("expected", [])
        if codec["name"] in OURS | ADOPTED
    ]


def test_the_matrix_exercises_every_specified_codec() -> None:
    """A schema nothing validates against would pass vacuously."""
    names = {codec["name"] for codec in matrix_codecs()}
    assert names == OURS | ADOPTED, f"the fixture matrix only produces {sorted(names)}"


def test_every_builder_emitted_codec_validates() -> None:
    schemas = {name: schema_for(name) for name in OURS | ADOPTED}
    for codec in matrix_codecs():
        jsonschema.validate(codec, schemas[codec["name"]])


@pytest.mark.parametrize("name", sorted(OURS))
def test_schemas_are_valid_json_schema(name: str) -> None:
    schema = schema_for(name)
    jsonschema.Draft202012Validator.check_schema(schema)
    assert schema["properties"]["name"]["const"] == name


@pytest.mark.parametrize("name", sorted(ADOPTED))
def test_vendored_schemas_are_valid_json_schema(name: str) -> None:
    jsonschema.Draft202012Validator.check_schema(schema_for(name))


#: Configurations the schemas must reject. Most are things the codecs refuse
#: too; the exception is deliberate: the schemas are a contract about what a
#: conforming **writer** may emit, while the parsers are **readers** and may
#: accept more. Legacy ``dims`` is exactly that case — `NdZfpCodec.from_dict`
#: and the Rust ``NdZfpConfig`` keep accepting it so pre-adoption ``nd_zfp``
#: stores stay decodable, but the registered ``zfp`` schema (and therefore
#: every builder) must never emit it. Do not "fix" the parsers to match the
#: schema here.
REJECTED = [
    # Unknown members are errors, not ignored fields.
    ("htj2k", {"name": "htj2k", "configuration": {"xy_levels": 5, "bogus": 1}}),
    # The registered zfp schema: exactly the mode's own parameter, and no
    # legacy `dims` — a writer emitting either would break interop (readers
    # still accept `dims`; see the note above).
    ("zfp", {"name": "zfp", "configuration": {"mode": "reversible", "rate": 8.0}}),
    ("zfp", {"name": "zfp", "configuration": {"mode": "reversible", "dims": 3}}),
    ("zfp", {"name": "zfp", "configuration": {"mode": "fixed_rate"}}),
    ("zfp", {"name": "zfp", "configuration": {"mode": "lossless"}}),
    ("reshape", {"name": "reshape", "configuration": {}}),
    ("nd_lift", {"name": "nd_lift", "configuration": {"version": "0.1", "transforms": [
        {"axis": "z", "dimension": 0, "kind": "haar", "levels": 1, "quantize": True}
    ]}}),
    # Out-of-range values.
    ("htj2k", {"name": "htj2k", "configuration": {"xy_levels": 40}}),
    ("htj2k", {"name": "htj2k", "configuration": {"progression": "SNAKE"}}),
    # htj2k precincts: a non-empty list of [width, height] pairs of powers of
    # two up to 32768, a side of 1 only in the first (coarsest) entry.
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": []}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": None}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [256, 256]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[256]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[256, 256, 256]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[3, 256]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[0, 256]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[256, 65536]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[256.5, 256]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [["256", "256"]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[64, 64], [1, 64]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[64, 64]] * 34}}),
    # A lone pair repeats for every resolution, so a side of 1 in it needs an
    # explicit xy_levels of 0 (the default is 5), which takes one pair at most.
    ("htj2k", {"name": "htj2k", "configuration": {"precincts": [[1, 1]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"xy_levels": 1, "precincts": [[1, 64]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"xy_levels": 32, "precincts": [[1, 1]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"xy_levels": 0, "precincts": [[1, 1], [2, 2]]}}),
    ("htj2k", {"name": "htj2k", "configuration": {"xy_levels": 0, "precincts": [[8, 8]] * 2}}),
    ("zfp", {"name": "zfp", "configuration": {"mode": "fixed_precision", "precision": -1}}),
    # The nd_lift version gate, and lifting kinds without levels.
    ("nd_lift", {"name": "nd_lift", "configuration": {"version": "0.2", "transforms": []}}),
    ("nd_lift", {"name": "nd_lift", "configuration": {"transforms": []}}),
    ("nd_lift", {"name": "nd_lift", "configuration": {"version": "0.1", "transforms": [
        {"axis": "z", "dimension": 0, "kind": "lift53", "levels": 0}
    ]}}),
    ("nd_lift", {"name": "nd_lift", "configuration": {"version": "0.1", "transforms": [
        {"axis": "z", "dimension": 0, "kind": "wavelet", "levels": 1}
    ]}}),
    ("nd_lift", {"name": "nd_lift", "configuration": {"version": "0.1", "transforms": [
        {"dimension": 0, "kind": "haar", "levels": 1, "group": -1}
    ]}}),
]


@pytest.mark.parametrize(("name", "codec"), REJECTED, ids=range(len(REJECTED)))
def test_schemas_reject_what_the_codecs_reject(name: str, codec: dict) -> None:
    with pytest.raises(jsonschema.ValidationError):
        jsonschema.validate(codec, schema_for(name))


#: ``(xy_levels, precincts)`` the codecs and the ``htj2k`` schema must both
#: accept; ``None`` omits ``xy_levels``, which then defaults to 5. The schema
#: relates the list to ``xy_levels`` only for a lone pair, the one case the
#: repeat rule makes depend on it; the length bound of ``xy_levels + 1``
#: entries, which would take a branch per level count, is the codecs' alone.
ACCEPTED_PRECINCTS = [
    (32, [[256, 256]]),
    (32, [[128, 128], [256, 256]]),
    (32, [[64, 128]]),
    (32, [[1, 1], [2, 2], [4, 8], [32768, 32768]]),
    (32, [[2, 2]] * 33),
    (0, [[1, 1]]),
    (0, [[1, 64]]),
    (0, [[256, 256]]),
    (None, [[1, 1], [2, 2]]),
    (None, [[2, 2]]),
    (5, [[1, 1], [2, 2]]),
]


@pytest.mark.parametrize(
    ("xy_levels", "precincts"), ACCEPTED_PRECINCTS, ids=range(len(ACCEPTED_PRECINCTS))
)
def test_the_htj2k_schema_accepts_valid_precincts(xy_levels: int | None, precincts: list) -> None:
    check_precincts(precincts, 5 if xy_levels is None else xy_levels)
    configuration = {"precincts": precincts}
    if xy_levels is not None:
        configuration["xy_levels"] = xy_levels
    jsonschema.validate({"name": "htj2k", "configuration": configuration}, schema_for("htj2k"))


#: The ``htj2k`` configurations above that the schema rejects for their ``precincts``.
REJECTED_PRECINCTS = [
    codec["configuration"]
    for name, codec in REJECTED
    if name == "htj2k" and "precincts" in codec["configuration"]
]


@pytest.mark.parametrize(
    "configuration", REJECTED_PRECINCTS, ids=range(len(REJECTED_PRECINCTS))
)
def test_the_codecs_refuse_the_rejected_precincts(configuration: dict) -> None:
    """The schema's precinct refusals are the codecs' too, the lone-pair rule above all."""
    with pytest.raises(ValueError):
        check_precincts(configuration["precincts"], configuration.get("xy_levels", 5))


def test_every_staged_codec_has_a_readme() -> None:
    for name in OURS:
        readme = SPEC / name / "README.md"
        assert readme.is_file(), f"{name} has no staged README"
        text = readme.read_text()
        assert f"MUST be `{name}`" in text, "the README must pin the codec name"
