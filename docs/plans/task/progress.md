# Progress Log

Work on [issue #38](https://github.com/fideus-labs/nd-image-codecs/issues/38), configurable
precinct sizes in the `htj2k` encoder. The plan is [task_plan.md](./task_plan.md) and the
research behind it is [findings.md](./findings.md).

## Session: 2026-12-15 (planning)

### Current Status

- **Phase:** 1 - Discovery and planning (complete)
- **Next:** Phase 2 - Writer and reader
- **Started:** 2026-12-15

### Phase list

Revised at the plan gate: the builder option is the new Phase 5, and the later phases moved
down by one.

| Phase | Name | State |
| --- | --- | --- |
| 1 | Discovery and planning | complete |
| 2 | Writer and reader (`ndic-core`, `ndic-codestream`) | pending |
| 3 | Codec configuration and specification (`ndic-zarr`, `spec/`) | pending |
| 4 | Bindings and the shared fixture (Python, TypeScript) | pending |
| 5 | The `codec_series` builder option (Rust, Python, TypeScript, `ndic series`) | pending |
| 6 | Plane CLI and benchmarks (`ndic-cli`, `bench/`) | pending |
| 7 | Documentation | pending |
| 8 | Verification and handoff | pending |

### Actions Taken

- Read issue #38 (no comments) and the architecture pages for the codestream, range access
  and the Zarr codecs, plus `spec/codecs/htj2k/`.
- Mapped the writer, reader and geometry in `ndic-codestream`, `EncodeParams` in
  `ndic-core`, `Htj2kConfig` and the zarrs codec in `ndic-zarr`, the Python extension and
  codec classes, the TypeScript codec class, the CLI, the benchmark workloads, and the tests
  of each.
- Traced the reader's refusal of PCRL/CPRL with explicit precincts to commit `c6a8bb6` and
  the packet ordering that superseded its reason to commit `b028283`.
- Checked OpenJPH's `-precincts` and OpenJPEG's `-c` conventions against their sources.
- Checked the sandbox: `cmake`, `ninja`, `g++`, `maturin`, `wasm-pack`, `node` and a Python
  with `imagecodecs`, `zarr` and `jsonschema` are present. OpenJPH and the conformance
  corpus are not fetched yet.
- Wrote `findings.md` and `task_plan.md`.

### Files Created or Modified

- `docs/plans/task/task_plan.md`
- `docs/plans/task/findings.md`
- `docs/plans/task/progress.md`

No source file was changed in this stage.

### Test Results

No code test was run in this stage, only the two checks of the planning files below. Later
stages record each command of acceptance criterion A18, the OpenJPH and corpus runs of A8,
and the benchmark comparison of A17 here. (The criteria were renumbered by the plan-gate
revision below.)

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `check-complete.sh --validate docs/plans/task/task_plan.md` | the plan's phase structure is trackable | `Plan format valid (7 phases).`, exit 0 | pass |
| `python3 scripts/ci/check-docs-toc.py` | the new plan directory is not taken for site pages | `OK — 38 pages, each listed once in the toc.`, exit 0 | pass |

### Errors

| Error | Resolution |
| --- | --- |
| `gh issue view 38 --comments` printed nothing | `gh issue view 38 --json ...` returned the issue |

## Session: 2026-12-15 (plan-gate revision)

### Feedback

The reviewer read the plan and rejected one item of its "Out of scope" list: a `precincts`
option on the `codec_series` builder. Leaving it out "would make the API very awkward", and
the option "should be a first-class citizen". The plan was amended to adopt that in full.

### Actions Taken

- Read the three builders (`series.rs`, the Python `__init__.py`, the TypeScript
  `index.ts`), `ndic series`, `ndic zarr write`'s spec parser, the fixture generator, the
  three matrix tests, `check-series-equality.py`, `check-cross-validation.py` and its two
  I/O scripts, and the builder's architecture and usage pages.
- Found that the builder lowers `xy_levels` for small chunk planes, so a per-resolution list
  can be too long for the plane it is built for. The plan refuses that case and puts the
  alternatives to the reviewer as open question 3.
- Found six places that map builder options by name, each of which must learn `precincts`.
- Measured whether a noise plane from the cross-validation generator codes as a codestream:
  1,939 bytes against 2,048 raw for 32 x 32, 7,003 against 8,192 for 64 x 64. The new
  cross-validation case uses 64 x 64 chunks for that reason.
- Amended `task_plan.md`: the builder option in the goal and the interface, criteria A11 to
  A14, a new Phase 5, `precinct_exponents` moved to `ndic-core`, one validation helper per
  language in Python and TypeScript, and the risks, decisions and open questions that
  follow. The criteria after A10 were renumbered.
- Amended `findings.md`: the plan-gate requirement, a section on the builder and what pins
  it, and the decisions that changed.

### Files Created or Modified

- `docs/plans/task/task_plan.md`
- `docs/plans/task/findings.md`
- `docs/plans/task/progress.md`

No source file was changed in this stage.

### Test Results

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `check-complete.sh --validate docs/plans/task/task_plan.md` | the revised plan's phase structure is trackable | `Plan format valid (8 phases).`, exit 0 | pass |
| `python3 scripts/ci/check-docs-toc.py` | the plan directory is still not taken for site pages | `OK — 38 pages, each listed once in the toc.`, exit 0 | pass |

## 5-Question Reboot Check

| Question | Answer |
| --- | --- |
| Where am I? | Phase 1 is complete. Phase 2 has not started |
| Where am I going? | Phases 2 to 8 in task_plan.md |
| What's the goal? | An optional `precincts` member on the `htj2k` codec, written to `COD`, in all three ecosystems, set through a first-class `codec_series` builder option, with unchanged output when it is absent |
| What have I learned? | See findings.md |
| What have I done? | Research, the plan, and its plan-gate revision. No implementation |
