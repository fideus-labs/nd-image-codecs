"""The rules for a ``precincts`` list, stated once for Python.

:class:`nd_image_codecs.zarr_codec.Htj2kCodec`, :class:`nd_image_codecs.Htj2k`
and :func:`nd_image_codecs.codec_series` all call :func:`check_precincts`, so
the codec and the builder cannot disagree about what a valid list is. The
rules, and the wording of each refusal, are those of the Rust
``ndic_core::precinct_exponents``, which is what the native encoder applies
again at encode time; ``spec/codecs/htj2k/README.md`` is their specification.

This module imports neither ``zarr`` nor the native extension: the builder is
pure metadata and must stay importable without either.
"""

from __future__ import annotations

from numbers import Integral
from typing import Any

#: The largest precinct side, in samples: ``PPx`` and ``PPy`` are four-bit exponents.
MAX_PRECINCT_SIDE = 1 << 15

#: The most decomposition levels a ``COD`` can declare (T.800 ``SPcod``).
MAX_XY_LEVELS = 32


def _is_int(value: Any) -> bool:
    # `Integral` takes NumPy integers as well as `int`. `bool` is an `int` in Python, and
    # `True` is not a precinct side.
    return isinstance(value, Integral) and not isinstance(value, bool)


def plain_levels(xy_levels: Any) -> Any:
    """Return ``xy_levels`` as a Python ``int`` when it is an integer of any kind, else as given.

    The value goes into codec metadata, which is JSON, and ``json.dumps`` refuses a NumPy
    integer. A value that is not an integer is not truncated: it is left for the checks to
    refuse.
    """
    return int(xy_levels) if _is_int(xy_levels) else xy_levels


def check_precincts(
    precincts: Any,
    xy_levels: int,
    *,
    lowered: tuple[int, int, int] | None = None,
) -> list[list[int]]:
    """Check a ``precincts`` list against ``xy_levels`` and return it as lists.

    ``precincts`` is a non-empty list (or tuple) of ``[width, height]`` pairs
    in samples, one per resolution, coarsest first; a list shorter than
    ``xy_levels + 1`` repeats its last entry for every finer resolution. The
    result holds the same pairs, unchanged and not expanded, as two-element
    lists, which is the form the codec metadata carries.

    ``lowered`` is ``(requested_xy_levels, height, width)`` when a builder
    lowered ``xy_levels`` for a small chunk plane. It only changes the message
    for a list that is too long, so that it says why fewer entries apply.

    Raises
    ------
    ValueError
        For an ``xy_levels`` that is not an integer from 0 to 32, which is
        checked first, so the per-resolution checks run at most 33 times; and
        for a value that is not a list of pairs of integers, an empty list,
        more than ``xy_levels + 1`` entries, a side that is not a power of two
        from 1 to 32768, or a side of 1 that applies above resolution 0,
        directly or through the repeat rule.
    """
    # A plain configuration object does not check its own levels, and the loop below runs once
    # per resolution: neither a fraction nor a huge count may reach it.
    if not (_is_int(xy_levels) and 0 <= xy_levels <= MAX_XY_LEVELS):
        raise ValueError(f"xy_levels must be an integer in 0..={MAX_XY_LEVELS}, got {xy_levels!r}")
    if not isinstance(precincts, (list, tuple)):
        raise ValueError(f"precincts must be a list of [width, height] pairs, got {precincts!r}")
    if not precincts:
        raise ValueError("precincts must not be empty; leave it unset for maximal precincts")
    # The length before the entries: at most 33 fit, so a longer list is refused without
    # visiting, or copying, any of them. `int` first: under NumPy 1.x, a `np.uint64` plus a
    # Python `int` is a float, which `range` refuses.
    resolutions = int(xy_levels) + 1
    if len(precincts) > resolutions:
        if lowered is not None:
            requested, height, width = lowered
            raise ValueError(
                f"precincts has {len(precincts)} entries, but the builder lowers xy_levels from "
                f"{requested} to {xy_levels} for the {height} x {width} (y, x) chunk plane, and "
                f"a list for xy_levels = {xy_levels} has at most {resolutions}; shorten it, or "
                "give a single entry to use one size at every resolution"
            )
        raise ValueError(
            f"precincts has {len(precincts)} entries, but xy_levels = {xy_levels} gives "
            f"{resolutions} resolution{'' if resolutions == 1 else 's'}; give at most one "
            "[width, height] per resolution, coarsest first"
        )
    pairs: list[list[int]] = []
    for i, entry in enumerate(precincts):
        if (
            not isinstance(entry, (list, tuple))
            or len(entry) != 2
            or not all(_is_int(side) for side in entry)
        ):
            raise ValueError(
                f"precincts[{i}] = {entry!r}: each entry must be a [width, height] pair of integers"
            )
        pairs.append([int(entry[0]), int(entry[1])])

    for r in range(resolutions):
        i = min(r, len(pairs) - 1)
        width, height = pairs[i]
        for side in (width, height):
            # A power of two has one bit set.
            if not (1 <= side <= MAX_PRECINCT_SIDE and side & (side - 1) == 0):
                raise ValueError(
                    f"precincts[{i}] = [{width}, {height}]: each side must be a power of two "
                    f"from 1 to {MAX_PRECINCT_SIDE}"
                )
        if r > 0 and 1 in (width, height):
            repeated = "" if i == r else " (the last entry repeats for every finer resolution)"
            raise ValueError(
                f"precincts[{i}] = [{width}, {height}] applies to resolution {r}{repeated}: a "
                "side of 1 is allowed only at resolution 0"
            )
    return pairs
