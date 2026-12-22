//! A compression-ratio lab for float volumes.
//!
//! Every stage here is a lossless bijection with an exact inverse, so a
//! pipeline's encoded size is only reported after its decode has been checked
//! bit for bit (NaN payloads, ±Inf, −0.0 and denormals included). The stages
//! port the ideas of the `compressed-image` filter campaign — the IEEE order
//! map (`fmap`), first-order and MED prediction, sign folds (`signmag`,
//! `zigzag`), chunk-wide bit planes (`bitshuffle`) and the Hilbert reorder —
//! and extend them with this repository's own idea, decorrelation across the
//! non-spatial axis (`z`), as float-domain predictors (fixed and
//! least-squares fitted), plus an adaptive binary range coder as an
//! alternative to the LZ backends.
//!
//! The volume layout is row-major `[z, y, x]`, `x` fastest, as everywhere in
//! the workspace.
#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    clippy::cast_lossless,
    clippy::many_single_char_names,
    clippy::similar_names,
    clippy::too_many_lines,
    clippy::missing_docs_in_private_items
)]

pub mod bits;
pub mod entropy;
pub mod fused;
pub mod layout;
pub mod pipeline;
pub mod pool;
pub mod predict;
pub mod rangecoder;
pub mod repo;
pub mod data;

/// A chunk's extent, `[z, y, x]`; 2D data is `nz == 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Shape {
    /// Slices.
    pub nz: usize,
    /// Rows per slice.
    pub ny: usize,
    /// Samples per row.
    pub nx: usize,
}

impl Shape {
    /// Creates a shape.
    #[must_use]
    pub fn new(nz: usize, ny: usize, nx: usize) -> Self {
        Self { nz, ny, nx }
    }

    /// Element count.
    #[must_use]
    pub fn len(&self) -> usize {
        self.nz * self.ny * self.nx
    }

    /// Whether the shape holds no element.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Row stride.
    #[must_use]
    pub fn sy(&self) -> usize {
        self.nx
    }

    /// Slice stride.
    #[must_use]
    pub fn sz(&self) -> usize {
        self.ny * self.nx
    }
}
