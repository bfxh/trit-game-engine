//! Integration tests for the `trit-cook-lssmj-importer` `TRITIMP1` helper
//! binary, the external importer specs/registration helpers and the unified
//! `trit-cook` CLI (`trit_assets::cli::run`) driving the helper.
//!
//! Every test writes only below a unique `D:/tmp/trit-cook-lssmj-*` directory
//! that is removed when the test's `TempDir` guard drops.

mod common;

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use lssmj_assets::{ImageAsset, ModelAsset, ModelId, TextureId};
use trit_assets::cli::{CliError, run};
use trit_assets::external::{
    ExternalImportRequest, ExternalImportResponse, decode_import_response, encode_import_request,
};
use trit_assets::{ProjectAsset, ProjectConfig};
use trit_cook::{CookError, ImportInput, Importer, ImporterRegistry};
use trit_cook_lssmj::{
    GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_IMPORTER_NAME, GLB_MODEL_ID_SETTING, GlbImporter,
    LssmjAssetLoader, PNG_IMPORTER_NAME, PNG_IMPORTER_VERSION, PNG_TEXTURE_ID_SETTING, PngImporter,
    lssmj_external_importer_specs, register_lssmj_external_importers, register_lssmj_importers,
};

use common::{
    CRYSTAL_GUID_HEX, CRYSTAL_TEXTURE_ID, FIXTURE_MATERIAL_IDS, FLOOR_GUID_HEX, FLOOR_TEXTURE_ID,
    MANIFEST_GUID_HEX, MODEL_GUID_HEX, MODEL_ID, STONE_GUID_HEX, STONE_TEXTURE_ID, TempDir, guid,
    importer_id, read_fixture, settings, test_guid,
};

/// Path of the compiled `trit-cook-lssmj-importer` helper binary.
const HELPER: &str = env!("CARGO_BIN_EXE_trit-cook-lssmj-importer");

/// Spawns the helper with `args`, writes `stdin` and collects its output.
fn run_helper_args(args: &[&str], stdin: &[u8]) -> Output {
    let mut child = Command::new(HELPER)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn helper");
    {
        let mut pipe = child.stdin.take().expect("helper stdin pipe");
        // A helper that rejects its arguments exits before reading stdin;
        // ignore the resulting broken pipe.
        let _ = pipe.write_all(stdin);
    }
    child.wait_with_output().expect("wait for helper")
}

/// Encodes `request`, runs the helper invoked as `invoked` and decodes the
/// response. Asserts exit code `0` and empty stderr.
fn run_protocol(invoked: &str, request: &ExternalImportRequest) -> ExternalImportResponse {
    let bytes = encode_import_request(request).expect("encode request");
    let output = run_helper_args(&[invoked], &bytes);
    assert_eq!(
        output.status.code(),
        Some(0),
        "helper must exit 0; stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    decode_import_response(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "decode helper response: {error}; helper={HELPER}; len={}; head={:?}; stderr={:?}",
            output.stdout.len(),
            &output.stdout[..output.stdout.len().min(100)],
            String::from_utf8_lossy(&output.stderr)
        )
    })
}

/// Direct PNG import for the same input as `request`.
fn direct_png(request: &ExternalImportRequest) -> trit_cook::ImportOutput {
    PngImporter::new()
        .import(&ImportInput {
            guid: request.guid,
            path: &request.path,
            settings: &request.settings,
            source: &request.source,
        })
        .expect("direct PNG import")
}

/// Direct GLB import for the same input as `request`.
fn direct_glb(request: &ExternalImportRequest) -> trit_cook::ImportOutput {
    GlbImporter::new()
        .import(&ImportInput {
            guid: request.guid,
            path: &request.path,
            settings: &request.settings,
            source: &request.source,
        })
        .expect("direct GLB import")
}

/// A temporary external-importer project (`trit-cook-project 1` file, copied
/// `50-app/assets` fixtures and a relative `cache/manifest.txt` layout).
struct ExternalProject {
    _temp: TempDir,
    project_file: PathBuf,
    cache_dir: PathBuf,
    manifest_path: PathBuf,
}

/// Writes the five-asset fixture project below a unique `D:/tmp` directory.
fn external_project(label: &str) -> ExternalProject {
    let temp = TempDir::new(label);
    let proj_dir = temp.path().join("proj");
    let assets_root = proj_dir.join("assets");
    let cache_dir = proj_dir.join("cache");
    let manifest_path = cache_dir.join("manifest.txt");
    let project_file = proj_dir.join("project.trit");
    for relative in [
        "textures/floor.png",
        "textures/stone.png",
        "textures/crystal.png",
        "models/crystal_sentinel.glb",
        "assets.json",
    ] {
        let target = assets_root.join(relative);
        fs::create_dir_all(target.parent().expect("fixture parent"))
            .expect("create fixture source directory");
        fs::write(&target, read_fixture(relative)).expect("copy fixture source");
    }

    let assets = vec![
        ProjectAsset::new(
            guid(FLOOR_GUID_HEX),
            importer_id(PNG_IMPORTER_NAME),
            "textures/floor.png",
        )
        .with_setting(PNG_TEXTURE_ID_SETTING, FLOOR_TEXTURE_ID.to_string()),
        ProjectAsset::new(
            guid(STONE_GUID_HEX),
            importer_id(PNG_IMPORTER_NAME),
            "textures/stone.png",
        )
        .with_setting(PNG_TEXTURE_ID_SETTING, STONE_TEXTURE_ID.to_string()),
        ProjectAsset::new(
            guid(CRYSTAL_GUID_HEX),
            importer_id(PNG_IMPORTER_NAME),
            "textures/crystal.png",
        )
        .with_setting(PNG_TEXTURE_ID_SETTING, CRYSTAL_TEXTURE_ID.to_string()),
        ProjectAsset::new(
            guid(MODEL_GUID_HEX),
            importer_id(GLB_IMPORTER_NAME),
            "models/crystal_sentinel.glb",
        )
        .with_setting(GLB_FORMAT_SETTING, GLB_FORMAT_GLB)
        .with_setting(GLB_MODEL_ID_SETTING, MODEL_ID.to_string()),
        ProjectAsset::new(
            guid(MANIFEST_GUID_HEX),
            importer_id("material-manifest"),
            "assets.json",
        ),
    ];
    let config = ProjectConfig::new("assets", "cache/manifest.txt", "cache", assets)
        .expect("valid external project config");
    config.save(&project_file).expect("save project file");
    ExternalProject {
        _temp: temp,
        project_file,
        cache_dir,
        manifest_path,
    }
}

/// Builds `--external-importer image.png=<helper>` and
/// `--external-importer model.glb=<helper>` arguments for `subcommand`.
fn cli_args(project: &ExternalProject, subcommand: &[&str], extra: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = subcommand.iter().map(|arg| (*arg).to_string()).collect();
    args.push("--project".to_string());
    args.push(project.project_file.display().to_string());
    for extra in extra {
        args.push((*extra).to_string());
    }
    args.push("--external-importer".to_string());
    args.push(format!("{PNG_IMPORTER_NAME}={HELPER}"));
    args.push("--external-importer".to_string());
    args.push(format!("{GLB_IMPORTER_NAME}={HELPER}"));
    args
}

#[test]
fn helper_png_import_matches_direct_importer() {
    let request = ExternalImportRequest {
        guid: test_guid(0x11),
        importer: PNG_IMPORTER_NAME.to_string(),
        path: "textures/floor.png".to_string(),
        settings: settings(&[(
            PNG_TEXTURE_ID_SETTING,
            FLOOR_TEXTURE_ID.to_string().as_str(),
        )]),
        source: read_fixture("textures/floor.png"),
    };
    let response = run_protocol(PNG_IMPORTER_NAME, &request);
    let direct = direct_png(&request);
    assert_eq!(
        response,
        ExternalImportResponse::Ok {
            artifacts: direct.artifacts.clone(),
        }
    );
    assert!(!direct.artifacts.is_empty());

    // The helper is deterministic: equal requests give byte-identical output.
    let encoded = encode_import_request(&request).expect("encode");
    let first = run_helper_args(&[PNG_IMPORTER_NAME], &encoded);
    let second = run_helper_args(&[PNG_IMPORTER_NAME], &encoded);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(second.status.code(), Some(0));
    assert_eq!(first.stdout, second.stdout);
    assert_eq!(first.stderr, second.stderr);
    assert!(first.stderr.is_empty());

    // Without a texture_id setting the artifacts also match the direct
    // importer byte for byte.
    let request = ExternalImportRequest {
        guid: test_guid(0x12),
        importer: PNG_IMPORTER_NAME.to_string(),
        path: "textures/white.png".to_string(),
        settings: settings(&[]),
        source: read_fixture("textures/white.png"),
    };
    let response = run_protocol(PNG_IMPORTER_NAME, &request);
    let direct = direct_png(&request);
    assert_eq!(
        response,
        ExternalImportResponse::Ok {
            artifacts: direct.artifacts,
        }
    );
}

#[test]
fn helper_glb_import_matches_direct_importer() {
    let request = ExternalImportRequest {
        guid: test_guid(0x22),
        importer: GLB_IMPORTER_NAME.to_string(),
        path: "models/crystal_sentinel.glb".to_string(),
        settings: settings(&[
            (GLB_FORMAT_SETTING, GLB_FORMAT_GLB),
            (GLB_MODEL_ID_SETTING, MODEL_ID.to_string().as_str()),
        ]),
        source: read_fixture("models/crystal_sentinel.glb"),
    };
    let response = run_protocol(GLB_IMPORTER_NAME, &request);
    let direct = direct_glb(&request);
    assert_eq!(
        response,
        ExternalImportResponse::Ok {
            artifacts: direct.artifacts.clone(),
        }
    );
    assert!(!direct.artifacts.is_empty());

    // Deterministic bytes again.
    let encoded = encode_import_request(&request).expect("encode");
    let first = run_helper_args(&[GLB_IMPORTER_NAME], &encoded);
    let second = run_helper_args(&[GLB_IMPORTER_NAME], &encoded);
    assert_eq!(first.status.code(), Some(0));
    assert_eq!(first.stdout, second.stdout);
    assert!(first.stderr.is_empty());
}

#[test]
fn helper_returns_error_response_for_importer_failures() {
    // Invalid PNG source.
    let bad_png = ExternalImportRequest {
        guid: test_guid(0x31),
        importer: PNG_IMPORTER_NAME.to_string(),
        path: "textures/bad.png".to_string(),
        settings: settings(&[(PNG_TEXTURE_ID_SETTING, "1")]),
        source: b"not a png".to_vec(),
    };
    let expected = PngImporter::new()
        .import(&ImportInput {
            guid: bad_png.guid,
            path: &bad_png.path,
            settings: &bad_png.settings,
            source: &bad_png.source,
        })
        .expect_err("bad png fails directly")
        .to_string();
    match run_protocol(PNG_IMPORTER_NAME, &bad_png) {
        ExternalImportResponse::Error { message } => assert_eq!(message, expected),
        other => panic!("expected Error response, got {other:?}"),
    }

    // Invalid texture_id setting on a valid PNG source.
    let bad_setting = ExternalImportRequest {
        guid: test_guid(0x32),
        importer: PNG_IMPORTER_NAME.to_string(),
        path: "textures/floor.png".to_string(),
        settings: settings(&[(PNG_TEXTURE_ID_SETTING, "not-a-number")]),
        source: read_fixture("textures/floor.png"),
    };
    let expected = PngImporter::new()
        .import(&ImportInput {
            guid: bad_setting.guid,
            path: &bad_setting.path,
            settings: &bad_setting.settings,
            source: &bad_setting.source,
        })
        .expect_err("invalid texture_id fails directly")
        .to_string();
    match run_protocol(PNG_IMPORTER_NAME, &bad_setting) {
        ExternalImportResponse::Error { message } => assert_eq!(message, expected),
        other => panic!("expected Error response, got {other:?}"),
    }

    // Invalid GLB source.
    let bad_glb = ExternalImportRequest {
        guid: test_guid(0x33),
        importer: GLB_IMPORTER_NAME.to_string(),
        path: "models/bad.glb".to_string(),
        settings: settings(&[
            (GLB_FORMAT_SETTING, GLB_FORMAT_GLB),
            (GLB_MODEL_ID_SETTING, "1"),
        ]),
        source: b"not a glb".to_vec(),
    };
    let expected = GlbImporter::new()
        .import(&ImportInput {
            guid: bad_glb.guid,
            path: &bad_glb.path,
            settings: &bad_glb.settings,
            source: &bad_glb.source,
        })
        .expect_err("bad glb fails directly")
        .to_string();
    match run_protocol(GLB_IMPORTER_NAME, &bad_glb) {
        ExternalImportResponse::Error { message } => assert_eq!(message, expected),
        other => panic!("expected Error response, got {other:?}"),
    }
}

#[test]
fn helper_answers_malformed_requests_with_error_response_and_exit_zero() {
    let valid_request = ExternalImportRequest {
        guid: test_guid(0x41),
        importer: PNG_IMPORTER_NAME.to_string(),
        path: "textures/floor.png".to_string(),
        settings: settings(&[(PNG_TEXTURE_ID_SETTING, "1")]),
        source: read_fixture("textures/floor.png"),
    };
    let valid = encode_import_request(&valid_request).expect("encode valid request");
    let truncated = &valid[..valid.len() / 2];
    let bad_version = {
        let mut bytes = valid.clone();
        bytes[9..13].copy_from_slice(&99u32.to_le_bytes());
        bytes
    };
    let trailing = {
        let mut bytes = valid.clone();
        bytes.push(0);
        bytes
    };
    let cases: Vec<&[u8]> = vec![
        b"",
        b"garbage",
        b"TRITIMP1\0\x01\x00\x00\x00",
        truncated,
        &bad_version,
        &trailing,
    ];
    for stdin in cases {
        let output = run_helper_args(&[PNG_IMPORTER_NAME], stdin);
        assert_eq!(
            output.status.code(),
            Some(0),
            "malformed request must still exit 0; stderr={}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            output.stderr.is_empty(),
            "unexpected stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        match decode_import_response(&output.stdout).expect("decode error response") {
            ExternalImportResponse::Error { message } => {
                assert!(message.starts_with("invalid request:"), "{message}");
            }
            other => panic!("expected Error response, got {other:?}"),
        }
    }
}

#[test]
fn helper_reports_name_mismatch_and_unknown_importer() {
    // Request says `image.png`, helper invoked as `model.glb`.
    let png_request = ExternalImportRequest {
        guid: test_guid(0x51),
        importer: PNG_IMPORTER_NAME.to_string(),
        path: "textures/floor.png".to_string(),
        settings: settings(&[(PNG_TEXTURE_ID_SETTING, "1")]),
        source: read_fixture("textures/floor.png"),
    };
    match run_protocol(GLB_IMPORTER_NAME, &png_request) {
        ExternalImportResponse::Error { message } => {
            assert!(message.contains("mismatch"), "{message}");
            assert!(message.contains(PNG_IMPORTER_NAME), "{message}");
            assert!(message.contains(GLB_IMPORTER_NAME), "{message}");
        }
        other => panic!("expected Error response, got {other:?}"),
    }

    // Well-formed request for an importer the helper does not implement.
    let unknown_request = ExternalImportRequest {
        guid: test_guid(0x52),
        importer: "other.importer".to_string(),
        path: "misc/file.bin".to_string(),
        settings: settings(&[]),
        source: b"data".to_vec(),
    };
    match run_protocol("other.importer", &unknown_request) {
        ExternalImportResponse::Error { message } => {
            assert!(message.contains("unknown LSSMJ importer"), "{message}");
            assert!(message.contains("other.importer"), "{message}");
        }
        other => panic!("expected Error response, got {other:?}"),
    }
}

#[test]
fn helper_exits_with_code_two_on_wrong_argument_count() {
    for args in [&[][..], &[PNG_IMPORTER_NAME, "extra"][..]] {
        let output = run_helper_args(args, b"");
        assert_eq!(output.status.code(), Some(2));
        assert!(output.stdout.is_empty());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stderr.contains("usage: trit-cook-lssmj-importer"),
            "stderr: {stderr}"
        );
    }
}

#[test]
fn external_importer_specs_and_registration_helpers_work() {
    let helper_path = PathBuf::from(HELPER);
    let specs = lssmj_external_importer_specs(helper_path.clone());
    assert_eq!(
        specs,
        vec![
            (PNG_IMPORTER_NAME.to_string(), helper_path.clone()),
            (GLB_IMPORTER_NAME.to_string(), helper_path.clone()),
        ]
    );
    let other = PathBuf::from("D:/tmp/other-helper.exe");
    assert_eq!(
        lssmj_external_importer_specs(other.clone()),
        vec![
            (PNG_IMPORTER_NAME.to_string(), other.clone()),
            (GLB_IMPORTER_NAME.to_string(), other),
        ]
    );

    // Fresh registry: both external importers are registered.
    let mut registry = ImporterRegistry::new();
    register_lssmj_external_importers(&mut registry, helper_path.clone())
        .expect("register external helpers");
    assert_eq!(registry.len(), 2);
    assert_eq!(registry.names(), vec![PNG_IMPORTER_NAME, GLB_IMPORTER_NAME]);
    assert_eq!(
        registry.get(PNG_IMPORTER_NAME).expect("png").name(),
        PNG_IMPORTER_NAME
    );
    assert_eq!(
        registry.get(GLB_IMPORTER_NAME).expect("glb").name(),
        GLB_IMPORTER_NAME
    );
    assert_eq!(
        registry.get(PNG_IMPORTER_NAME).expect("png").version(),
        trit_assets::external::EXTERNAL_IMPORTER_VERSION
    );

    // The registered external PNG importer imports through the helper exactly
    // like the direct LSSMJ importer.
    let request_settings = settings(&[(PNG_TEXTURE_ID_SETTING, "1")]);
    let source = read_fixture("textures/floor.png");
    let direct = PngImporter::new()
        .import(&ImportInput {
            guid: test_guid(0x61),
            path: "textures/floor.png",
            settings: &request_settings,
            source: &source,
        })
        .expect("direct png");
    let via_external = registry
        .get(PNG_IMPORTER_NAME)
        .expect("png")
        .import(&ImportInput {
            guid: test_guid(0x61),
            path: "textures/floor.png",
            settings: &request_settings,
            source: &source,
        })
        .expect("external png");
    assert_eq!(via_external.artifacts, direct.artifacts);

    // Registering again is rejected atomically.
    let err = register_lssmj_external_importers(&mut registry, helper_path.clone())
        .expect_err("duplicate registration");
    assert!(
        matches!(err, CookError::DuplicateImporter { ref name } if name == PNG_IMPORTER_NAME),
        "{err:?}"
    );
    assert_eq!(registry.len(), 2);

    // Conflict with already registered direct LSSMJ importers leaves the
    // registry untouched.
    let mut direct_registry = ImporterRegistry::new();
    register_lssmj_importers(&mut direct_registry).expect("register direct importers");
    let err = register_lssmj_external_importers(&mut direct_registry, helper_path.clone())
        .expect_err("conflict with direct importers");
    assert!(
        matches!(err, CookError::DuplicateImporter { ref name } if name == PNG_IMPORTER_NAME),
        "{err:?}"
    );
    assert_eq!(direct_registry.len(), 2);
    assert_eq!(
        direct_registry
            .get(PNG_IMPORTER_NAME)
            .expect("png")
            .version(),
        PNG_IMPORTER_VERSION
    );

    // An empty program path is rejected atomically.
    let mut empty_registry = ImporterRegistry::new();
    let err =
        register_lssmj_external_importers(&mut empty_registry, "").expect_err("empty program path");
    assert!(
        matches!(err, CookError::InvalidOption { name, .. } if name == "program"),
        "{err:?}"
    );
    assert_eq!(empty_registry.len(), 0);
}

#[test]
fn unified_cli_cook_and_watch_with_external_importers() {
    let project = external_project("ext-cli-e2e");

    let cook_args = cli_args(&project, &["cook"], &[]);
    let outcome = run(&cook_args).expect("cook with external importers");
    assert_eq!(outcome.exit_code, 0);
    let manifest_text = project.manifest_path.display().to_string();
    assert!(
        outcome.stdout.starts_with("cook: cooked=5 reused=0 "),
        "stdout: {}",
        outcome.stdout
    );
    assert!(
        outcome
            .stdout
            .replace('\\', "/")
            .ends_with(&format!(" manifest={}\n", manifest_text.replace('\\', "/"))),
        "stdout: {}",
        outcome.stdout
    );

    // Manifest and cache artifacts were produced and verify cleanly.
    let manifest = trit_cook::CookManifest::load(&project.manifest_path).expect("load manifest");
    assert_eq!(manifest.len(), 5);
    for guid in [
        guid(FLOOR_GUID_HEX),
        guid(STONE_GUID_HEX),
        guid(CRYSTAL_GUID_HEX),
        guid(MODEL_GUID_HEX),
        guid(MANIFEST_GUID_HEX),
    ] {
        assert!(
            manifest.get(guid).is_some(),
            "missing manifest entry {guid}"
        );
    }
    assert!(project.cache_dir.is_dir());

    // Loading the cooked manifest yields the same 3 textures / 1 model /
    // 10 materials LSSMJ library as the direct importers.
    let assets = LssmjAssetLoader::load_from_paths(&project.cache_dir, &project.manifest_path)
        .expect("load cooked assets");
    assert_eq!(assets.texture_count(), 3);
    assert_eq!(assets.model_count(), 1);
    assert_eq!(assets.material_count(), 10);
    assert_eq!(assets.texture_ids(), &[1, 2, 3]);
    assert_eq!(assets.model_ids(), &[1]);
    assert_eq!(assets.material_ids(), &FIXTURE_MATERIAL_IDS);
    assert_eq!(
        assets.source_guids(),
        &[
            guid(FLOOR_GUID_HEX),
            guid(STONE_GUID_HEX),
            guid(CRYSTAL_GUID_HEX),
            guid(MODEL_GUID_HEX),
            guid(MANIFEST_GUID_HEX),
        ]
    );
    let library = assets.library();
    assert!(library.validate().is_ok());
    assert_eq!(library.model_id_for_asset(10), Some(ModelId(1)));
    assert_eq!(library.model_id_for_asset(1), None);
    assert_eq!(library.material_ids(), FIXTURE_MATERIAL_IDS.to_vec());
    for (texture_id, relative) in [
        (1u64, "textures/floor.png"),
        (2, "textures/stone.png"),
        (3, "textures/crystal.png"),
    ] {
        let expected = ImageAsset::from_png(&read_fixture(relative)).expect("direct png");
        let actual = library
            .textures
            .get(TextureId(texture_id))
            .unwrap_or_else(|| panic!("texture {texture_id}"));
        assert_eq!(
            (actual.width, actual.height),
            (expected.width, expected.height)
        );
        assert_eq!(actual.rgba8, expected.rgba8, "texture {texture_id} pixels");
    }
    let expected_model =
        ModelAsset::from_glb(&read_fixture("models/crystal_sentinel.glb")).expect("direct model");
    let actual_model = library.models.get(ModelId(1)).expect("model 1");
    assert_eq!(
        actual_model.vertices().len(),
        expected_model.vertices().len()
    );
    assert_eq!(actual_model.indices().len(), expected_model.indices().len());
    assert_eq!(actual_model.is_skinned(), expected_model.is_skinned());

    let floor = guid(FLOOR_GUID_HEX);
    let stone = guid(STONE_GUID_HEX);
    let crystal = guid(CRYSTAL_GUID_HEX);
    let model = guid(MODEL_GUID_HEX);
    let material_manifest = guid(MANIFEST_GUID_HEX);
    assert_eq!(assets.texture_id_guid(1), Some(floor));
    assert_eq!(assets.model_id_guid(1), Some(model));
    assert_eq!(assets.material_guid(17), Some(material_manifest));
    assert_eq!(
        assets
            .asset_info(material_manifest)
            .expect("manifest info")
            .dependencies,
        vec![floor, stone, crystal, model]
    );

    // A second cook reuses every cached entry (the external importer protocol
    // version and outputs are deterministic).
    let second = run(&cook_args).expect("second cook");
    assert_eq!(second.exit_code, 0);
    assert_eq!(
        second.stdout.replace('\\', "/"),
        format!(
            "cook: cooked=0 reused=5 artifacts_written=0 bytes_written=0 manifest={}\n",
            manifest_text.replace('\\', "/")
        )
    );

    // Watch polls twice against the unchanged project.
    let watch_args = cli_args(&project, &["watch", "--polls", "2", "--sleep-ms", "0"], &[]);
    let watch = run(&watch_args).expect("watch with external importers");
    assert_eq!(watch.exit_code, 0);
    assert_eq!(
        watch.stdout,
        "watch: poll=1 no changes\nwatch: poll=2 no changes\n"
    );
}

#[test]
fn unified_cli_propagates_external_helper_spawn_failure() {
    let project = external_project("ext-cli-bad-helper");
    let missing_helper = project._temp.path().join("no-such-helper.exe");
    assert!(!missing_helper.exists());
    let args = vec![
        "cook".to_string(),
        "--project".to_string(),
        project.project_file.display().to_string(),
        "--external-importer".to_string(),
        format!("{PNG_IMPORTER_NAME}={}", missing_helper.display()),
        "--external-importer".to_string(),
        format!("{GLB_IMPORTER_NAME}={HELPER}"),
    ];
    let error = match run(&args) {
        Err(error) => error,
        Ok(outcome) => panic!("cook must fail with a missing helper, got {outcome:?}"),
    };
    match &error {
        CliError::Operation(message) => {
            assert_eq!(error.exit_code(), 1);
            assert!(
                message.contains("failed to spawn external importer program"),
                "message: {message}"
            );
            assert!(message.contains("no-such-helper.exe"), "message: {message}");
            assert!(message.contains(PNG_IMPORTER_NAME), "message: {message}");
        }
        other => panic!("expected CliError::Operation, got {other:?}"),
    }
    assert!(
        !project.manifest_path.exists(),
        "failed cook must not write a manifest"
    );
}
