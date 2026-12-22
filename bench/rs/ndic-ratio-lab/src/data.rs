//! Discovery and loading of a CZ CryoET Data Portal style dataset tree
//! (OME-Zarr v2 arrays under `<run>/Reconstructions/…/Tomograms/<id>/`,
//! `<run>/TiltSeries/<id>/`, `<run>/Reconstructions/…/Annotations/<id>/`),
//! or of a generic tree whose run directories hold `<image>.zarr` directly.
//! The dataset root is always a command-line argument.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context, Result};
use zarrs::array::Array;
use zarrs::filesystem::FilesystemStore;

/// One multiscale OME-Zarr image of a run.
#[derive(Debug, Clone)]
pub struct Image {
    /// Run directory name.
    pub run: String,
    /// Report label, e.g. `tomo101@VoxelSpacing10.403`, `tilt100`,
    /// `mask:membrane-1.0@VoxelSpacing10.403`.
    pub label: String,
    /// The `.zarr` directory.
    pub path: PathBuf,
}

fn subdirs(p: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(p)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    v.sort();
    v
}

fn name(p: &Path) -> String {
    p.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

fn zarr_children(p: &Path) -> Vec<PathBuf> {
    subdirs(p).into_iter().filter(|c| name(c).ends_with(".zarr")).collect()
}

/// Run directories under the dataset root (those with a `TiltSeries` or
/// `Reconstructions` folder, or with `.zarr` images directly), sorted.
#[must_use]
pub fn runs(root: &Path) -> Vec<String> {
    subdirs(root)
        .into_iter()
        .filter(|p| p.join("Reconstructions").is_dir() || p.join("TiltSeries").is_dir() || !zarr_children(p).is_empty())
        .map(|p| name(&p))
        .collect()
}

/// Every image of one run.
#[must_use]
pub fn images(root: &Path, run: &str) -> Vec<Image> {
    let rd = root.join(run);
    let mut out = Vec::new();
    // Generic layout: `<run>/<image>.zarr`.
    for z in zarr_children(&rd) {
        out.push(Image {
            run: run.into(),
            label: name(&z).trim_end_matches(".zarr").to_string(),
            path: z,
        });
    }
    for vs in subdirs(&rd.join("Reconstructions")) {
        for id in subdirs(&vs.join("Tomograms")) {
            for z in subdirs(&id).into_iter().filter(|p| name(p).ends_with(".zarr")) {
                out.push(Image {
                    run: run.into(),
                    label: format!("tomo{}@{}", name(&id), name(&vs)),
                    path: z,
                });
            }
        }
        for id in subdirs(&vs.join("Annotations")) {
            for z in subdirs(&id).into_iter().filter(|p| name(p).ends_with(".zarr")) {
                let stem = name(&z).trim_end_matches(".zarr").to_string();
                out.push(Image {
                    run: run.into(),
                    label: format!("mask:{stem}@{}", name(&vs)),
                    path: z,
                });
            }
        }
    }
    for id in subdirs(&rd.join("TiltSeries")) {
        for z in subdirs(&id).into_iter().filter(|p| name(p).ends_with(".zarr")) {
            out.push(Image {
                run: run.into(),
                label: format!("tilt{}", name(&id)),
                path: z,
            });
        }
    }
    out
}

/// The multiscale levels (`0`, `1`, …) present in an image.
#[must_use]
pub fn levels(image: &Image) -> Vec<String> {
    let mut v: Vec<String> = subdirs(&image.path)
        .into_iter()
        .filter(|p| p.join(".zarray").is_file())
        .map(|p| name(&p))
        .collect();
    v.sort();
    v
}

/// `.zarray` essentials.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct ZArray {
    /// Array shape.
    pub shape: Vec<u64>,
    /// Chunk shape.
    pub chunks: Vec<u64>,
    /// NumPy dtype descr.
    pub dtype: String,
    /// Chunk key separator.
    #[serde(default)]
    pub dimension_separator: Option<String>,
}

impl ZArray {
    /// Reads `<level>/.zarray`.
    ///
    /// # Errors
    /// On I/O or parse failure.
    pub fn read(level_dir: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(level_dir.join(".zarray"))
            .with_context(|| format!("reading {}", level_dir.display()))?;
        Ok(serde_json::from_str(&text)?)
    }

    /// Bytes per element.
    #[must_use]
    pub fn itemsize(&self) -> u64 {
        self.dtype
            .trim_start_matches(['<', '>', '|'])
            .get(1..)
            .and_then(|s| s.parse().ok())
            .unwrap_or(1)
    }

    /// The chunk grid extent.
    #[must_use]
    pub fn grid(&self) -> Vec<u64> {
        self.shape
            .iter()
            .zip(&self.chunks)
            .map(|(&s, &c)| s.div_ceil(c))
            .collect()
    }

    /// Every chunk index in raster order.
    #[must_use]
    pub fn chunk_indices(&self) -> Vec<Vec<u64>> {
        let grid = self.grid();
        let mut out = vec![vec![]];
        for &g in &grid {
            out = out
                .into_iter()
                .flat_map(|prefix| {
                    (0..g).map(move |i| {
                        let mut p = prefix.clone();
                        p.push(i);
                        p
                    })
                })
                .collect();
        }
        out
    }

    /// The stored file of a chunk.
    #[must_use]
    pub fn chunk_path(&self, level_dir: &Path, idx: &[u64]) -> PathBuf {
        let sep = self.dimension_separator.as_deref().unwrap_or(".");
        let key: Vec<String> = idx.iter().map(u64::to_string).collect();
        level_dir.join(key.join(sep))
    }
}

/// Up to `k` chunk indices spread evenly over the raster order, the whole
/// pattern shifted by `seed` (modulo the stride) so different runs sample
/// different positions.
#[must_use]
pub fn spread(all: &[Vec<u64>], k: usize, seed: u64) -> Vec<Vec<u64>> {
    if all.len() <= k {
        return all.to_vec();
    }
    let stride = all.len() / k;
    let shift = (seed % stride as u64) as usize;
    (0..k).map(|j| all[j * all.len() / k + shift].clone()).collect()
}

/// A stable 64-bit FNV-1a hash, for [`spread`] seeds.
#[must_use]
pub fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3))
}

/// A chunk loaded for the experiments, cropped to the array bounds.
pub struct Chunk {
    /// Index in the chunk grid.
    pub index: Vec<u64>,
    /// Cropped extent, padded to 3D (`[1, y, x]` for 2D data).
    pub shape: [u64; 3],
    /// Little-endian element bytes, C order.
    pub bytes: Vec<u8>,
    /// What the store holds for this chunk today (blosc, full padded chunk).
    pub stored_bytes: u64,
}

/// Opens level `level` of an image as a `zarrs` array.
///
/// # Errors
/// On I/O or metadata failure.
pub fn open(image: &Image, level: &str) -> Result<Array<FilesystemStore>> {
    let store = Arc::new(FilesystemStore::new(&image.path)?);
    Array::open(store, &format!("/{level}"))
        .with_context(|| format!("opening {}/{level}", image.path.display()))
}

/// Loads one chunk, cropped to the array bounds.
///
/// # Errors
/// On I/O or decode failure.
pub fn load_chunk(array: &Array<FilesystemStore>, idx: &[u64]) -> Result<Chunk> {
    let subset = array
        .chunk_subset_bounded(idx)
        .context("chunk subset")?;
    let shape = subset.shape();
    let bytes: Vec<u8> = array
        .retrieve_array_subset::<zarrs::array::ArrayBytes>(&subset)
        .context("reading chunk")?
        .into_fixed()
        .context("fixed bytes")?
        .into_owned();
    let stored_bytes = array
        .retrieve_encoded_chunk(idx)?
        .map_or(0, |b| b.len() as u64);
    let s3 = match shape.len() {
        3 => [shape[0], shape[1], shape[2]],
        2 => [1, shape[0], shape[1]],
        n => anyhow::bail!("unsupported dimensionality {n}"),
    };
    Ok(Chunk {
        index: idx.to_vec(),
        shape: s3,
        bytes,
        stored_bytes,
    })
}
