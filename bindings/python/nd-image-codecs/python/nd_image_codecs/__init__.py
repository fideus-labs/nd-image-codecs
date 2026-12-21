"""nd-image-codecs — a family of composable Zarr v3 codecs for ND scientific images.

nd-image-codecs contributes three codec **families**, each a series (pipeline) of
Zarr v3 codecs assembled by :func:`codec_series` from an array's axis metadata:

- **nd-delta** — ``transpose → numcodecs.delta → bitshuffle → zstd/lz4``; fast
  lossless storage built entirely from existing Zarr codecs.
- **nd-lift-ht** — ``transpose → nd_lift → htj2k``; a cross-axis lifting
  transform feeding HTJ2K coefficient planes for scalable microscopy and
  volume visualization.
- **nd-zfp** — ``transpose → reshape → zfp``; ZFP blocks with a brick index for GPU
  volume rendering, random access, and predictable memory.

:class:`NdLift`'s transform math lives in :mod:`nd_image_codecs._lift` (the
NumPy port of the Rust ``ndic-lift`` crate, pinned bit-identical by the
committed conformance vectors) and :mod:`nd_image_codecs.zarr_codec` registers
it as a ``zarr-python`` v3 array-to-array codec. ``htj2k`` and ``zfp`` are
``zarr_codec.Htj2kCodec`` and ``zarr_codec.NdZfpCodec``, backed by the native
extension module — the same Rust core as the ``zarrs`` codecs, so both
ecosystems produce byte-identical chunks; the :class:`Htj2k` and
:class:`NdZfp` classes here are their plain configuration mirrors.
:func:`codec_series` is fully implemented in pure Python and is cross-checked
against the Rust and TypeScript builders in CI.

No component of nd-image-codecs uses JPEG 2000 Part 2 (MCT) syntax; cross-axis
decorrelation is expressed explicitly as the ``nd_lift`` array-to-array codec.
"""

from __future__ import annotations

from typing import Any, Literal

from ._precincts import check_precincts as _check_precincts
from ._precincts import plain_levels as _plain_levels

__all__ = [
    "Htj2k",
    "NdLift",
    "NdZfp",
    "Zfp",
    "__version__",
    "codec_series",
]

try:
    from ._nd_image_codecs import version as _native_version

    __version__: str = _native_version()
except ImportError:  # pragma: no cover - native module not built yet
    __version__ = "0.4.0"


# --------------------------------------------------------------------------
# Registered codec classes (configuration mirrors; see zarr_codec for the
# zarr-python codecs that run them)
# --------------------------------------------------------------------------
class NdLift:
    """Zarr v3 array-to-array cross-axis lifting codec (``nd_lift``).

    This config class serializes exactly the configurations the Rust codec
    accepts (version ``0.1``: ``delta``/``haar``/``lift53`` transforms with
    ``dimension``, ``levels``, and ``group``). :meth:`encode`/:meth:`decode`
    run the NumPy reference transform; for ``zarr-python`` pipelines use
    :mod:`nd_image_codecs.zarr_codec`, which registers the same math as a
    zarr v3 codec.
    """

    name = "nd_lift"

    def __init__(self, *, transforms: list[dict[str, Any]] | None = None, version: str = "0.1") -> None:
        from . import _lift

        self.transforms = transforms or []
        self.version = version
        _lift.check_version(version)

    def to_dict(self) -> dict[str, Any]:
        """Return the Zarr v3 codec metadata object."""
        return {"name": self.name, "configuration": {"version": self.version, "transforms": self.transforms}}

    @classmethod
    def from_config(cls, config: dict[str, Any]) -> NdLift:
        """Construct from a Zarr v3 ``configuration`` object.

        ``version`` is required here, matching the Rust ``NdLiftConfig``
        (which has no serde default for it) and the TypeScript class: a
        configuration object read back from storage states its own semantics
        rather than inheriting whichever version this build implements. The
        constructor's default is for authoring configurations in code.
        """
        from . import _lift

        if "version" not in config:
            raise ValueError(
                'nd_lift configuration must carry an explicit "version" '
                f"(this build implements {_lift.SUPPORTED_VERSION}); "
                "refusing rather than mis-decoding"
            )
        return cls(transforms=config.get("transforms", []), version=config["version"])

    def encode(self, chunk: Any) -> Any:
        """Forward-transform an ndarray chunk into its widened coefficient plane."""
        from . import _lift

        return _lift.forward(chunk, self.transforms, self.version)

    def decode(self, coeffs: Any, dtype: Any) -> Any:
        """Inverse-transform a coefficient plane back to ``dtype`` samples."""
        from . import _lift

        return _lift.inverse(coeffs, self.transforms, dtype, self.version)


class Htj2k:
    """Zarr v3 array-to-bytes HTJ2K coefficient-plane codec (``htj2k``).

    Independent JPEG 2000 Part 1 / Part 15 codestreams per trailing 2D plane,
    plus a coefficient-plane byte index for range access. This class is the
    plain configuration object; the registered zarr-python codec (backed by
    the native extension) is :class:`nd_image_codecs.zarr_codec.Htj2kCodec`.

    ``precincts`` sets the encoder's precinct sizes: ``[width, height]`` pairs
    in samples, one per resolution, coarsest first, the last one repeated for
    every finer resolution. ``None`` is maximal precincts and leaves the
    member out of the metadata. An invalid list raises :class:`ValueError`,
    and so does an ``xy_levels`` that is not an integer from 0 to 32 when a
    list is given.
    """

    name = "htj2k"

    def __init__(
        self,
        *,
        xy_levels: int = 5,
        reversible: bool = True,
        progression: str = "RPCL",
        index: bool = True,
        precincts: list[list[int]] | None = None,
    ) -> None:
        self.xy_levels = _plain_levels(xy_levels)
        self.reversible = reversible
        self.progression = progression
        self.index = index
        self.precincts: list[list[int]] | None = None
        if precincts is not None:
            try:
                # The value held, not `int(xy_levels)`, which would truncate a fraction:
                # what is checked is what is written.
                self.precincts = _check_precincts(precincts, self.xy_levels)
            except ValueError as err:
                raise ValueError(f"htj2k: {err}") from None

    def to_dict(self) -> dict[str, Any]:
        """Return the Zarr v3 codec metadata object."""
        configuration: dict[str, Any] = {
            "xy_levels": self.xy_levels,
            "reversible": self.reversible,
            "progression": self.progression,
            "index": self.index,
        }
        if self.precincts is not None:
            configuration["precincts"] = [list(pair) for pair in self.precincts]
        return {"name": self.name, "configuration": configuration}

    @classmethod
    def from_config(cls, config: dict[str, Any]) -> Htj2k:
        """Construct from a Zarr v3 ``configuration`` object."""
        # Absent is how "unset" is spelled in metadata. A `null` is not a list.
        if "precincts" in config and config["precincts"] is None:
            raise ValueError("htj2k: precincts must be a list of [width, height] pairs, got None")
        return cls(
            xy_levels=config.get("xy_levels", 5),
            reversible=config.get("reversible", True),
            progression=config.get("progression", "RPCL"),
            index=config.get("index", True),
            precincts=config.get("precincts"),
        )


class NdZfp:
    """Zarr v3 array-to-bytes ZFP codec (the registered ``zfp`` name).

    This config class serializes exactly the configurations the Rust codec
    accepts: ``mode`` (``reversible``/``fixed_rate``/``fixed_accuracy``/
    ``fixed_precision``) with the corresponding parameter
    (``rate``/``tolerance``/``precision``). ``dims`` is the **legacy**
    ``nd_zfp`` field dimensionality: present only in configurations written
    before the registered-name adoption, where it selects the old
    squeeze-and-pad chunk mapping; new configurations never carry it. For
    ``zarr-python`` pipelines use :mod:`nd_image_codecs.zarr_codec`, which
    runs the native core.
    """

    name = "zfp"

    def __init__(
        self,
        *,
        mode: str = "reversible",
        rate: float | None = None,
        tolerance: float | None = None,
        precision: int | None = None,
        dims: int | None = None,
    ) -> None:
        self.mode = mode
        self.rate = rate
        self.tolerance = tolerance
        self.precision = precision
        self.dims = dims

    def to_dict(self) -> dict[str, Any]:
        """Return the Zarr v3 codec metadata object."""
        cfg: dict[str, Any] = {"mode": self.mode}
        if self.rate is not None:
            cfg["rate"] = self.rate
        if self.tolerance is not None:
            cfg["tolerance"] = self.tolerance
        if self.precision is not None:
            cfg["precision"] = self.precision
        if self.dims is not None:
            cfg["dims"] = self.dims
        return {"name": self.name, "configuration": cfg}

    @classmethod
    def from_config(cls, config: dict[str, Any]) -> NdZfp:
        """Construct from a Zarr v3 ``configuration`` object."""
        return cls(
            mode=config.get("mode", "reversible"),
            rate=config.get("rate"),
            tolerance=config.get("tolerance"),
            precision=config.get("precision"),
            dims=config.get("dims"),
        )


#: The registered codec name; ``NdZfp`` predates the adoption of ``zfp``.
Zfp = NdZfp


# --------------------------------------------------------------------------
# codec_series — pure-Python mirror of ndic_zarr::series::codec_series
# --------------------------------------------------------------------------


def _reshape_groups(shape: list[int]) -> list[list[int]]:
    """Contiguous input-dimension groups collapsing singletons for `reshape`.

    One group per non-singleton dimension, each absorbing the singleton
    dimensions before it; trailing singletons merge into the final group,
    and an all-singleton shape becomes one group (a 1-element 1D field).
    Mirrored exactly by the Rust and TypeScript builders.
    """
    groups: list[list[int]] = []
    current: list[int] = []
    for i, extent in enumerate(shape):
        current.append(i)
        if extent > 1:
            groups.append(current)
            current = []
    if current:
        if groups:
            groups[-1].extend(current)
        else:
            groups.append(current)
    return groups
Family = Literal["nd-delta", "nd-lift-ht", "nd-zfp"]

_DTYPES: dict[str, tuple[str, int]] = {
    "uint8": ("|u1", 1),
    "int8": ("|i1", 1),
    "uint16": ("<u2", 2),
    "int16": ("<i2", 2),
    "uint32": ("<u4", 4),
    "int32": ("<i4", 4),
    "uint64": ("<u8", 8),
    "int64": ("<i8", 8),
    "float32": ("<f4", 4),
    "float64": ("<f8", 8),
}


def _xy_level_cap(height: int, width: int) -> int:
    """The most in-plane levels worth coding in a chunk plane, ``floor(log2(area) / 2) - 3``.

    Few enough that the lowest resolution keeps about 64 samples. Deeper levels leave bands so
    small that their fixed costs outweigh their bits.
    """
    bits = max(height * width, 1).bit_length() - 1
    return max(bits // 2 - 3, 0)


def codec_series(
    axes: list[str],
    chunk_shape: list[int],
    dtype: str,
    family: Family = "nd-lift-ht",
    *,
    decorrelate: list[int] | None = None,
    add_decorrelate: list[int] | None = None,
    remove_decorrelate: list[int] | None = None,
    lift: str = "lift53",
    xy_levels: int = 5,
    precincts: list[list[int]] | None = None,
    reversible: bool = True,
    delta_backend: Literal["zstd", "lz4"] = "zstd",
    zfp_rate: float | None = None,
) -> list[dict[str, Any]]:
    """Build a Zarr v3 codec pipeline for one nd-image-codecs family.

    This is a faithful port of the Rust ``ndic_zarr::series::codec_series``
    builder; CI asserts the three implementations agree byte-for-byte.

    Parameters
    ----------
    axes:
        Axis identifier per array dimension, in dimension order, e.g.
        ``["t", "c", "z", "y", "x"]``. ``"x"`` and ``"y"`` are required.
    chunk_shape:
        Chunk size per array dimension (same order as ``axes``).
    dtype:
        Zarr v3 data-type name, e.g. ``"uint16"``.
    family:
        ``"nd-delta"``, ``"nd-lift-ht"``, or ``"nd-zfp"``.
    decorrelate:
        Explicit dimension indices to decorrelate; overrides the defaults
        (``z``, and ``t`` when its chunk size is not 1).
    add_decorrelate, remove_decorrelate:
        Adjust the defaults instead of replacing them.
    xy_levels:
        In-plane resolution levels for the htj2k plane codec, at most. They are
        lowered for a small chunk plane so its lowest resolution keeps about 64
        samples.
    precincts:
        Precinct sizes for the htj2k plane codec, as its ``precincts`` member
        takes them: ``[width, height]`` pairs in samples, one per resolution,
        coarsest first, the last one repeated for every finer resolution.
        ``[[256, 256]]`` is 256 x 256 at every resolution. ``None``, the
        default, is maximal precincts, and the emitted configuration then has
        no ``precincts`` member. Only nd-lift-ht reads it; the other families
        ignore it, as they ignore ``xy_levels``.

        The list is copied into the configuration unchanged (lists or tuples
        in, lists out), after being checked against the ``xy_levels`` the
        builder emits. That is the requested value lowered for a small chunk
        plane, so a list with more entries than the emitted levels allow is
        refused even when the requested ``xy_levels`` would have allowed it.
        A list of one entry never is.

    Raises
    ------
    ValueError
        For inputs no series can be built from, including a ``precincts``
        list the htj2k codec would refuse.
    """
    ndim = len(axes)
    if len(chunk_shape) != ndim:
        raise ValueError(f"{ndim} axes but chunk shape has {len(chunk_shape)} entries")
    idx = {name: i for i, name in enumerate(axes)}
    if len(idx) != ndim:
        raise ValueError("axis names must be unique")
    if "x" not in idx or "y" not in idx:
        raise ValueError("an 'x' and a 'y' axis are required")
    x, y = idx["x"], idx["y"]
    z = idx.get("z")
    t = idx.get("t")
    if dtype not in _DTYPES:
        raise ValueError(f"unsupported dtype {dtype!r}")
    np_dtype, itemsize = _DTYPES[dtype]
    if family == "nd-lift-ht" and "f" in np_dtype and reversible:
        raise ValueError(f"nd-lift-ht reversible coding needs an integer dtype, got {dtype!r}")

    # decorrelation set
    defaults = [d for d in (z, t) if d is not None and chunk_shape[d] > 1]
    if decorrelate is not None:
        decorr = list(decorrelate)
    else:
        decorr = list(defaults)
        for d in add_decorrelate or []:
            if d not in decorr:
                decorr.append(d)
        decorr = [d for d in decorr if d not in (remove_decorrelate or [])]
    for d in decorr:
        if d >= ndim:
            raise ValueError(f"invalid decorrelation dimension {d}")
        if d in (x, y):
            raise ValueError("the primary spatial axes (x, y) are decorrelated by the 2D codec itself")
    decorr = sorted(set(decorr))

    # target order: [ leading..., extra decorrelated..., t?, z?, y, x ]
    t_grouped = t is not None and chunk_shape[t] > 1 and t in decorr
    trailing: list[int] = []
    if t is not None and t_grouped:
        trailing.append(t)
    if z is not None:
        trailing.append(z)
    trailing += [y, x]
    extra = [d for d in decorr if d not in trailing]
    order = [d for d in range(ndim) if d not in trailing and d not in extra]
    order += extra + trailing

    if family == "nd-delta":
        a = next((d for d in (z, t) if d is not None and d in decorr), None)
        if a is not None:
            order = [d for d in order if d != a] + [a]

    codecs: list[dict[str, Any]] = []
    if order != list(range(ndim)):
        codecs.append({"name": "transpose", "configuration": {"order": order}})

    def pos_of(d: int) -> int:
        return order.index(d)

    if family == "nd-delta":
        codecs.append({"name": "numcodecs.delta", "configuration": {"dtype": np_dtype}})
        codecs.append({"name": "bytes", "configuration": {"endian": "little"}})
        codecs.append(
            {
                "name": "blosc",
                "configuration": {
                    "cname": delta_backend,
                    "clevel": 5,
                    "shuffle": "bitshuffle",
                    "typesize": itemsize,
                    "blocksize": 0,
                },
            }
        )
    elif family == "nd-lift-ht":
        transforms = [
            {
                "axis": axes[d],
                "dimension": pos_of(d),
                "kind": lift,
                "levels": 0 if lift == "delta" else 2,
                "group": 0,
            }
            for d in decorr
        ]
        if transforms:
            codecs.append({"name": "nd_lift", "configuration": {"version": "0.1", "transforms": transforms}})
        height, width = chunk_shape[y], chunk_shape[x]
        emitted_levels = min(_plain_levels(xy_levels), _xy_level_cap(height, width))
        configuration: dict[str, Any] = {
            "xy_levels": emitted_levels,
            "reversible": reversible,
            "progression": "RPCL",
            "index": True,
        }
        if precincts is not None:
            # Checked against the levels emitted, not the levels asked for, so the
            # builder never emits a configuration the codec refuses.
            configuration["precincts"] = _check_precincts(
                precincts,
                emitted_levels,
                lowered=(xy_levels, height, width) if emitted_levels < xy_levels else None,
            )
        codecs.append({"name": "htj2k", "configuration": configuration})
    elif family == "nd-zfp":
        nonsingleton = sum(1 for c in chunk_shape if c > 1)
        if nonsingleton > 4:
            raise ValueError(f"nd-zfp needs <=4 non-singleton chunk dimensions, got {nonsingleton}")
        # Collapse singleton dimensions with a `reshape` codec so the chunk
        # reaching `zfp` is a direct 1-4D field, as the registered codec
        # specifies. Groups are contiguous post-transpose dimension indices,
        # one per output dimension; trailing singletons merge into the final
        # group.
        transposed = [chunk_shape[d] for d in order]
        if any(c == 1 for c in transposed):
            codecs.append(
                {"name": "reshape", "configuration": {"shape": _reshape_groups(transposed)}}
            )
        cfg: dict[str, Any] = {"mode": "reversible"}
        if zfp_rate is not None:
            cfg = {"mode": "fixed_rate", "rate": zfp_rate}
        codecs.append({"name": "zfp", "configuration": cfg})
    else:  # pragma: no cover - guarded by typing
        raise ValueError(f"unknown family {family!r}")

    return codecs
