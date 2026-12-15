//! The `ndic` command-line tool.
//!
//! Mirrors `OpenJPH`'s `ojph_compress` / `ojph_expand` split under one binary,
//! plus `series`, `inspect`, `index`, and `thumbnail` subcommands for codec-
//! series generation, codestream introspection, byte-range planning, and
//! thumbnail extraction.

use clap::{Parser, Subcommand, ValueEnum};

mod commands;
mod image_io;
mod plans;
#[cfg(feature = "zarr")]
mod zarr_io;

/// nd-image-codecs command-line interface.
#[derive(Parser)]
#[command(name = "ndic", version, about)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compress a 2D PGM/PPM/PNG/raw image to an HTJ2K codestream.
    Compress(commands::CompressArgs),
    /// Expand an HTJ2K codestream back to a 2D PGM/PPM/PNG/raw image.
    Expand(commands::ExpandArgs),
    /// Emit a Zarr v3 codec-series JSON pipeline (nd-delta / nd-lift-ht /
    /// nd-zfp) from axis names, chunk shape, and dtype.
    Series(SeriesArgs),
    /// Print codestream structure (markers, resolutions, layers, tile-parts).
    Inspect(commands::InspectArgs),
    /// Emit a byte-range plan (from TLM/PLT and the coefficient-plane
    /// index) for thumbnail / plane / region fetch, executable by any HTTP
    /// client.
    Index(plans::IndexArgs),
    /// Plan, fetch (local file or HTTP Range), and decode a thumbnail or
    /// low-pass 3D preview in one step.
    Thumbnail(plans::ThumbnailArgs),
    /// Write / read Zarr v3 filesystem stores with the registered
    /// nd-image-codecs pipelines (build with `--features zarr`).
    #[cfg(feature = "zarr")]
    Zarr(zarr_io::ZarrArgs),
}

/// Arguments for `ndic series`.
#[derive(clap::Args)]
struct SeriesArgs {
    /// Parse one Zarr v3 codec object with that codec's own configuration
    /// type and print it back, instead of building a series. Round-tripping
    /// through the codec is how a documented or hand-written configuration
    /// is checked against what the codec actually accepts.
    #[arg(long, conflicts_with = "chunks", value_name = "JSON")]
    validate_codec: Option<String>,
    /// Comma-separated axis names in dimension order, e.g. `t,c,z,y,x`.
    #[arg(long, default_value = "t,c,z,y,x")]
    axes: String,
    /// Comma-separated chunk shape, e.g. `1,1,32,256,256`.
    #[arg(long, required_unless_present = "validate_codec")]
    chunks: Option<String>,
    /// Zarr data type, e.g. `uint16`.
    #[arg(long, default_value = "uint16")]
    dtype: String,
    /// Codec family: `nd-delta`, `nd-lift-ht`, or `nd-zfp`.
    #[arg(long, default_value = "nd-lift-ht")]
    family: String,
    /// Decorrelate exactly these dimension indices (replaces the defaults),
    /// e.g. `--decorrelate 1` for a correlated channel axis.
    #[arg(long, value_delimiter = ',', conflicts_with_all = ["add_decorrelate", "remove_decorrelate"])]
    decorrelate: Option<Vec<usize>>,
    /// Dimension indices to decorrelate in addition to the defaults.
    #[arg(long, value_delimiter = ',')]
    add_decorrelate: Vec<usize>,
    /// Dimension indices to exclude from the default decorrelation set.
    #[arg(long, value_delimiter = ',')]
    remove_decorrelate: Vec<usize>,
    /// Transform kind for decorrelation axes (nd-lift-ht).
    #[arg(long, value_enum, default_value = "lift53")]
    lift: LiftArg,
    /// In-plane resolution levels for the htj2k plane codec.
    #[arg(long, default_value_t = 5)]
    xy_levels: u8,
    /// Precinct sizes for the htj2k plane codec (nd-lift-ht), as a
    /// comma-separated list of `WxH` in samples, e.g. `256x256` or
    /// `128x128,256x256`. The first entry is the coarsest resolution (the
    /// LL band) and each next entry the next finer one; the last entry
    /// repeats for every remaining finer resolution. Each side is a power of
    /// two from 1 to 32768, and at least 2 for every resolution above the
    /// coarsest. Omit for maximal precincts.
    #[arg(long, value_delimiter = ',', value_parser = commands::parse_precinct, value_name = "WxH")]
    precincts: Option<Vec<[u32; 2]>>,
    /// Lossy coding (default is reversible / lossless).
    #[arg(long)]
    lossy: bool,
    /// Blosc backend for the nd-delta family.
    #[arg(long, value_enum, default_value = "zstd")]
    delta_backend: DeltaBackendArg,
    /// ZFP bits-per-value for nd-zfp (omit for reversible mode).
    #[arg(long)]
    zfp_rate: Option<f64>,
}

/// `--lift` values.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum LiftArg {
    /// First-order differencing.
    Delta,
    /// Reversible Haar lifting.
    Haar,
    /// Reversible 5/3-style lifting.
    Lift53,
}

/// `--delta-backend` values.
#[derive(Debug, Clone, Copy, ValueEnum)]
enum DeltaBackendArg {
    /// Blosc-Zstd (best ratio).
    Zstd,
    /// Blosc-LZ4 (fastest).
    Lz4,
}

fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Series(args) => match run_series(&args) {
            Ok(json) => println!("{json}"),
            Err(e) => {
                eprintln!("ndic series: {e}");
                std::process::exit(1);
            }
        },
        Command::Compress(args) => exit_on_error(commands::compress(&args)),
        Command::Expand(args) => exit_on_error(commands::expand(&args)),
        Command::Inspect(args) => exit_on_error(commands::inspect(&args)),
        Command::Index(args) => exit_on_error(plans::index(&args)),
        Command::Thumbnail(args) => exit_on_error(plans::thumbnail(&args)),
        #[cfg(feature = "zarr")]
        Command::Zarr(args) => exit_on_error(zarr_io::run(&args)),
    }
}

fn exit_on_error(result: anyhow::Result<()>) {
    if let Err(e) = result {
        eprintln!("ndic: {e:#}");
        std::process::exit(1);
    }
}

/// Parse one Zarr v3 codec object through the owning codec's configuration
/// type and re-emit it. Each type is `deny_unknown_fields`, so an unknown or
/// misspelled key is an error rather than a silently ignored field. An `htj2k`
/// configuration is also validated as the codec validates it.
fn validate_codec(json: &str) -> Result<String, Box<dyn std::error::Error>> {
    let value: serde_json::Value = serde_json::from_str(json)?;
    let name = value
        .get("name")
        .and_then(serde_json::Value::as_str)
        .ok_or("a codec object needs a string \"name\"")?;
    let configuration = value
        .get("configuration")
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    let parsed = match name {
        "nd_lift" => serde_json::to_value(serde_json::from_value::<ndic_lift::NdLiftConfig>(
            configuration,
        )?)?,
        "htj2k" => {
            let config: ndic_zarr::htj2k::Htj2kConfig = serde_json::from_value(configuration)?;
            // What the codec checks when an array is opened: a `precincts` list is valid
            // only against `xy_levels`, which the JSON shape alone does not say.
            config.validate()?;
            serde_json::to_value(config)?
        }
        // `zfp` is the registered name; `nd_zfp` predates the adoption and
        // stays readable (its configurations may carry the legacy `dims`).
        "zfp" | "nd_zfp" => serde_json::to_value(serde_json::from_value::<ndic_zfp::NdZfpConfig>(
            configuration,
        )?)?,
        other => {
            return Err(
                format!("{other:?} is not an nd-image-codecs codec (nd_lift, htj2k, zfp)").into(),
            );
        }
    };
    Ok(serde_json::to_string_pretty(&serde_json::json!({
        "name": name,
        "configuration": parsed,
    }))?)
}

fn run_series(args: &SeriesArgs) -> Result<String, Box<dyn std::error::Error>> {
    use ndic_lift::LiftKind;
    use ndic_zarr::series::{Axis, Decorrelate, DeltaBackend, Family, SeriesSpec, codec_series};
    if let Some(json) = &args.validate_codec {
        return validate_codec(json);
    }
    let axes: Vec<Axis> = args
        .axes
        .split(',')
        .enumerate()
        .map(|(i, n)| Axis::new(i, n.trim()))
        .collect();
    let chunks: Vec<u64> = args
        .chunks
        .as_deref()
        .ok_or("--chunks is required")?
        .split(',')
        .map(|c| c.trim().parse())
        .collect::<Result<_, _>>()?;
    let family = match args.family.as_str() {
        "nd-delta" => Family::NdDelta,
        "nd-lift-ht" => Family::NdLiftHt,
        "nd-zfp" => Family::NdZfp,
        other => return Err(format!("unknown family {other:?}").into()),
    };
    let mut spec = SeriesSpec::new(axes, chunks, &args.dtype, family);
    spec.decorrelate = match &args.decorrelate {
        Some(exact) => Decorrelate::Exact(exact.clone()),
        None if !args.add_decorrelate.is_empty() || !args.remove_decorrelate.is_empty() => {
            Decorrelate::Adjust {
                add: args.add_decorrelate.clone(),
                remove: args.remove_decorrelate.clone(),
            }
        }
        None => Decorrelate::Defaults,
    };
    spec.lift = match args.lift {
        LiftArg::Delta => LiftKind::Delta,
        LiftArg::Haar => LiftKind::Haar,
        LiftArg::Lift53 => LiftKind::Lift53,
    };
    spec.xy_levels = args.xy_levels;
    spec.precincts.clone_from(&args.precincts);
    spec.reversible = !args.lossy;
    spec.delta_backend = match args.delta_backend {
        DeltaBackendArg::Zstd => DeltaBackend::Zstd,
        DeltaBackendArg::Lz4 => DeltaBackend::Lz4,
    };
    spec.zfp_rate = args.zfp_rate;
    let codecs = codec_series(&spec)?;
    Ok(serde_json::to_string_pretty(&codecs)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn series(argv: &[&str]) -> Result<serde_json::Value, String> {
        let cli =
            Cli::try_parse_from([&["ndic", "series"], argv].concat()).map_err(|e| e.to_string())?;
        let Command::Series(parsed) = cli.command else {
            unreachable!("series subcommand");
        };
        let json = run_series(&parsed).map_err(|e| e.to_string())?;
        Ok(serde_json::from_str(&json).expect("valid JSON output"))
    }

    #[test]
    fn emits_all_three_families() {
        for (family, tail) in [
            ("nd-delta", "blosc"),
            ("nd-lift-ht", "htj2k"),
            ("nd-zfp", "zfp"),
        ] {
            let codecs = series(&["--chunks", "1,1,32,256,256", "--family", family]).unwrap();
            let names: Vec<_> = codecs
                .as_array()
                .unwrap()
                .iter()
                .map(|c| c["name"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(
                names.last().map(String::as_str),
                Some(tail),
                "{family}: {names:?}"
            );
        }
    }

    #[test]
    fn decorrelate_override_and_lift_kind() {
        let codecs = series(&[
            "--chunks",
            "1,4,32,256,256",
            "--decorrelate",
            "1",
            "--lift",
            "haar",
        ])
        .unwrap();
        let tf = &codecs[0]["configuration"]["transforms"][0];
        assert_eq!(tf["axis"], "c");
        assert_eq!(tf["kind"], "haar");
    }

    #[test]
    fn adjust_flags_and_lossy_float() {
        let codecs = series(&[
            "--axes",
            "z,y,x",
            "--chunks",
            "32,256,256",
            "--dtype",
            "float32",
            "--lossy",
            "--xy-levels",
            "3",
            "--remove-decorrelate",
            "0",
        ])
        .unwrap();
        assert_eq!(codecs[0]["name"], "htj2k");
        assert_eq!(codecs[0]["configuration"]["xy_levels"], 3);
        assert_eq!(codecs[0]["configuration"]["reversible"], false);
    }

    #[test]
    fn delta_backend_and_zfp_rate() {
        let codecs = series(&[
            "--chunks",
            "1,1,32,256,256",
            "--family",
            "nd-delta",
            "--delta-backend",
            "lz4",
        ])
        .unwrap();
        let blosc = codecs.as_array().unwrap().last().unwrap().clone();
        assert_eq!(blosc["configuration"]["cname"], "lz4");

        let codecs = series(&[
            "--axes",
            "z,y,x",
            "--chunks",
            "32,256,256",
            "--dtype",
            "float32",
            "--family",
            "nd-zfp",
            "--zfp-rate",
            "8",
        ])
        .unwrap();
        assert_eq!(codecs[0]["configuration"]["mode"], "fixed_rate");
        assert_eq!(codecs[0]["configuration"]["rate"], 8.0);
    }

    #[test]
    fn invalid_input_is_an_error() {
        assert!(series(&["--chunks", "32,256,256", "--axes", "z,y,w"]).is_err());
        assert!(series(&["--chunks", "1,1", "--family", "no-such-family"]).is_err());
    }

    /// `--validate-codec` checks an `htj2k` configuration as the codec does when an array is
    /// opened, so a `precincts` list is held to `xy_levels` and not only to its JSON shape.
    #[test]
    fn validate_codec_checks_htj2k_precincts() {
        let checked = |configuration: serde_json::Value| {
            let codec = serde_json::json!({ "name": "htj2k", "configuration": configuration });
            validate_codec(&codec.to_string()).map_err(|e| e.to_string())
        };
        let echoed = checked(serde_json::json!({ "xy_levels": 3, "precincts": [[64, 64]] }))
            .expect("valid configuration");
        let echoed: serde_json::Value = serde_json::from_str(&echoed).unwrap();
        assert_eq!(
            echoed["configuration"]["precincts"],
            serde_json::json!([[64, 64]])
        );
        // Unset stays unset: no member is added.
        let plain = checked(serde_json::json!({ "xy_levels": 3 })).expect("valid configuration");
        assert!(!plain.contains("precincts"), "{plain}");

        for (configuration, expected) in [
            (
                serde_json::json!({ "xy_levels": 1, "precincts": [[8, 8], [16, 16], [32, 32]] }),
                "precincts has 3 entries, but xy_levels = 1 gives 2 resolutions",
            ),
            (
                serde_json::json!({ "precincts": [[100, 128]] }),
                "precincts[0] = [100, 128]",
            ),
            (
                serde_json::json!({ "precincts": [[1, 1]] }),
                "a side of 1 is allowed only at resolution 0",
            ),
            (
                serde_json::json!({ "precincts": [] }),
                "precincts must not be empty",
            ),
        ] {
            let refusal = checked(configuration).expect_err("must be refused");
            assert!(refusal.contains(expected), "{refusal}");
        }
        // The JSON shape is still serde's to refuse.
        assert!(checked(serde_json::json!({ "precincts": [[64]] })).is_err());
        assert!(checked(serde_json::json!({ "precincts": null })).is_err());
    }

    #[test]
    fn precincts_reach_the_htj2k_configuration() {
        // One entry, and a per-resolution list: emitted as given, coarsest first.
        let codecs = series(&["--chunks", "1,1,32,1024,1024", "--precincts", "256x256"]).unwrap();
        let htj2k = codecs.as_array().unwrap().last().unwrap();
        assert_eq!(htj2k["name"], "htj2k");
        assert_eq!(
            htj2k["configuration"],
            serde_json::json!({
                "xy_levels": 5, "reversible": true, "progression": "RPCL", "index": true,
                "precincts": [[256, 256]]
            })
        );
        let codecs = series(&[
            "--axes",
            "z,y,x",
            "--chunks",
            "32,256,256",
            "--precincts",
            "64x128,128X128, 256x256",
        ])
        .unwrap();
        assert_eq!(
            codecs.as_array().unwrap().last().unwrap()["configuration"]["precincts"],
            serde_json::json!([[64, 128], [128, 128], [256, 256]])
        );

        // Without the flag there is no member, and another family ignores the flag.
        let codecs = series(&["--chunks", "1,1,32,1024,1024"]).unwrap();
        let configuration = &codecs.as_array().unwrap().last().unwrap()["configuration"];
        assert!(configuration.get("precincts").is_none(), "{configuration}");
        let with = series(&[
            "--chunks",
            "1,1,32,256,256",
            "--family",
            "nd-delta",
            "--precincts",
            "64x64",
        ]);
        let without = series(&["--chunks", "1,1,32,256,256", "--family", "nd-delta"]);
        assert_eq!(with.unwrap(), without.unwrap());
    }

    #[test]
    fn invalid_precincts_exit_with_the_builders_message() {
        let refusal = |chunks: &str, precincts: &str| {
            series(&[
                "--axes",
                "z,y,x",
                "--chunks",
                chunks,
                "--precincts",
                precincts,
            ])
            .expect_err("must be refused")
        };
        // The builder's own messages, which name the entry.
        assert_eq!(
            refusal("32,256,256", "100x128"),
            "precincts[0] = [100, 128]: each side must be a power of two from 1 to 32768"
        );
        assert!(refusal("32,256,256", "64x64,1x64").starts_with("precincts[1] = [1, 64] applies"));
        assert!(refusal("32,256,256", "65536x65536").starts_with("precincts[0] = [65536, 65536]"));
        assert!(
            refusal("32,256,256", "8x8,8x8,8x8,8x8,8x8,8x8,8x8")
                .starts_with("precincts has 7 entries, but xy_levels = 5 gives 6 resolutions")
        );
        // Too long for the levels a small chunk plane gets: the emitted count is stated.
        let lowered = refusal("16,64,64", "4x4,8x8,16x16,32x32,64x64");
        assert!(
            lowered.contains("lowers xy_levels from 5 to 3 for the 64 x 64 (y, x) chunk plane"),
            "{lowered}"
        );
        assert!(lowered.contains("has at most 4"), "{lowered}");

        // Values that are not `WxH` never reach the builder: the argument parser refuses them.
        for malformed in [
            "256",
            "256x",
            "x256",
            "256x256x256",
            "8x-8",
            "",
            "64x64,,128x128",
        ] {
            let message = refusal("32,256,256", malformed);
            assert!(message.contains("expected WxH"), "{malformed:?}: {message}");
        }
    }
}
