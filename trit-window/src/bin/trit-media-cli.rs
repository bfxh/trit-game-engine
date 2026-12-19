//! `trit-media-cli`: stateless command-line entry point for the versioned
//! `trit-media-editor 1` AI JSON contract.
//!
//! Reads an editor state JSON (or initializes one from the asset library),
//! applies typed JSON operations, validates against the library, optionally
//! bakes the composite to a PNG and writes the resulting state JSON.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use trit_media::{EditorOp, EditorStateDoc, ImageLibrary, apply_ops_with_history, parse_ops_json};
use trit_window::assets;

const USAGE: &str = "\
trit-media-cli - AI JSON contract CLI for TRIT Studio media editor (schema: trit-media-editor 1)

USAGE:
  trit-media-cli [OPTIONS]

OPTIONS:
  --root <DIR>       Asset root directory (default: 50-app assets)
  --state <FILE>     Input EditorStateDoc JSON (default: initial single-layer state)
  --asset <ID>       Base asset id used when --state is omitted (default: first library entry)
  --op <JSON>        Apply one typed EditorOp JSON object (repeatable)
  --ops <FILE>       Apply a JSON file containing one EditorOp object or an array of ops
  --out <FILE>       Write the resulting state JSON to FILE (default: print JSON to stdout)
  --bake <FILE>      Bake the final composite and write a PNG to FILE
  --dry-run          Validate library/assets/ops/bake without writing --out or --bake
  --help, -h         Print this help

TYPED OPS (JSON, tag field \"op\"):
  select_image {asset}
  add_layer {asset, name?}
  remove_layer {index} | move_layer {from, to}
  set_layer_visible {index, visible} | set_layer_opacity {index, opacity}
  set_layer_blend {index, blend} | set_layer_placement {index, placement}
  set_layer_mask {index, mask}
  add_group {name?} | remove_group {index}
  set_group_visible {index, visible} | set_group_opacity {index, opacity}
  set_group_blend {index, blend} | set_group_mask {index, mask}
  assign_layer_to_group {layer, group}
  set_crop {layer, crop}
  add_effect {layer, effect} | remove_effect {layer, effect}
  toggle_effect {layer, effect, enabled} | move_effect {layer, from, to}
  set_effect_param {layer, effect, param, value} | apply_preset {layer, preset}
  set_brush {radius?, softness?, eraser?}
  undo | redo

EXAMPLES:
  trit-media-cli --root assets --asset textures/crystal.png --op '{\"op\":\"add_effect\",\"layer\":0,\"effect\":{\"type\":\"contrast\",\"amount\":1.2}}' --bake out.png
  trit-media-cli --root assets --state state.json --ops ops.json --out next.json --dry-run

See docs/MEDIA_AI_CONTRACT.md for the full schema and operation reference.
";

struct Args {
    root: Option<PathBuf>,
    state: Option<PathBuf>,
    asset: Option<String>,
    ops: Vec<EditorOp>,
    out: Option<PathBuf>,
    bake: Option<PathBuf>,
    dry_run: bool,
    help: bool,
}

fn parse_args() -> Result<Args, String> {
    let mut parsed = Args {
        root: None,
        state: None,
        asset: None,
        ops: Vec::new(),
        out: None,
        bake: None,
        dry_run: false,
        help: false,
    };
    let mut iter = std::env::args().skip(1);
    while let Some(arg) = iter.next() {
        let mut value = |name: &str| -> Result<String, String> {
            iter.next()
                .ok_or_else(|| format!("{name} requires a value"))
        };
        match arg.as_str() {
            "--help" | "-h" => parsed.help = true,
            "--root" => parsed.root = Some(PathBuf::from(value("--root")?)),
            "--state" => parsed.state = Some(PathBuf::from(value("--state")?)),
            "--asset" => parsed.asset = Some(value("--asset")?),
            "--out" => parsed.out = Some(PathBuf::from(value("--out")?)),
            "--bake" => parsed.bake = Some(PathBuf::from(value("--bake")?)),
            "--dry-run" => parsed.dry_run = true,
            "--op" => {
                let raw = value("--op")?;
                let mut ops = parse_ops_json(&raw).map_err(|error| format!("--op: {error}"))?;
                parsed.ops.append(&mut ops);
            }
            "--ops" => {
                let path = PathBuf::from(value("--ops")?);
                let raw = fs::read_to_string(&path)
                    .map_err(|error| format!("read {}: {error}", path.display()))?;
                let mut ops =
                    parse_ops_json(&raw).map_err(|error| format!("{}: {error}", path.display()))?;
                parsed.ops.append(&mut ops);
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(parsed)
}

fn run() -> Result<(), Box<dyn Error>> {
    let args = parse_args()
        .map_err(|message| -> Box<dyn Error> { format!("{message}\n\n{USAGE}").into() })?;
    if args.help {
        print!("{USAGE}");
        return Ok(());
    }
    let root = args.root.unwrap_or_else(assets::asset_root);
    let library = ImageLibrary::scan(&root)?;
    let initial = if let Some(path) = &args.state {
        let raw = fs::read_to_string(path)
            .map_err(|error| format!("read state {}: {error}", path.display()))?;
        let doc = EditorStateDoc::from_json(&raw)
            .map_err(|error| format!("parse state {}: {error}", path.display()))?;
        doc.validate(Some(&library))?;
        doc
    } else {
        EditorStateDoc::initial(&library, args.asset.as_deref())?
    };
    let final_doc = apply_ops_with_history(initial, &args.ops, &library)?;
    final_doc.validate(Some(&library))?;

    if args.dry_run {
        let (_, composite, _) = final_doc.to_composite(&library)?;
        if !composite.layers.is_empty() {
            let _ = composite.bake()?;
        }
        println!(
            "DRY RUN ok ops={} layers={} groups={} selected={}",
            args.ops.len(),
            final_doc.layers.len(),
            final_doc.groups.len(),
            final_doc.selected_image.as_deref().unwrap_or("-")
        );
        return Ok(());
    }

    if let Some(bake_path) = &args.bake {
        let (_, composite, _) = final_doc.to_composite(&library)?;
        let baked = composite.bake()?;
        baked.save_png(bake_path)?;
        eprintln!(
            "baked {} ({}x{} layers={})",
            bake_path.display(),
            baked.width,
            baked.height,
            final_doc.layers.len()
        );
    }

    let json = final_doc.to_json()?;
    if let Some(out_path) = &args.out {
        if let Some(parent) = out_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        fs::write(out_path, &json)?;
        println!(
            "OK ops={} layers={} groups={} state={} baked={}",
            args.ops.len(),
            final_doc.layers.len(),
            final_doc.groups.len(),
            out_path.display(),
            args.bake
                .as_ref()
                .map_or_else(|| "-".to_owned(), |path| path.display().to_string())
        );
    } else {
        println!("{json}");
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}
