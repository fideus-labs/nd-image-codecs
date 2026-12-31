# AGENTS.md — nd-image-codecs

## Overview

nd-image-codecs is a Rust monorepo providing a **family of composable Zarr v3
codecs** for ND scientific images (OME-Zarr / OME-NGFF microscopy and
volumetric data). Rather than a monolithic format, it exposes a builder that
assembles a *series* (pipeline) of Zarr v3 codecs from an array's axis
metadata. Three families are provided:

- **nd-delta** — `transpose → numcodecs.delta → bitshuffle → zstd/lz4` (existing codecs only; fast lossless).
- **nd-lift-ht** — `transpose → nd_lift → htj2k` (cross-axis lifting + HTJ2K coefficient planes).
- **nd-zfp** — `transpose → reshape → zfp` (ZFP blocks + brick index; `zfp` and `reshape` are the zarr-extensions registered names, `nd_zfp` a deprecated read alias).

Cross-axis correlation (z, time, channel) is captured by an **explicit**
array-to-array codec, `nd_lift`, and never by JPEG 2000 Part 2 (MCT) syntax —
this is a deliberate IP choice. The `htj2k` codec emits only conforming JPEG
2000 **Part 1 / Part 15** codestreams. All three families encode and decode as
of 0.1.0; read the architecture page for the component you are touching before
implementing anything.

## API stability (v0.x)

The project is in its v0.x release cycle, so breaking changes to the public
API (the Rust crates, the Python and TypeScript bindings and the `ndic` CLI)
are expected between releases. The API's final shape matters more than keeping
today's callers working. Keep compatibility only where it is free: where the
change, designed from scratch today, would leave old calls working anyway, as
when a new parameter has a default that is the right one regardless. Anything
that exists only to keep an old shape alive (a deprecated alias, a shim
function, a re-export of an old path, a compatibility flag, old and new code
paths side by side) is not free however short it is, and is added only when
the task asks for it. Make the change the design calls for, update every
caller in the tree (including the Python and TypeScript mirrors of
`codec_series`), and mark the break in the commit with a `!` and a
`BREAKING CHANGE:` footer
([./docs/development/commits.md](./docs/development/commits.md)) so it reaches
the changelog.

## Crates

| Crate | Read |
| --- | --- |
| Core types (errors, dtypes, params, views) | [./crates/ndic-core/](./crates/ndic-core/) |
| `nd_lift` cross-axis lifting transform | [./crates/ndic-lift/](./crates/ndic-lift/) |
| HT (FBCOT) block coder | [./crates/ndic-htj2k/](./crates/ndic-htj2k/) |
| Codestream syntax + indexing (Part 1/15) | [./crates/ndic-codestream/](./crates/ndic-codestream/) |
| `zfp` ZFP codec (1D–4D, over `zfp-rs`) | [./crates/ndic-zfp/](./crates/ndic-zfp/) |
| Zarr v3 codecs + `codec_series` builder (Rust + WASM core) | [./crates/ndic-zarr/](./crates/ndic-zarr/) |
| `ndic` CLI | [./crates/ndic-cli/](./crates/ndic-cli/) |
| Python binding (PyO3/maturin) | [./bindings/python/nd-image-codecs/](./bindings/python/nd-image-codecs/) |
| TypeScript binding (WASM) | [./bindings/typescript/](./bindings/typescript/) |
| Benchmark layer | [./bench/](./bench/) |

## Context to load on demand

| Task | Read |
| --- | --- |
| Understand the overall design | [./docs/architecture/index.md](./docs/architecture/index.md), [./docs/architecture/overview.md](./docs/architecture/overview.md) |
| Work on the codec-series builder | [./docs/architecture/codec-series.md](./docs/architecture/codec-series.md) |
| Work on the `nd_lift` transform | [./docs/architecture/nd-transform.md](./docs/architecture/nd-transform.md) |
| Work on the HT block coder | [./docs/architecture/ht-block-coder.md](./docs/architecture/ht-block-coder.md) |
| Work on the in-plane 2D wavelet | [./docs/architecture/wavelet-transform.md](./docs/architecture/wavelet-transform.md) |
| Work on the ZFP codec | [./docs/architecture/zfp.md](./docs/architecture/zfp.md) |
| Work on markers / codestream IO | [./docs/architecture/codestream.md](./docs/architecture/codestream.md) |
| Thumbnails / HTTP Range access | [./docs/architecture/range-access.md](./docs/architecture/range-access.md) |
| Zarr codecs (Rust/Python/TS) | [./docs/architecture/zarr-codec.md](./docs/architecture/zarr-codec.md) |
| Run or add benchmarks | [./docs/development/benchmarking.md](./docs/development/benchmarking.md), [./bench/README.md](./bench/README.md) |
| Run a fidfab workflow, build its sandbox image, update fidfab | [./docs/development/fidfab.md](./docs/development/fidfab.md), [./fidfab/AGENTS.md](./fidfab/AGENTS.md) |
| Everyday commands | [./docs/development/commands.md](./docs/development/commands.md) |
| Publish a release (crates.io, PyPI, npm) | [./docs/development/publishing.md](./docs/development/publishing.md), [./.github/workflows/release.yml](./.github/workflows/release.yml) |
| Set up or debug registry authentication | [./docs/development/trusted-publishing.md](./docs/development/trusted-publishing.md) |
| Rust style rules | [./docs/development/style/rust.md](./docs/development/style/rust.md) |
| Commit message format | [./docs/development/commits.md](./docs/development/commits.md) |
| Test data & conformance corpus | [./docs/development/test-data.md](./docs/development/test-data.md) |
| Build or preview the documentation site | [./docs/development/commands.md](./docs/development/commands.md) |
| Deploy the documentation site (Read the Docs) | [./docs/development/read-the-docs.md](./docs/development/read-the-docs.md), [./.readthedocs.yaml](./.readthedocs.yaml) |
| Why the documentation toolchain is what it is | [./docs/development/decisions/adr-001-documentation-toolchain.md](./docs/development/decisions/adr-001-documentation-toolchain.md) |

## Conventions

- Conventional Commits with crate scopes: `feat(lift): …`, `fix(codestream): …`,
  `docs: …` — see [./docs/development/commits.md](./docs/development/commits.md).
- Clippy `all` + `pedantic` at warn, workspace-inherited; keep `cargo clippy
  --workspace --all-targets` clean before committing (CI runs `-D warnings`).
- `unsafe_code` and `unsafe_op_in_unsafe_fn` are **`deny`** at the workspace
  level. The only exceptions are the two `#[cfg]`-selected `core::arch` kernel
  modules in `crates/ndic-htj2k/src/dwt/simd.rs`, each with its own
  module-scoped `#[allow(unsafe_code)]` and a written justification. A new
  `unsafe` block needs the same: narrow scope, stated reason, and a note in
  [./docs/development/rust-198/unsafe-audit.md](./docs/development/rust-198/unsafe-audit.md),
  which accounts for every `unsafe` in the tree. Never widen the workspace
  default to make a block compile.
- Every fallible public API returns `ndic_core::Result<T>`; do not add new
  error enums — extend `ndic_core::Error` message context instead. (The
  `codec_series` builder is the one exception: it has its own `SeriesError`
  because it is pure metadata with no codec dependency.)
- In-memory volume layout is row-major `[z, y, x]`, `x` fastest.
- **The `codec_series` builder is implemented three times** — Rust
  (`ndic-zarr`), pure Python (`nd_image_codecs`), and pure TypeScript. Any
  change to one must be mirrored in the others; CI asserts byte-identical
  output across all three.
- No JPEG 2000 Part 2 (MCT) markers may be emitted or parsed. Cross-axis
  decorrelation is exclusively the `nd_lift` codec.
- New performance-sensitive code must register a benchmark
  (`inventory::submit! { BenchEntry::new(...) }`) in the same PR.
- A timing is compared only with one taken on the same machine in the same
  session: `scripts/bench-ab.sh` benchmarks the merge base with `main` and the
  checkout in turn and compares them. CI's `Bench` job and the benchmark stage
  of the Fabro workflows both run it. Never quote a speed-up or a regression
  against `bench/baselines/` or against numbers from another run or machine.
- `fidfab/` is a git subtree of
  [fidfab](https://github.com/fideus-labs/fidfab) and `.fabro/workflows/` is
  generated from it by `scripts/fabro/sync.sh`. Edit neither by hand: a change
  to fidfab goes upstream and comes back with `git subtree pull`; this
  repository's own additions live in `scripts/fabro/` (the benchmark stage, its
  prompt, the figures `.fidfab-evidence.toml` declares, and `workflows.patch`). CI's `fabro-workflows` job fails when
  `.fabro/` is not what the sync generates.
- `fabro validate`, `fabro graph` and `fabro preflight` are not read-only: on a
  branch whose head `origin` does not have, each pushes that branch to `origin`
  without saying so (Fabro 0.423). Do not run them on work that is not meant
  to be on GitHub yet; `git switch --detach` first, which they leave alone.
- A Fabro run cannot push a commit that changes a file under
  `.github/workflows/`: its token lacks the permission, and Fabro pushes after
  every stage. Inside a run, leave those files alone and hand the change over
  as a patch in the plan directory for a person to apply.
- Any new page added under `docs/` must also be added to the `toc` in
  `docs/myst.yml`, or it will not appear on the documentation site — the toc is
  explicit, not filesystem-discovered. `scripts/ci/check-docs-toc.py` enforces
  this in both directions (it runs first in the `docs` CI job); the strict MyST
  build does not, so without it a forgotten toc entry ships silently.
- `docs/plans/` and `docs/roadmap/` are the exception to every rule here about
  pages under `docs/`: they hold the planning records of fidfab workflow runs
  (`task_plan.md`, `findings.md`, `progress.md`; a roadmap's work items), which
  are committed with the work but are not pages of the site. No toc entry, no
  frontmatter, no page conventions; `check-docs-toc.py` and
  `check-docs-links.py` skip both directories.
- Links from `docs/` into source code, benchmarks, or scripts must be absolute
  `https://github.com/fideus-labs/nd-image-codecs/blob/main/…` (or
  `/tree/main/…` for a directory) URLs. The MyST project root is `docs/`, so a
  relative path that escapes it (`../../crates/…`) 404s on the rendered site;
  absolute URLs render identically on GitHub, so there is no cost. Links
  *between* pages inside `docs/` stay relative and carry **explicit link text**
  — `[Overview](./overview.md)`, never `[](./overview.md)`. MyST auto-fills an
  empty label from the target's title, but GitHub emits a literal empty anchor,
  so the link vanishes for anyone reading the file in the repository; the
  auto-filled title is also usually too long to read well mid-sentence.
- Every page under `docs/` carries YAML frontmatter with a `title` and a
  one-sentence `description` (plus `short_title` when the title is too long for
  a sidebar entry), then one `#` heading repeating that title, then `##`
  sections below it. Keep the `#`: frontmatter is not a heading, so for anyone
  reading the file on GitHub or in a plain markdown viewer it is the page's only
  title. mystmd consumes that leading `#` and titles the page from the
  frontmatter instead, so the rendered page still carries exactly one `<h1>` —
  the repetition exists in the source and never in the output, and removing the
  heading to "deduplicate" it only costs the in-repo reader. Frontmatter titles
  are plain text: mystmd renders them as a literal string, so backticks would
  show up verbatim in the sidebar, while the `#` heading is ordinary markdown
  and may use them.
- Fenced code blocks under `docs/` must carry a language the site's highlighter
  (highlight.js, via `book-theme`) actually knows, matched by exact name — it
  does not resolve aliases. Use `bash` for shell commands (**not** `sh`, `zsh`,
  or `console`, all of which silently fall back to unhighlighted `text`),
  `shell` for a `$`-prompt transcript, `rust` (not `rust,ignore`), `python`,
  `typescript`, `json`, `toml`, `yaml` — and `text` deliberately, for ASCII
  diagrams and literal strings that are not code.
- Run `cd docs && npm run check` (strict build, fails on any warning) before
  pushing documentation changes. The `docs` job in CI runs that same script on
  every pull request, so a broken link or an unresolved cross-reference will
  block the merge; the rendered site is downloadable from the run as the
  `docs-site` artifact. External links are checked by a separate monthly
  workflow that is deliberately not a PR gate.

## Key dependencies

| Dependency | Version | Notes |
| --- | --- | --- |
| `thiserror` | 2 | Error derive for `ndic_core::Error` and `SeriesError` |
| `serde` / `serde_json` | 1 | Codec-series JSON metadata |
| `zarrs` | 0.23 | Zarr v3 codec traits + plugin registry (feature-gated) |
| `inventory` | 0.3 | Link-time registration: zarrs codec + bench entries |
| `zfp-rs` | 1.0 | Pure-Rust ZFP core, bit-identical to the C reference on little-endian targets bar the C bugs it fixes (the `zfp` codec) |
| `pyo3` / `numpy` | 0.24 | Python binding, `abi3-py311` |
| `wasm-bindgen` | 0.2 | TypeScript/WASM binding |
| `clap` | 4 | `ndic` and `ndic-bench` CLIs |
| `criterion` | 0.5 | Micro-benchmarks (the bench layer wraps its own timing) |
| `proptest` | 1 | Round-trip property tests (encode∘decode = identity) |
