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

| Phase | Name | State |
| --- | --- | --- |
| 1 | Discovery and planning | complete |
| 2 | Writer and reader (`ndic-core`, `ndic-codestream`) | pending |
| 3 | Codec configuration and specification (`ndic-zarr`, `spec/`) | pending |
| 4 | Bindings and the shared fixture (Python, TypeScript) | pending |
| 5 | CLI and benchmarks (`ndic-cli`, `bench/`) | pending |
| 6 | Documentation | pending |
| 7 | Verification and handoff | pending |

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
stages record each command of acceptance criterion A14, the OpenJPH and corpus runs of A8,
and the benchmark comparison of A13 here.

| Test | Expected | Actual | Status |
| --- | --- | --- | --- |
| `check-complete.sh --validate docs/plans/task/task_plan.md` | the plan's phase structure is trackable | `Plan format valid (7 phases).`, exit 0 | pass |
| `python3 scripts/ci/check-docs-toc.py` | the new plan directory is not taken for site pages | `OK — 38 pages, each listed once in the toc.`, exit 0 | pass |

### Errors

| Error | Resolution |
| --- | --- |
| `gh issue view 38 --comments` printed nothing | `gh issue view 38 --json ...` returned the issue |

## 5-Question Reboot Check

| Question | Answer |
| --- | --- |
| Where am I? | Phase 1 is complete. Phase 2 has not started |
| Where am I going? | Phases 2 to 7 in task_plan.md |
| What's the goal? | An optional `precincts` member on the `htj2k` codec, written to `COD`, in all three ecosystems, with unchanged output when it is absent |
| What have I learned? | See findings.md |
| What have I done? | Research and the plan. No implementation |
