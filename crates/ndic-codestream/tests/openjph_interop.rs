#![allow(clippy::cast_possible_truncation, clippy::cast_possible_wrap)] // test math
#![allow(clippy::cast_sign_loss, clippy::doc_markdown)]

//! End-to-end interoperability with the `OpenJPH` reference tools:
//!
//! - streams we encode must decode bit-exactly under `ojph_expand`;
//! - streams `ojph_compress` encodes must decode bit-exactly here, including
//!   streams whose image does not start at the origin of the reference grid
//!   (`-image_offset`), at full and at every reduced resolution, and whatever
//!   the tile-grid origin of their single tile (`-tile_offset`).
//!
//! Skips (with a note) when the tools are absent; `scripts/ht-differential.sh`
//! documents how the local OpenJPH build is produced. A run that skipped
//! proves nothing: each test prints what it verified, so run with
//! `--nocapture` and read the count.

use std::path::{Path, PathBuf};
use std::process::Command;

use ndic_codestream::{Codestream, encode_image};
use ndic_core::{CoeffPlane, EncodeParams, Error, SampleType};

fn tools_dir() -> PathBuf {
    let mut p = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    p.pop();
    p.pop();
    p.join("target/tools/openjph/build/src/apps")
}

fn tmp_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
}

/// Writes a binary PGM (8-bit, or 16-bit big-endian when `maxval > 255`).
fn write_pgm(path: &Path, w: usize, h: usize, maxval: u32, samples: &[i32]) {
    let mut out = format!("P5\n{w} {h}\n{maxval}\n").into_bytes();
    for &s in samples {
        if maxval > 255 {
            out.extend_from_slice(&u16::try_from(s).unwrap().to_be_bytes());
        } else {
            out.push(u8::try_from(s).unwrap());
        }
    }
    std::fs::write(path, out).unwrap();
}

/// Reads a binary PGM into i32 samples.
fn read_pgm(path: &Path) -> (usize, usize, Vec<i32>) {
    let data = std::fs::read(path).unwrap();
    let text = String::from_utf8_lossy(&data[..data.len().min(64)]).to_string();
    let mut fields = Vec::new();
    let mut pos = 0usize;
    let bytes = data.as_slice();
    // Parse "P5 w h maxval" allowing arbitrary whitespace.
    while fields.len() < 4 && pos < bytes.len() {
        while pos < bytes.len() && bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < bytes.len() && !bytes[pos].is_ascii_whitespace() {
            pos += 1;
        }
        fields.push(String::from_utf8_lossy(&bytes[start..pos]).to_string());
    }
    pos += 1; // single whitespace after maxval
    assert_eq!(fields[0], "P5", "not a raw PGM: {text}");
    let w: usize = fields[1].parse().unwrap();
    let h: usize = fields[2].parse().unwrap();
    let maxval: u32 = fields[3].parse().unwrap();
    let body = &bytes[pos..];
    let samples = if maxval > 255 {
        body.as_chunks::<2>()
            .0
            .iter()
            .map(|&c| i32::from(u16::from_be_bytes(c)))
            .collect()
    } else {
        body.iter().map(|&b| i32::from(b)).collect()
    };
    (w, h, samples)
}

fn synthetic(w: usize, h: usize, seed: u64, maxval: i64) -> Vec<i32> {
    let mut state = seed | 1;
    (0..w * h)
        .map(|i| {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let x = (i % w) as i64;
            let y = (i / w) as i64;
            let base = (x * x / 7 + y * 5 + (x * y) / 11) % (maxval + 1);
            let noise = (state >> 40) as i64 % 64;
            ((base + noise).clamp(0, maxval)) as i32
        })
        .collect()
}

#[test]
fn ojph_expand_decodes_our_streams() {
    let expand = tools_dir().join("ojph_expand/ojph_expand");
    if !expand.exists() {
        eprintln!("skipping: {} not built", expand.display());
        return;
    }
    let tmp = tmp_dir();
    std::fs::create_dir_all(&tmp).unwrap();

    for (w, h, levels, dtype) in [
        (64usize, 64usize, 2u8, SampleType::U8),
        (65, 33, 3, SampleType::U8),
        (256, 100, 5, SampleType::U16),
        (7, 5, 1, SampleType::U8),
        (128, 128, 5, SampleType::U16),
        (1024, 4, 5, SampleType::U8),
        // Past 2^15 samples a resolution splits into several precincts.
        (40_000, 3, 5, SampleType::U8),
        (3, 40_000, 5, SampleType::U8),
    ] {
        let maxval = (1i64 << dtype.bit_depth()) - 1;
        let samples = synthetic(w, h, 42 + w as u64, maxval);
        let plane = CoeffPlane::new(&samples, w, h).unwrap();
        let params = EncodeParams {
            xy_levels: levels,
            ..EncodeParams::default()
        };
        let stream = encode_image(&[plane], dtype, &params).expect("encode");

        let j2c = tmp.join(format!("ours_{w}x{h}_{levels}.j2c"));
        let pgm = tmp.join(format!("ours_{w}x{h}_{levels}.pgm"));
        std::fs::write(&j2c, &stream).unwrap();
        let out = Command::new(&expand)
            .args(["-i", j2c.to_str().unwrap(), "-o", pgm.to_str().unwrap()])
            .output()
            .expect("run ojph_expand");
        assert!(
            out.status.success(),
            "ojph_expand failed for {w}x{h} L{levels}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let (dw, dh, decoded) = read_pgm(&pgm);
        assert_eq!((dw, dh), (w, h));
        assert_eq!(decoded, samples, "{w}x{h} L{levels} {dtype:?}");
    }
    eprintln!("ojph_expand round-trips verified");
}

#[test]
fn we_decode_ojph_compress_streams() {
    let compress = tools_dir().join("ojph_compress/ojph_compress");
    if !compress.exists() {
        eprintln!("skipping: {} not built", compress.display());
        return;
    }
    let tmp = tmp_dir();
    std::fs::create_dir_all(&tmp).unwrap();

    for (w, h, levels, bits) in [
        (64usize, 64usize, 2u8, 8u32),
        (65, 33, 3, 8),
        (256, 100, 5, 16),
        (7, 5, 1, 8),
        (100, 90, 5, 16),
        (4, 1024, 5, 8),
        (40_000, 3, 5, 8),
        (3, 40_000, 5, 8),
    ] {
        let maxval = (1i64 << bits) - 1;
        // Keep 16-bit values above 0 at 0 decomps to sidestep ojph's own
        // full-range edge; harmless for these level counts.
        let samples = synthetic(w, h, 977 + h as u64, maxval);
        let pgm = tmp.join(format!("theirs_{w}x{h}_{levels}.pgm"));
        let j2c = tmp.join(format!("theirs_{w}x{h}_{levels}.j2c"));
        write_pgm(&pgm, w, h, maxval as u32, &samples);
        let out = Command::new(&compress)
            .args([
                "-i",
                pgm.to_str().unwrap(),
                "-o",
                j2c.to_str().unwrap(),
                "-reversible",
                "true",
                "-num_decomps",
                &levels.to_string(),
            ])
            .output()
            .expect("run ojph_compress");
        assert!(
            out.status.success(),
            "ojph_compress failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );

        let stream = std::fs::read(&j2c).unwrap();
        let cs = Codestream::parse(&stream).expect("parse ojph stream");
        let dec = cs.decode().expect("decode ojph stream");
        assert_eq!((dec.width, dec.height), (w, h));
        assert_eq!(dec.comps[0], samples, "{w}x{h} L{levels} {bits}-bit");
    }
    eprintln!("ojph_compress streams decoded bit-exactly");
}

/// Writes a binary PPM: `comps` are the three planes, interleaved on disk.
fn write_ppm(path: &Path, w: usize, h: usize, maxval: u32, comps: &[Vec<i32>]) {
    let mut out = format!("P6\n{w} {h}\n{maxval}\n").into_bytes();
    for i in 0..w * h {
        for comp in comps {
            out.push(u8::try_from(comp[i]).unwrap());
        }
    }
    std::fs::write(path, out).unwrap();
}

/// Reads a binary PGM or PPM into one plane per component. An image with no sample, which
/// `ojph_expand` writes for an empty resolution, gives empty planes.
fn read_pnm(path: &Path) -> (usize, usize, Vec<Vec<i32>>) {
    let data = std::fs::read(path).unwrap();
    let mut fields = Vec::new();
    let mut pos = 0usize;
    while fields.len() < 4 && pos < data.len() {
        while pos < data.len() && data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        let start = pos;
        while pos < data.len() && !data[pos].is_ascii_whitespace() {
            pos += 1;
        }
        fields.push(String::from_utf8_lossy(&data[start..pos]).to_string());
    }
    pos += 1; // single whitespace after maxval
    let ncomps = match fields[0].as_str() {
        "P5" => 1,
        "P6" => 3,
        other => panic!("not a raw PGM or PPM: {other}"),
    };
    let w: usize = fields[1].parse().unwrap();
    let h: usize = fields[2].parse().unwrap();
    let maxval: u32 = fields[3].parse().unwrap();
    let body = data.get(pos..).unwrap_or(&[]);
    let samples: Vec<i32> = if maxval > 255 {
        body.as_chunks::<2>()
            .0
            .iter()
            .map(|&c| i32::from(u16::from_be_bytes(c)))
            .collect()
    } else {
        body.iter().map(|&b| i32::from(b)).collect()
    };
    assert_eq!(samples.len(), w * h * ncomps, "{}", path.display());
    let comps = (0..ncomps)
        .map(|c| samples.iter().skip(c).step_by(ncomps).copied().collect())
        .collect();
    (w, h, comps)
}

/// One `ojph_compress` stream of the canvas-origin matrix.
#[derive(Clone, Copy)]
struct Case {
    /// Image size.
    size: (usize, usize),
    /// Sample depth, 8 or 16.
    bits: u32,
    /// Components: 1 (PGM) or 3 (PPM).
    comps: usize,
    levels: u8,
    /// `-image_offset`.
    image_offset: (u32, u32),
    /// `-tile_offset`, when not OpenJPH's default of (0, 0).
    tile_offset: Option<(u32, u32)>,
    /// `-tile_size`, when not OpenJPH's default of one tile.
    tile_size: Option<(u32, u32)>,
    /// Further `ojph_compress` options.
    options: &'static [&'static str],
    /// Also compare every reduced resolution with `ojph_expand -skip_res`.
    reduced: bool,
}

/// A single-component 8-bit case with OpenJPH's defaults for everything else.
const fn case(size: (usize, usize), levels: u8, image_offset: (u32, u32)) -> Case {
    Case {
        size,
        bits: 8,
        comps: 1,
        levels,
        image_offset,
        tile_offset: None,
        tile_size: None,
        options: &[],
        reduced: false,
    }
}

impl Case {
    const fn reduced(mut self) -> Self {
        self.reduced = true;
        self
    }

    const fn options(mut self, options: &'static [&'static str]) -> Self {
        self.options = options;
        self
    }

    const fn bits(mut self, bits: u32) -> Self {
        self.bits = bits;
        self
    }

    const fn comps(mut self, comps: usize) -> Self {
        self.comps = comps;
        self
    }

    const fn tile_offset(mut self, tile_offset: (u32, u32)) -> Self {
        self.tile_offset = Some(tile_offset);
        self
    }

    const fn tile_size(mut self, tile_size: (u32, u32)) -> Self {
        self.tile_size = Some(tile_size);
        self
    }

    /// The same case with OpenJPH's default tile grid.
    const fn default_tile_grid(mut self) -> Self {
        self.tile_offset = None;
        self.tile_size = None;
        self
    }

    fn label(&self) -> String {
        format!(
            "{}x{} c{} {}-bit L{} image_offset {:?} tile_offset {:?} tile_size {:?} {:?}",
            self.size.0,
            self.size.1,
            self.comps,
            self.bits,
            self.levels,
            self.image_offset,
            self.tile_offset,
            self.tile_size,
            self.options
        )
    }

    /// The image: one plane per component.
    fn samples(&self) -> Vec<Vec<i32>> {
        let (w, h) = self.size;
        let maxval = (1i64 << self.bits) - 1;
        (0..self.comps)
            .map(|c| {
                let seed = 31 * w as u64 + h as u64 + u64::from(self.image_offset.0) + c as u64;
                synthetic(w, h, 4242 + seed, maxval)
            })
            .collect()
    }

    /// Whether `ojph_expand` gives back the image `ojph_compress` was given. It returns a 0
    /// sample as 128 at 0 levels, and in a one-sample image at an odd coordinate in both axes:
    /// measured over every 8-bit value at (1, 1) and (3, 3), while at (2, 2) the image comes
    /// back. This decoder returns what `ojph_expand` does in all of them.
    fn openjph_round_trips(&self) -> bool {
        let (x0, y0) = self.image_offset;
        self.levels > 0 && !(self.size == (1, 1) && x0 % 2 == 1 && y0 % 2 == 1)
    }

    /// Compresses the image with `ojph_compress` and returns the codestream and its path.
    fn compress(&self, compress: &Path, tmp: &Path, stem: &str) -> (Vec<u8>, PathBuf) {
        let (w, h) = self.size;
        let comps = self.samples();
        let input = tmp.join(format!(
            "{stem}.{}",
            if self.comps == 1 { "pgm" } else { "ppm" }
        ));
        let maxval = (1u32 << self.bits) - 1;
        if self.comps == 1 {
            write_pgm(&input, w, h, maxval, &comps[0]);
        } else {
            write_ppm(&input, w, h, maxval, &comps);
        }
        let j2c = tmp.join(format!("{stem}.j2c"));
        let pair = |(a, b): (u32, u32)| format!("{{{a},{b}}}");
        let mut args: Vec<String> = [
            "-i",
            input.to_str().unwrap(),
            "-o",
            j2c.to_str().unwrap(),
            "-reversible",
            "true",
            "-num_decomps",
            &self.levels.to_string(),
            "-image_offset",
            &pair(self.image_offset),
        ]
        .map(String::from)
        .to_vec();
        if let Some(offset) = self.tile_offset {
            args.extend(["-tile_offset".into(), pair(offset)]);
        }
        if let Some(size) = self.tile_size {
            args.extend(["-tile_size".into(), pair(size)]);
        }
        args.extend(self.options.iter().map(|&o| String::from(o)));
        let out = Command::new(compress)
            .args(&args)
            .output()
            .expect("run ojph_compress");
        assert!(
            out.status.success(),
            "ojph_compress failed for {}: {}",
            self.label(),
            String::from_utf8_lossy(&out.stderr)
        );
        (std::fs::read(&j2c).unwrap(), j2c)
    }
}

/// The streams of the canvas-origin matrix. See `docs/development/test-data.md`.
#[allow(clippy::too_many_lines)]
fn canvas_origin_cases() -> Vec<Case> {
    // Explicit precincts, 32 x 32 at the lowest resolution and 64 x 32 above, with blocks of
    // 16 x 8: nothing in this geometry is OpenJPH's default.
    const PRECINCTS: [&str; 4] = ["-block_size", "{16,8}", "-precincts", "{32,32},{64,32}"];
    const PRECINCTS_LRCP: [&str; 6] = [
        "-block_size",
        "{16,8}",
        "-precincts",
        "{32,32},{64,32}",
        "-prog_order",
        "LRCP",
    ];
    const PRECINCTS_RLCP: [&str; 6] = [
        "-block_size",
        "{16,8}",
        "-precincts",
        "{32,32},{64,32}",
        "-prog_order",
        "RLCP",
    ];
    const PRECINCTS_RPCL: [&str; 6] = [
        "-block_size",
        "{16,8}",
        "-precincts",
        "{32,32},{64,32}",
        "-prog_order",
        "RPCL",
    ];
    let mut cases = vec![
        // The control, then every parity of the origin, on a non-square image.
        case((37, 21), 3, (0, 0)).reduced(),
        case((37, 21), 3, (1, 0)).reduced(),
        case((37, 21), 3, (0, 1)).reduced(),
        case((37, 21), 3, (1, 1)).reduced(),
        case((37, 21), 3, (5, 3)).reduced(),
        // Even and not a power of two: the parity changes from level to level.
        case((37, 21), 3, (6, 10)).reduced(),
        case((9, 7), 2, (6, 10)).reduced(),
        // 1 and 2 levels.
        case((37, 21), 1, (5, 3)).reduced(),
        case((64, 64), 2, (1, 1)).reduced(),
        case((16, 16), 1, (0, 1)),
        // 5 levels: a multiple of 2^N, where nothing moves, and one sample further.
        case((65, 33), 5, (32, 96)).reduced(),
        case((65, 33), 5, (33, 97)).reduced(),
        case((33, 65), 5, (31, 17)).reduced(),
        // The rows of the issue's table.
        case((256, 100), 5, (512, 64)).bits(16),
        case((128, 128), 5, (64, 0)),
        // 16 bit at an even origin that is not a power of two.
        case((100, 90), 5, (6, 10)).bits(16).reduced(),
        // A large odd origin, past 2^16 in y.
        case((37, 21), 3, (65535, 131_071)).reduced(),
        // Rows long enough for the transform's vectorized loops, at both parities.
        case((600, 300), 5, (5, 3)).reduced(),
        case((517, 6), 5, (1, 1)),
        case((300, 9), 4, (7, 2)).bits(16),
        // Blocks and precincts that are not the defaults, under the orders the reader takes
        // explicit precincts in.
        case((200, 150), 4, (13, 6)).options(&PRECINCTS).reduced(),
        case((200, 150), 4, (13, 6)).options(&PRECINCTS_LRCP),
        case((200, 150), 4, (13, 6)).options(&PRECINCTS_RLCP),
        case((200, 150), 4, (13, 6)).options(&PRECINCTS_RPCL),
        case((200, 150), 4, (0, 0)).options(&PRECINCTS),
        case((130, 70), 3, (33, 17)).options(&["-block_size", "{8,4}"]),
        case((130, 70), 3, (33, 17)).options(&["-block_size", "{128,32}"]),
        // An origin that straddles a multiple of 2^15: maximal precincts split a small image
        // in two in each axis, and the position-major orders visit a first, partial precinct
        // at the image origin.
        case((40, 24), 2, (32760, 32765))
            .options(&["-prog_order", "RPCL"])
            .reduced(),
        case((40, 24), 2, (32760, 32765))
            .options(&["-prog_order", "PCRL"])
            .reduced(),
        case((40, 24), 2, (32760, 32765)).options(&["-prog_order", "CPRL"]),
        case((40, 24), 2, (32760, 32765)).comps(3).options(&[
            "-prog_order",
            "PCRL",
            "-colour_trans",
            "false",
        ]),
        case((40, 24), 2, (32760, 32765))
            .comps(3)
            .options(&["-prog_order", "CPRL", "-colour_trans", "true"])
            .reduced(),
        // Degenerate shapes: one-sample lines at odd coordinates, and resolutions with no
        // sample at all.
        case((1, 21), 2, (5, 0)).reduced(),
        case((37, 1), 2, (0, 7)).reduced(),
        case((1, 1), 2, (1, 1)).reduced(),
        case((1, 1), 2, (3, 3)).reduced(),
        case((1, 1), 2, (2, 2)).reduced(),
        case((2, 2), 2, (1, 1)).reduced(),
        case((3, 1), 1, (7, 0)).reduced(),
    ];
    // Every progression order with the default, maximal precincts.
    for order in [
        &["-prog_order", "LRCP"],
        &["-prog_order", "RLCP"],
        &["-prog_order", "RPCL"],
        &["-prog_order", "PCRL"],
        &["-prog_order", "CPRL"],
    ] {
        cases.push(case((37, 21), 3, (5, 3)).options(order));
        cases.push(case((90, 61), 4, (7, 12)).comps(3).options(order));
    }
    cases
}

/// Single-tile streams whose tile grid does not start at (0, 0). The first is the case the
/// plan review named.
fn tile_grid_cases() -> Vec<Case> {
    let odd = case((37, 21), 3, (5, 3));
    vec![
        odd.tile_offset((2, 1)).reduced(),
        // The tile grid starts at the image origin, as a stream cut out of a larger image
        // declares it, and at the image origin in one axis only.
        odd.tile_offset((5, 3)).reduced(),
        odd.tile_offset((5, 0)),
        odd.tile_offset((0, 3)),
        // The smallest single tile: one sample less in either axis makes two.
        odd.tile_offset((2, 1)).tile_size((40, 23)),
        case((200, 150), 4, (13, 6))
            .tile_offset((7, 6))
            .options(&[
                "-block_size",
                "{16,8}",
                "-precincts",
                "{32,32},{64,32}",
                "-prog_order",
                "RPCL",
            ])
            .reduced(),
        case((40, 24), 2, (32760, 32765))
            .comps(3)
            .tile_offset((32759, 1))
            .options(&["-prog_order", "CPRL"]),
    ]
}

/// `ojph_expand` of `j2c` with `skip` resolutions skipped: its width, height and components.
fn ojph_expand(
    expand: &Path,
    j2c: &Path,
    comps: usize,
    skip: u8,
    tmp: &Path,
) -> (usize, usize, Vec<Vec<i32>>) {
    let out = tmp.join(format!(
        "expanded_{skip}.{}",
        if comps == 1 { "pgm" } else { "ppm" }
    ));
    let skip_res = format!("{skip},{skip}");
    let mut args = vec!["-i", j2c.to_str().unwrap(), "-o", out.to_str().unwrap()];
    if skip > 0 {
        args.extend(["-skip_res", &skip_res]);
    }
    let run = Command::new(expand)
        .args(&args)
        .output()
        .expect("run ojph_expand");
    assert!(
        run.status.success(),
        "ojph_expand {args:?} failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    read_pnm(&out)
}

/// Decodes one stream here and checks it against `ojph_expand`, at every reduced resolution
/// too when the case asks for it, and against the image where `OpenJPH` gives it back.
/// Returns how many decodes it compared.
fn check_case(case: &Case, stream: &[u8], j2c: &Path, expand: &Path, tmp: &Path) -> usize {
    let label = case.label();
    let (w, h) = case.size;
    let cs = Codestream::parse(stream).unwrap_or_else(|e| panic!("parse {label}: {e}"));
    assert_eq!(
        (cs.siz.xosiz, cs.siz.yosiz),
        case.image_offset,
        "image origin of {label}"
    );
    assert_eq!(
        (cs.siz.xtosiz, cs.siz.ytosiz),
        case.tile_offset.unwrap_or((0, 0)),
        "tile-grid origin of {label}"
    );
    assert_eq!(cs.siz.tile_grid(), (1, 1), "{label}");
    assert_eq!(cs.cod.decomps, case.levels, "{label}");
    let dec = cs
        .decode()
        .unwrap_or_else(|e| panic!("decode {label}: {e}"));
    assert_eq!((dec.width, dec.height), (w, h), "{label}");
    let (_, _, expected) = ojph_expand(expand, j2c, case.comps, 0, tmp);
    assert_eq!(dec.comps, expected, "{label}");
    if case.openjph_round_trips() {
        assert_eq!(dec.comps, case.samples(), "image of {label}");
    }
    let mut compared = 1;
    if !case.reduced {
        return compared;
    }
    for res in 0..case.levels {
        let (ew, eh, expected) = ojph_expand(expand, j2c, case.comps, case.levels - res, tmp);
        let dec = cs
            .decode_to_resolution(res)
            .unwrap_or_else(|e| panic!("decode {label} to resolution {res}: {e}"));
        assert_eq!(
            (dec.width, dec.height),
            (ew, eh),
            "size at resolution {res} of {label}"
        );
        assert_eq!(dec.comps, expected, "resolution {res} of {label}");
        compared += 1;
    }
    compared
}

/// The two tools, or `None` with a note when they are not built.
fn tools() -> Option<(PathBuf, PathBuf)> {
    let compress = tools_dir().join("ojph_compress/ojph_compress");
    let expand = tools_dir().join("ojph_expand/ojph_expand");
    if compress.exists() && expand.exists() {
        Some((compress, expand))
    } else {
        eprintln!("skipping: {} not built", compress.display());
        None
    }
}

/// The commit of the local OpenJPH checkout, for the record a run leaves.
fn openjph_commit() -> String {
    let mut repo = tools_dir();
    for _ in 0..3 {
        repo.pop();
    }
    Command::new("git")
        .args(["-C", repo.to_str().unwrap(), "rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map_or_else(
            || "unknown".into(),
            |out| String::from_utf8_lossy(&out.stdout).trim().to_string(),
        )
}

#[test]
fn we_decode_ojph_compress_streams_at_a_canvas_origin() {
    let Some((compress, expand)) = tools() else {
        return;
    };
    let tmp = tmp_dir().join("canvas_origin");
    std::fs::create_dir_all(&tmp).unwrap();
    let cases = canvas_origin_cases();
    let mut decodes = 0;
    for (i, case) in cases.iter().enumerate() {
        let (stream, j2c) = case.compress(&compress, &tmp, &format!("origin_{i}"));
        decodes += check_case(case, &stream, &j2c, &expand, &tmp);
    }
    eprintln!(
        "canvas origin: {} ojph_compress streams decoded bit-exactly, {decodes} decodes \
         compared with OpenJPH {} (full and -skip_res)",
        cases.len(),
        openjph_commit()
    );
}

#[test]
fn we_decode_a_single_tile_at_any_tile_grid_origin() {
    let Some((compress, expand)) = tools() else {
        return;
    };
    let tmp = tmp_dir().join("tile_grid");
    std::fs::create_dir_all(&tmp).unwrap();
    let cases = tile_grid_cases();
    let mut decodes = 0;
    for (i, case) in cases.iter().enumerate() {
        let (stream, j2c) = case.compress(&compress, &tmp, &format!("tile_grid_{i}"));
        decodes += check_case(case, &stream, &j2c, &expand, &tmp);
        // For one tile the tile grid is four fields of SIZ and nothing else: the stream
        // OpenJPH writes with its default tile grid has the same bytes everywhere else.
        // Xsiz starts 8 bytes in (SOC, the SIZ marker, Lsiz, Rsiz); the tile-grid fields
        // are the four 32-bit values after YOsiz.
        let (plain, _) =
            case.default_tile_grid()
                .compress(&compress, &tmp, &format!("tile_grid_{i}_default"));
        assert_eq!(stream.len(), plain.len(), "{}", case.label());
        assert_eq!(stream[..24], plain[..24], "{}", case.label());
        assert_eq!(stream[40..], plain[40..], "{}", case.label());
        assert_ne!(stream[24..40], plain[24..40], "{}", case.label());
    }
    eprintln!(
        "tile grid: {} single-tile ojph_compress streams decoded bit-exactly, {decodes} \
         decodes compared with OpenJPH {}",
        cases.len(),
        openjph_commit()
    );
}

#[test]
fn several_tiles_stay_unsupported() {
    let Some((compress, _)) = tools() else {
        return;
    };
    let tmp = tmp_dir().join("tiles");
    std::fs::create_dir_all(&tmp).unwrap();
    let odd = case((37, 21), 3, (5, 3));
    let cases = [
        // 3 x 2 tiles.
        (odd.tile_size((16, 16)), (3, 2)),
        (odd.tile_offset((2, 1)).tile_size((16, 16)), (3, 2)),
        // One sample short of a single tile.
        (odd.tile_offset((2, 1)).tile_size((39, 23)), (2, 1)),
        (odd.tile_offset((2, 1)).tile_size((40, 22)), (1, 2)),
    ];
    for (i, (case, tiles)) in cases.iter().enumerate() {
        let (stream, _) = case.compress(&compress, &tmp, &format!("tiles_{i}"));
        // The stream parses; it is the decode that says what is missing.
        let cs = Codestream::parse(&stream).expect("parse");
        assert_eq!(cs.siz.tile_grid(), *tiles, "{}", case.label());
        for result in [cs.decode().map(|_| ()), cs.packet_index().map(|_| ())] {
            match result {
                Err(Error::Unsupported { message }) => {
                    assert!(message.contains("tile"), "{message}");
                }
                other => panic!("{}: expected Unsupported, got {other:?}", case.label()),
            }
        }
    }
    eprintln!(
        "several tiles: {} ojph_compress streams refused as unsupported",
        cases.len()
    );
}
