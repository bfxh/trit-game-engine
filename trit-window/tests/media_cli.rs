use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use trit_media::{EditorStateDoc, ImageLibrary, MaskKind, RgbaImage};

static NEXT: AtomicU64 = AtomicU64::new(0);

fn temp_root() -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "trit-media-cli-test-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("textures")).unwrap();
    RgbaImage::filled(16, 16, [200, 80, 40, 255])
        .unwrap()
        .save_png(root.join("textures/base.png"))
        .unwrap();
    RgbaImage::filled(8, 8, [30, 160, 220, 255])
        .unwrap()
        .save_png(root.join("textures/top.png"))
        .unwrap();
    root
}

fn run_cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_trit-media-cli"))
        .args(args)
        .output()
        .expect("run trit-media-cli")
}

#[test]
fn cli_applies_typed_ops_bakes_png_and_writes_state_json() {
    let root = temp_root();
    let ops_path = root.join("ops.json");
    let state_path = root.join("state.json");
    let bake_path = root.join("out.png");
    fs::write(
        &ops_path,
        r#"[
            {"op":"add_layer","asset":"textures/top.png"},
            {"op":"set_layer_blend","index":1,"blend":"multiply"},
            {"op":"set_layer_mask","index":1,"mask":{"kind":{"type":"brush","strokes":[{"points":[[0.2,0.5],[0.8,0.5]],"radius":0.25,"softness":0.1}]}}},
            {"op":"add_group","name":"FX"},
            {"op":"assign_layer_to_group","layer":1,"group":0},
            {"op":"set_group_opacity","index":0,"opacity":0.7},
            {"op":"add_effect","layer":0,"effect":{"type":"grain","amount":0.05}},
            {"op":"set_effect_param","layer":0,"effect":0,"param":0,"value":0.04},
            {"op":"set_brush","radius":0.2,"softness":0.5,"eraser":false},
            {"op":"undo"},
            {"op":"redo"}
        ]"#,
    )
    .unwrap();
    let output = run_cli(&[
        "--root",
        root.to_str().unwrap(),
        "--asset",
        "textures/base.png",
        "--ops",
        ops_path.to_str().unwrap(),
        "--out",
        state_path.to_str().unwrap(),
        "--bake",
        bake_path.to_str().unwrap(),
    ]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("OK ops=11"), "stdout: {stdout}");
    let json = fs::read_to_string(&state_path).unwrap();
    let doc = EditorStateDoc::from_json(&json).unwrap();
    let library = ImageLibrary::scan(&root).unwrap();
    doc.validate(Some(&library)).unwrap();
    assert_eq!(doc.layers.len(), 2);
    assert_eq!(doc.layers[1].asset, "textures/top.png");
    assert_eq!(doc.layers[1].group, Some(0));
    assert!(matches!(doc.layers[1].mask.kind, MaskKind::Brush { .. }));
    assert_eq!(doc.groups.len(), 1);
    assert_eq!(doc.layers[0].edits.effects.len(), 1);
    assert!((doc.brush.radius - 0.2).abs() < 1e-6);
    let baked = RgbaImage::from_png_file(&bake_path).unwrap();
    assert_eq!((baked.width, baked.height), (16, 16));
    assert!(baked.pixel(8, 8)[3] > 0);
    // Undo/redo in the op sequence left the brush setting applied.
    assert!(!doc.brush.eraser);
    let _ = fs::remove_dir_all(root);
}

#[test]
fn cli_prints_json_dry_run_and_rejects_invalid_ops() {
    let root = temp_root();
    let output = run_cli(&[
        "--root",
        root.to_str().unwrap(),
        "--asset",
        "textures/base.png",
        "--op",
        r#"{"op":"add_effect","layer":0,"effect":{"type":"contrast","amount":1.2}}"#,
        "--op",
        r#"{"op":"set_crop","layer":0,"crop":{"x":0.25,"y":0.25,"width":0.5,"height":0.5}}"#,
    ]);
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    let doc = EditorStateDoc::from_json(&stdout).expect("stdout is state JSON");
    assert_eq!(doc.layers[0].edits.effects.len(), 1);
    assert_eq!(doc.layers[0].edits.crop.width, 0.5);

    // Dry-run performs validation/bake but writes no files.
    let dry_png = root.join("dry.png");
    let dry_state = root.join("dry.json");
    let output = run_cli(&[
        "--root",
        root.to_str().unwrap(),
        "--state",
        root.join("state.json").to_str().unwrap_or("state.json"),
    ]);
    assert!(!output.status.success(), "missing state file must fail");
    fs::write(root.join("state.json"), stdout.as_bytes()).unwrap();
    let output = run_cli(&[
        "--root",
        root.to_str().unwrap(),
        "--state",
        root.join("state.json").to_str().unwrap(),
        "--op",
        r#"{"op":"set_layer_opacity","index":0,"opacity":0.5}"#,
        "--out",
        dry_state.to_str().unwrap(),
        "--bake",
        dry_png.to_str().unwrap(),
        "--dry-run",
    ]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("DRY RUN ok"));
    assert!(!dry_png.exists() && !dry_state.exists());

    // Invalid asset and invalid op tag fail with a non-zero exit code.
    let output = run_cli(&[
        "--root",
        root.to_str().unwrap(),
        "--asset",
        "textures/base.png",
        "--op",
        r#"{"op":"add_layer","asset":"textures/missing.png"}"#,
    ]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not found"));
    let output = run_cli(&["--root", root.to_str().unwrap(), "--op", "{bad json"]);
    assert!(!output.status.success());
    // Help text documents the schema and exits successfully.
    let output = run_cli(&["--help"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("trit-media-editor 1"));
    assert!(String::from_utf8_lossy(&output.stdout).contains("set_layer_mask"));
    let _ = fs::remove_dir_all(root);
}
