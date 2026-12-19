//! Registry and end-to-end `trit_cook::cook` tests for the LSSMJ importers.
//!
//! Every test writes only below a unique `D:/tmp/trit-cook-lssmj-*` directory
//! that is removed when the test's [`TempDir`] guard drops.

mod common;

use std::fs;
use std::path::PathBuf;

use lssmj_assets::{ImageAsset, ModelAsset};
use trit_cook::{
    AssetDatabase, AssetGuid, ChangeSet, CookCache, CookError, CookManifest, ImporterId,
    ImporterRegistry, SourceRecord, cook, detect_changes,
};
use trit_cook_lssmj::{
    GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_IMPORTER_NAME, GLB_IMPORTER_VERSION, GLB_META_LABEL,
    GLB_SOURCE_LABEL, GlbImporter, PNG_IMPORTER_NAME, PNG_IMPORTER_VERSION, PNG_META_LABEL,
    PNG_RGBA8_LABEL, PngImporter, decode_cooked_image, lssmj_registry, register_lssmj_importers,
};

use common::{TempDir, expected_model_meta, expected_png_meta, read_fixture};

const PNG_GUID_HEX: &str = "11111111111111111111111111111111";
const GLB_GUID_HEX: &str = "22222222222222222222222222222222";
const PNG_RELATIVE_PATH: &str = "textures/white.png";
const GLB_RELATIVE_PATH: &str = "models/crystal_sentinel.glb";

/// A temporary source root with both fixtures, a database, a registry and a cache.
struct PipelineFixture {
    _temp: TempDir,
    root: PathBuf,
    db: AssetDatabase,
    registry: ImporterRegistry,
    cache: CookCache,
    png_guid: AssetGuid,
    glb_guid: AssetGuid,
    png_source: Vec<u8>,
    glb_source: Vec<u8>,
}

fn importer_id(name: &str) -> ImporterId {
    ImporterId::new(name).expect("valid importer id")
}

fn setup_pipeline(label: &str) -> PipelineFixture {
    let temp = TempDir::new(label);
    let root = temp.path().join("sources");
    let cache_dir = temp.path().join("cache");
    fs::create_dir_all(root.join("textures")).expect("create textures directory");
    fs::create_dir_all(root.join("models")).expect("create models directory");

    let png_source = read_fixture(PNG_RELATIVE_PATH);
    let glb_source = read_fixture(GLB_RELATIVE_PATH);
    fs::write(root.join(PNG_RELATIVE_PATH), &png_source).expect("copy png fixture");
    fs::write(root.join(GLB_RELATIVE_PATH), &glb_source).expect("copy glb fixture");

    let png_guid = AssetGuid::from_hex(PNG_GUID_HEX).expect("valid png guid");
    let glb_guid = AssetGuid::from_hex(GLB_GUID_HEX).expect("valid glb guid");
    assert!(
        png_guid < glb_guid,
        "tests assume the png cooks before the glb"
    );

    let mut db = AssetDatabase::new();
    db.register(SourceRecord::new(
        png_guid,
        PNG_RELATIVE_PATH,
        importer_id(PNG_IMPORTER_NAME),
    ))
    .expect("register png record");
    db.register(
        SourceRecord::new(glb_guid, GLB_RELATIVE_PATH, importer_id(GLB_IMPORTER_NAME))
            .with_setting(GLB_FORMAT_SETTING, GLB_FORMAT_GLB),
    )
    .expect("register glb record");

    let registry = lssmj_registry().expect("build lssmj registry");
    let cache = CookCache::open(&cache_dir).expect("open cook cache");

    PipelineFixture {
        _temp: temp,
        root,
        db,
        registry,
        cache,
        png_guid,
        glb_guid,
        png_source,
        glb_source,
    }
}

/// Reads a verified artifact from the cache via its manifest hash.
fn cached_artifact(
    cache: &CookCache,
    manifest: &CookManifest,
    guid: AssetGuid,
    label: &str,
) -> Vec<u8> {
    let entry = manifest
        .get(guid)
        .unwrap_or_else(|| panic!("missing manifest entry for {guid}"));
    let artifact = entry
        .artifacts
        .iter()
        .find(|artifact| artifact.label == label)
        .unwrap_or_else(|| panic!("missing artifact {label:?} for {guid}"));
    cache
        .get(&artifact.hash)
        .expect("verified cache read")
        .unwrap_or_else(|| panic!("cached artifact {label:?} for {guid} is missing"))
}

#[test]
fn registry_registers_both_importers_and_rejects_duplicates() {
    let registry = lssmj_registry().expect("lssmj registry");
    assert_eq!(registry.len(), 2);
    assert_eq!(registry.names(), vec!["image.png", "model.glb"]);
    let png = registry.get(PNG_IMPORTER_NAME).expect("png importer");
    assert_eq!(png.name(), PNG_IMPORTER_NAME);
    assert_eq!(png.version(), PNG_IMPORTER_VERSION);
    let glb = registry.get(GLB_IMPORTER_NAME).expect("glb importer");
    assert_eq!(glb.name(), GLB_IMPORTER_NAME);
    assert_eq!(glb.version(), GLB_IMPORTER_VERSION);
    assert!(registry.get("image.gltf").is_none());

    let mut manual = ImporterRegistry::new();
    register_lssmj_importers(&mut manual).expect("register into empty registry");
    assert_eq!(manual.names(), vec!["image.png", "model.glb"]);

    // Registering again on a fully populated registry fails and changes nothing.
    let error = register_lssmj_importers(&mut manual).expect_err("duplicate registration");
    assert_eq!(
        error,
        CookError::DuplicateImporter {
            name: PNG_IMPORTER_NAME.to_string(),
        }
    );
    assert_eq!(manual.names(), vec!["image.png", "model.glb"]);

    // A pre-existing `model.glb` conflicts before anything is registered.
    let mut glb_only = ImporterRegistry::new();
    glb_only
        .register(Box::new(GlbImporter::new()))
        .expect("register glb");
    let error = register_lssmj_importers(&mut glb_only).expect_err("conflict on model.glb");
    assert_eq!(
        error,
        CookError::DuplicateImporter {
            name: GLB_IMPORTER_NAME.to_string(),
        }
    );
    assert_eq!(glb_only.names(), vec!["model.glb"]);
    assert!(glb_only.get(PNG_IMPORTER_NAME).is_none());

    // A pre-existing `image.png` conflicts on the first name as well.
    let mut png_only = ImporterRegistry::new();
    png_only
        .register(Box::new(PngImporter::new()))
        .expect("register png");
    let error = register_lssmj_importers(&mut png_only).expect_err("conflict on image.png");
    assert_eq!(
        error,
        CookError::DuplicateImporter {
            name: PNG_IMPORTER_NAME.to_string(),
        }
    );
    assert_eq!(png_only.names(), vec!["image.png"]);
}

#[test]
fn cook_end_to_end_produces_and_caches_expected_artifacts() {
    let fixture = setup_pipeline("cook-e2e");
    let report = cook(
        &fixture.root,
        &fixture.db,
        &fixture.registry,
        &fixture.cache,
        None,
    )
    .expect("cook succeeds");

    assert_eq!(report.cooked, vec![fixture.png_guid, fixture.glb_guid]);
    assert!(report.reused.is_empty());
    assert_eq!(report.artifacts_written, 4);
    assert_eq!(report.manifest.len(), 2);

    let png_entry = report
        .manifest
        .get(fixture.png_guid)
        .expect("png manifest entry");
    assert_eq!(png_entry.importer.as_str(), PNG_IMPORTER_NAME);
    assert_eq!(png_entry.importer_version, PNG_IMPORTER_VERSION);
    let png_labels: Vec<&str> = png_entry
        .artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect();
    assert_eq!(png_labels, vec!["meta", "rgba8"]);

    let glb_entry = report
        .manifest
        .get(fixture.glb_guid)
        .expect("glb manifest entry");
    assert_eq!(glb_entry.importer.as_str(), GLB_IMPORTER_NAME);
    assert_eq!(glb_entry.importer_version, GLB_IMPORTER_VERSION);
    let glb_labels: Vec<&str> = glb_entry
        .artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect();
    assert_eq!(glb_labels, vec!["glb", "meta"]);

    let recorded_total: u64 = png_entry
        .artifacts
        .iter()
        .chain(glb_entry.artifacts.iter())
        .map(|artifact| artifact.bytes)
        .sum();
    assert_eq!(report.bytes_written, recorded_total);

    // PNG artifacts read back from the cache decode and match the direct LSSMJ decode.
    let png_rgba = cached_artifact(
        &fixture.cache,
        &report.manifest,
        fixture.png_guid,
        PNG_RGBA8_LABEL,
    );
    let png_meta = cached_artifact(
        &fixture.cache,
        &report.manifest,
        fixture.png_guid,
        PNG_META_LABEL,
    );
    let direct_image = ImageAsset::from_png(&fixture.png_source).expect("direct png decode");
    let cooked = decode_cooked_image(&png_rgba).expect("cooked png decodes");
    assert_eq!(
        (cooked.width, cooked.height),
        (direct_image.width, direct_image.height)
    );
    assert_eq!((cooked.width, cooked.height), (8, 8));
    assert_eq!(cooked.rgba8, direct_image.rgba8);
    assert_eq!(
        std::str::from_utf8(&png_meta).expect("png meta is UTF-8"),
        expected_png_meta(cooked.width, cooked.height, png_rgba.len())
    );
    assert_eq!(png_entry.artifacts[0].bytes, png_meta.len() as u64);
    assert_eq!(png_entry.artifacts[1].bytes, png_rgba.len() as u64);

    // GLB artifacts: validated source bytes verbatim plus matching metadata.
    let glb_bytes = cached_artifact(
        &fixture.cache,
        &report.manifest,
        fixture.glb_guid,
        GLB_SOURCE_LABEL,
    );
    let glb_meta = cached_artifact(
        &fixture.cache,
        &report.manifest,
        fixture.glb_guid,
        GLB_META_LABEL,
    );
    assert_eq!(glb_bytes, fixture.glb_source);
    let direct_model = ModelAsset::from_glb(&fixture.glb_source).expect("direct glb decode");
    assert_eq!(
        std::str::from_utf8(&glb_meta).expect("glb meta is UTF-8"),
        expected_model_meta(&direct_model)
    );
    let reparsed = ModelAsset::from_glb(&glb_bytes).expect("cached glb artifact re-parses");
    assert_eq!(reparsed.vertices().len(), direct_model.vertices().len());
    assert_eq!(reparsed.indices(), direct_model.indices());
}

#[test]
fn second_cook_reuses_everything_and_detects_a_modified_png() {
    let fixture = setup_pipeline("cook-reuse");
    let first = cook(
        &fixture.root,
        &fixture.db,
        &fixture.registry,
        &fixture.cache,
        None,
    )
    .expect("first cook");
    assert_eq!(first.cooked, vec![fixture.png_guid, fixture.glb_guid]);
    assert!(first.reused.is_empty());

    // Second run with the previous manifest re-cooks nothing.
    let second = cook(
        &fixture.root,
        &fixture.db,
        &fixture.registry,
        &fixture.cache,
        Some(&first.manifest),
    )
    .expect("second cook");
    assert!(second.cooked.is_empty(), "second run must not re-cook");
    assert_eq!(second.reused, vec![fixture.png_guid, fixture.glb_guid]);
    assert_eq!(second.artifacts_written, 0);
    assert_eq!(second.bytes_written, 0);
    assert_eq!(second.manifest, first.manifest);

    // Nothing changed on disk.
    let changes = detect_changes(&fixture.root, &fixture.db, &first.manifest)
        .expect("detect changes on unchanged sources");
    assert_eq!(changes, ChangeSet::default());

    // Replace the PNG source with another valid PNG fixture (128x128 floor.png).
    let replacement = read_fixture("textures/floor.png");
    fs::write(fixture.root.join(PNG_RELATIVE_PATH), &replacement).expect("overwrite png source");

    let changes = detect_changes(&fixture.root, &fixture.db, &first.manifest)
        .expect("detect changes after png modification");
    assert!(changes.added.is_empty());
    assert_eq!(changes.modified, vec![fixture.png_guid]);
    assert!(changes.removed.is_empty());
    assert_eq!(changes.affected, vec![fixture.png_guid]);

    // Third run re-cooks only the PNG; the GLB stays reused.
    let third = cook(
        &fixture.root,
        &fixture.db,
        &fixture.registry,
        &fixture.cache,
        Some(&first.manifest),
    )
    .expect("third cook");
    assert_eq!(third.cooked, vec![fixture.png_guid]);
    assert_eq!(third.reused, vec![fixture.glb_guid]);
    assert_eq!(third.artifacts_written, 2);
    assert_eq!(
        third.manifest.get(fixture.glb_guid),
        first.manifest.get(fixture.glb_guid)
    );
    assert_ne!(
        third.manifest.get(fixture.png_guid),
        first.manifest.get(fixture.png_guid)
    );

    let new_rgba = cached_artifact(
        &fixture.cache,
        &third.manifest,
        fixture.png_guid,
        PNG_RGBA8_LABEL,
    );
    let new_meta = cached_artifact(
        &fixture.cache,
        &third.manifest,
        fixture.png_guid,
        PNG_META_LABEL,
    );
    let floor = ImageAsset::from_png(&replacement).expect("floor fixture decodes");
    let cooked = decode_cooked_image(&new_rgba).expect("cooked floor payload decodes");
    assert_eq!((cooked.width, cooked.height), (128, 128));
    assert_eq!(cooked.rgba8, floor.rgba8);
    assert_eq!(
        std::str::from_utf8(&new_meta).expect("meta is UTF-8"),
        expected_png_meta(128, 128, new_rgba.len())
    );
}

#[test]
fn cook_wraps_importer_failures_for_invalid_sources() {
    let fixture = setup_pipeline("cook-invalid");
    fs::write(fixture.root.join(GLB_RELATIVE_PATH), b"not a glb")
        .expect("write corrupt glb source");

    let error = cook(
        &fixture.root,
        &fixture.db,
        &fixture.registry,
        &fixture.cache,
        None,
    )
    .expect_err("cook must fail for a corrupt GLB source");
    match error {
        CookError::Importer {
            asset,
            importer,
            message,
        } => {
            assert_eq!(asset, fixture.glb_guid);
            assert_eq!(importer.as_str(), GLB_IMPORTER_NAME);
            assert!(message.contains("GLB"), "message: {message}");
            assert!(message.contains("invalid glb"), "message: {message}");
        }
        other => panic!("expected CookError::Importer, got {other:?}"),
    }
}
