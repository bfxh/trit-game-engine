//! End-to-end tests for loading cooked `trit-assets` artifacts into the LSSMJ
//! runtime `AssetLibrary`.
//!
//! Every test writes only below a unique `D:/tmp/trit-cook-lssmj-*` directory
//! that is removed when the test's [`TempDir`] guard drops.

mod common;

use std::fs;

use lssmj_assets::{AssetError, AssetManifest, ImageAsset, ModelAsset, ModelId, TextureId};
use trit_assets::RuntimeAssetLibrary;
use trit_cook::{
    Artifact, AssetDatabase, AssetGuid, CookCache, CookError, CookManifest, ImportInput,
    ImportOutput, Importer, ImporterRegistry, SourceRecord, cook,
};
use trit_cook_lssmj::{
    GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_MODEL_ID_LABEL, GLB_MODEL_ID_SETTING, GLB_SOURCE_LABEL,
    LssmjAssetLoader, LssmjLoadError, LssmjRuntimeAssets, MATERIAL_MANIFEST_LABEL,
    PNG_IMPORTER_NAME, PNG_RGBA8_LABEL, PNG_TEXTURE_ID_LABEL, PNG_TEXTURE_ID_SETTING,
    build_lssmj_assets, encode_cooked_image,
};

use common::{
    CRYSTAL_GUID_HEX, FIXTURE_MATERIAL_IDS, FLOOR_GUID_HEX, MANIFEST_GUID_HEX, MODEL_GUID_HEX,
    RuntimeProject, STONE_GUID_HEX, TempDir, combined_registry, guid, importer_id, read_fixture,
};

/// Test importer that replays a fixed artifact list for any source.
struct FixedArtifactsImporter {
    name: &'static str,
    artifacts: Vec<(&'static str, Vec<u8>)>,
}

impl FixedArtifactsImporter {
    fn new(name: &'static str, artifacts: &[(&'static str, &[u8])]) -> Self {
        Self {
            name,
            artifacts: artifacts
                .iter()
                .map(|(label, bytes)| (*label, bytes.to_vec()))
                .collect(),
        }
    }
}

impl Importer for FixedArtifactsImporter {
    fn name(&self) -> &str {
        self.name
    }

    fn version(&self) -> u32 {
        1
    }

    fn import(&self, _input: &ImportInput<'_>) -> Result<ImportOutput, CookError> {
        Ok(ImportOutput {
            artifacts: self
                .artifacts
                .iter()
                .map(|(label, bytes)| Artifact {
                    label: (*label).to_string(),
                    bytes: bytes.clone(),
                })
                .collect(),
        })
    }
}

/// Test importer producing a valid 1x1 cooked image whose `texture_id` comes
/// from the `texture_id` setting; used to exceed the texture library capacity.
struct SettingIdTextureImporter;

impl Importer for SettingIdTextureImporter {
    fn name(&self) -> &str {
        "test.setting-id-texture"
    }

    fn version(&self) -> u32 {
        1
    }

    fn import(&self, input: &ImportInput<'_>) -> Result<ImportOutput, CookError> {
        let id = input
            .settings
            .get(PNG_TEXTURE_ID_SETTING)
            .expect("texture_id setting");
        let payload = encode_cooked_image(1, 1, &[1, 2, 3, 4]).expect("encode 1x1");
        Ok(ImportOutput {
            artifacts: vec![
                Artifact {
                    label: PNG_RGBA8_LABEL.to_string(),
                    bytes: payload,
                },
                Artifact {
                    label: PNG_TEXTURE_ID_LABEL.to_string(),
                    bytes: format!("{id}\n").into_bytes(),
                },
            ],
        })
    }
}

/// Builds a source record with optional settings.
fn record(hex: &str, path: &str, importer: &str, pairs: &[(&str, &str)]) -> SourceRecord {
    let mut record = SourceRecord::new(guid(hex), path, importer_id(importer));
    for (key, value) in pairs {
        record = record.with_setting(*key, *value);
    }
    record
}

/// Writes `files` into a unique `D:/tmp` source root, registers `records`,
/// cooks them with `registry` into a fresh cache and returns the temp guard,
/// cache and manifest.
fn cook_project(
    label: &str,
    files: &[(&str, &[u8])],
    records: &[SourceRecord],
    registry: &ImporterRegistry,
) -> (TempDir, CookCache, CookManifest) {
    let temp = TempDir::new(label);
    let root = temp.path().join("sources");
    let cache_root = temp.path().join("cache");
    for (relative, bytes) in files {
        let target = root.join(relative);
        fs::create_dir_all(target.parent().expect("source parent")).expect("create source dir");
        fs::write(&target, bytes).expect("write test source");
    }
    let mut db = AssetDatabase::new();
    for source in records {
        db.register(source.clone()).expect("register test record");
    }
    let cache = CookCache::open(&cache_root).expect("open cook cache");
    let report = cook(&root, &db, registry, &cache, None).expect("cook test project");
    (temp, cache, report.manifest)
}

/// Verifies `manifest` against `cache` and converts it into LSSMJ assets.
fn build_from(
    cache: &CookCache,
    manifest: &CookManifest,
) -> Result<LssmjRuntimeAssets, LssmjLoadError> {
    let runtime =
        RuntimeAssetLibrary::new(cache.root(), manifest.clone()).expect("verified runtime library");
    build_lssmj_assets(&runtime)
}

/// Minimal single-material manifest declaring texture 1 and material `asset`.
fn single_material_manifest(asset: u64) -> Vec<u8> {
    format!(
        "{{\"textures\":[{{\"id\":1,\"path\":\"textures/floor.png\"}}],\"materials\":[{{\"asset\":{asset},\"base_color\":[0.72,0.86,1.0,1.0],\"metallic\":0.15,\"roughness\":0.82,\"emissive\":[0.0,0.0,0.0],\"emissive_strength\":0.0,\"texture\":1,\"model\":null,\"uv_scale\":8.0}}]}}"
    )
    .into_bytes()
}

#[test]
fn build_lssmj_assets_loads_full_fixture_project() {
    let project = RuntimeProject::new("loader-full");
    let runtime = project.runtime_library();
    let assets = build_lssmj_assets(&runtime).expect("fixture project converts");
    let library = assets.library();
    assert!(library.validate().is_ok());

    assert!(!assets.is_empty());
    assert_eq!(assets.texture_count(), 3);
    assert_eq!(assets.model_count(), 1);
    assert_eq!(assets.material_count(), 10);
    assert_eq!(assets.texture_ids(), &[1, 2, 3]);
    assert_eq!(assets.model_ids(), &[1]);
    assert_eq!(assets.material_ids(), &FIXTURE_MATERIAL_IDS);
    assert_eq!(library.material_ids(), FIXTURE_MATERIAL_IDS.to_vec());
    assert_eq!(
        assets.source_guids(),
        &[
            project.floor_guid,
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
            project.material_manifest_guid,
        ]
    );

    // Textures match direct PNG decodes of the fixture files.
    for (relative, id, size) in [
        ("textures/floor.png", 1u64, 128u32),
        ("textures/stone.png", 2, 96),
        ("textures/crystal.png", 3, 64),
    ] {
        let direct = ImageAsset::from_png(&read_fixture(relative)).expect("fixture decodes");
        assert_eq!((direct.width, direct.height), (size, size));
        let loaded = library
            .textures
            .get(TextureId(id))
            .unwrap_or_else(|| panic!("texture {id} loaded"));
        assert_eq!((loaded.width, loaded.height), (size, size));
        assert_eq!(loaded.rgba8, direct.rgba8, "pixels of texture {id}");
    }
    assert!(library.textures.get(TextureId(0)).is_none());
    assert!(library.textures.get(TextureId(4)).is_none());

    // Model matches the direct GLB parse of the fixture.
    let model_source = read_fixture("models/crystal_sentinel.glb");
    let direct_model = ModelAsset::from_glb(&model_source).expect("fixture glb decodes");
    let loaded_model = library.models.get(ModelId(1)).expect("model 1 loaded");
    assert_eq!(loaded_model.vertices(), direct_model.vertices());
    assert_eq!(loaded_model.indices(), direct_model.indices());
    assert_eq!(loaded_model.vertices().len(), 6);
    assert_eq!(loaded_model.indices().len(), 24);
    assert!(loaded_model.is_skinned());
    assert_eq!(loaded_model.skin_joint_count(), 3);
    assert_eq!(loaded_model.clip_count(), 1);
    assert_eq!(loaded_model.animation_seconds(), 2.0);

    // Materials match the parsed fixture manifest entry by entry.
    let manifest_text =
        String::from_utf8(read_fixture("assets.json")).expect("assets.json is UTF-8");
    let manifest = AssetManifest::from_json(&manifest_text).expect("assets.json parses");
    assert_eq!(manifest.materials.len(), 10);
    for entry in &manifest.materials {
        let loaded = library
            .materials
            .get(entry.asset)
            .unwrap_or_else(|| panic!("material {} loaded", entry.asset));
        assert_eq!(
            loaded,
            &entry.to_material_spec(),
            "material {} fields",
            entry.asset
        );
    }
    assert!(library.contains_material(10));
    assert!(library.contains_material(17));
    assert!(!library.contains_material(3));
    assert!(!library.contains_material(18));
    assert_eq!(library.model_id_for_asset(10), Some(ModelId(1)));
    assert_eq!(library.model_id_for_asset(17), Some(ModelId(1)));
    assert_eq!(library.model_id_for_asset(1), None);
    assert_eq!(library.model_id_for_asset(2), None);
    assert_eq!(
        library
            .model_for_asset(10)
            .map(|model| model.indices().len()),
        Some(24)
    );

    // Convenience loaders produce the same ids as the direct build.
    let loaded = LssmjAssetLoader::load_from_paths(&project.cache_root, &project.manifest_path)
        .expect("load_from_paths");
    assert_eq!(loaded.texture_ids(), assets.texture_ids());
    assert_eq!(loaded.model_ids(), assets.model_ids());
    assert_eq!(loaded.material_ids(), assets.material_ids());
    assert_eq!(loaded.source_guids(), assets.source_guids());
    let via_runtime = LssmjAssetLoader::load_from_runtime(&runtime).expect("load_from_runtime");
    assert_eq!(via_runtime.material_ids(), assets.material_ids());

    let cloned = assets.clone();
    let owned_library = cloned.into_library();
    assert!(owned_library.validate().is_ok());
    assert_eq!(owned_library.material_ids(), FIXTURE_MATERIAL_IDS.to_vec());
}

#[test]
fn build_lssmj_assets_accepts_an_empty_manifest() {
    let temp = TempDir::new("loader-empty");
    let cache_root = temp.path().join("cache");
    let cache = CookCache::open(&cache_root).expect("open cache");
    let manifest = CookManifest::new();
    let runtime =
        RuntimeAssetLibrary::new(cache.root(), manifest.clone()).expect("empty manifest verifies");
    assert!(runtime.is_empty());

    let assets = build_lssmj_assets(&runtime).expect("empty manifest converts");
    assert!(assets.is_empty());
    assert_eq!(assets.texture_count(), 0);
    assert_eq!(assets.model_count(), 0);
    assert_eq!(assets.material_count(), 0);
    assert!(assets.texture_ids().is_empty());
    assert!(assets.model_ids().is_empty());
    assert!(assets.material_ids().is_empty());
    assert!(assets.source_guids().is_empty());
    assert!(assets.library().validate().is_ok());
    assert!(!assets.library().contains_material(1));

    let manifest_path = temp.path().join("empty-manifest.txt");
    manifest.save(&manifest_path).expect("save empty manifest");
    let loaded = LssmjAssetLoader::load_from_paths(&cache_root, &manifest_path)
        .expect("load_from_paths accepts an empty manifest");
    assert!(loaded.is_empty());

    let missing = LssmjAssetLoader::load_from_paths(&cache_root, temp.path().join("absent.txt"))
        .expect_err("missing manifest fails");
    assert!(
        matches!(missing, LssmjLoadError::AssetLibrary(_)),
        "{missing:?}"
    );
}

#[test]
fn png_entry_without_texture_id_is_rejected() {
    let floor = read_fixture("textures/floor.png");
    let registry = combined_registry();
    let (_temp, cache, manifest) = cook_project(
        "loader-missing-tex-id",
        &[("textures/floor.png", floor.as_slice())],
        &[record(
            FLOOR_GUID_HEX,
            "textures/floor.png",
            PNG_IMPORTER_NAME,
            &[],
        )],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("missing texture_id");
    let text = error.to_string();
    match &error {
        LssmjLoadError::MissingTextureId { entry } => {
            assert_eq!(*entry, guid(FLOOR_GUID_HEX));
        }
        other => panic!("expected MissingTextureId, got {other:?}"),
    }
    assert!(text.contains("texture_id"), "message: {text}");
}

#[test]
fn duplicate_texture_ids_are_rejected() {
    let floor = read_fixture("textures/floor.png");
    let stone = read_fixture("textures/stone.png");
    let registry = combined_registry();
    let (_temp, cache, manifest) = cook_project(
        "loader-dup-tex",
        &[
            ("textures/floor.png", floor.as_slice()),
            ("textures/stone.png", stone.as_slice()),
        ],
        &[
            record(
                FLOOR_GUID_HEX,
                "textures/floor.png",
                PNG_IMPORTER_NAME,
                &[(PNG_TEXTURE_ID_SETTING, "7")],
            ),
            record(
                STONE_GUID_HEX,
                "textures/stone.png",
                PNG_IMPORTER_NAME,
                &[(PNG_TEXTURE_ID_SETTING, "7")],
            ),
        ],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("duplicate texture id");
    assert!(
        matches!(error, LssmjLoadError::DuplicateTextureId(7)),
        "{error:?}"
    );
}

#[test]
fn invalid_id_artifacts_are_rejected() {
    let payload = encode_cooked_image(1, 1, &[1, 2, 3, 4]).expect("encode 1x1");
    let glb_source = read_fixture("models/crystal_sentinel.glb");
    for bad in [
        &b"abc\n"[..],
        b"0\n",
        b"01\n",
        b"3 \n",
        b"3\n\n",
        b"18446744073709551616\n",
        b"\xff\n",
    ] {
        let mut registry = ImporterRegistry::new();
        registry
            .register(Box::new(FixedArtifactsImporter::new(
                "test.raw-texture",
                &[
                    (PNG_RGBA8_LABEL, payload.as_slice()),
                    (PNG_TEXTURE_ID_LABEL, bad),
                ],
            )))
            .expect("register raw texture importer");
        let (_temp, cache, manifest) = cook_project(
            "loader-bad-tex-id",
            &[("raw/texture.bin", b"source")],
            &[record(
                FLOOR_GUID_HEX,
                "raw/texture.bin",
                "test.raw-texture",
                &[],
            )],
            &registry,
        );
        let error = build_from(&cache, &manifest).expect_err("bad texture_id artifact");
        match &error {
            LssmjLoadError::InvalidIdArtifact { label, value } => {
                assert_eq!(label, PNG_TEXTURE_ID_LABEL);
                assert!(!value.is_empty());
            }
            other => panic!("expected InvalidIdArtifact for texture_id {bad:?}, got {other:?}"),
        }

        let mut registry = ImporterRegistry::new();
        registry
            .register(Box::new(FixedArtifactsImporter::new(
                "test.raw-model",
                &[
                    (GLB_SOURCE_LABEL, glb_source.as_slice()),
                    (GLB_MODEL_ID_LABEL, bad),
                ],
            )))
            .expect("register raw model importer");
        let (_temp, cache, manifest) = cook_project(
            "loader-bad-model-id",
            &[("raw/model.bin", b"source")],
            &[record(
                MODEL_GUID_HEX,
                "raw/model.bin",
                "test.raw-model",
                &[],
            )],
            &registry,
        );
        let error = build_from(&cache, &manifest).expect_err("bad model_id artifact");
        match &error {
            LssmjLoadError::InvalidIdArtifact { label, value } => {
                assert_eq!(label, GLB_MODEL_ID_LABEL);
                assert!(!value.is_empty());
            }
            other => panic!("expected InvalidIdArtifact for model_id {bad:?}, got {other:?}"),
        }
    }
}

#[test]
fn glb_entry_without_model_id_is_rejected() {
    let glb = read_fixture("models/crystal_sentinel.glb");
    let registry = combined_registry();
    let (_temp, cache, manifest) = cook_project(
        "loader-missing-model-id",
        &[("models/crystal_sentinel.glb", glb.as_slice())],
        &[record(
            MODEL_GUID_HEX,
            "models/crystal_sentinel.glb",
            "model.glb",
            &[(GLB_FORMAT_SETTING, GLB_FORMAT_GLB)],
        )],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("missing model_id");
    let text = error.to_string();
    match &error {
        LssmjLoadError::MissingModelId { entry } => {
            assert_eq!(*entry, guid(MODEL_GUID_HEX));
        }
        other => panic!("expected MissingModelId, got {other:?}"),
    }
    assert!(text.contains("model_id"), "message: {text}");
}

#[test]
fn duplicate_model_ids_are_rejected() {
    let glb = read_fixture("models/crystal_sentinel.glb");
    let registry = combined_registry();
    let (_temp, cache, manifest) = cook_project(
        "loader-dup-model",
        &[
            ("models/a.glb", glb.as_slice()),
            ("models/b.glb", glb.as_slice()),
        ],
        &[
            record(
                FLOOR_GUID_HEX,
                "models/a.glb",
                "model.glb",
                &[(GLB_MODEL_ID_SETTING, "4")],
            ),
            record(
                MODEL_GUID_HEX,
                "models/b.glb",
                "model.glb",
                &[(GLB_MODEL_ID_SETTING, "4")],
            ),
        ],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("duplicate model id");
    assert!(
        matches!(error, LssmjLoadError::DuplicateModelId(4)),
        "{error:?}"
    );
}

#[test]
fn manifest_references_to_uncooked_textures_and_models_are_rejected() {
    let floor = read_fixture("textures/floor.png");
    let stone = read_fixture("textures/stone.png");
    let crystal = read_fixture("textures/crystal.png");
    let glb = read_fixture("models/crystal_sentinel.glb");
    let assets_json = read_fixture("assets.json");
    let registry = combined_registry();

    // assets.json declares textures 1,2,3; only texture 1 and model 1 are cooked.
    let (_temp, cache, manifest) = cook_project(
        "loader-missing-texture",
        &[
            ("textures/floor.png", floor.as_slice()),
            ("models/crystal_sentinel.glb", glb.as_slice()),
            ("assets.json", assets_json.as_slice()),
        ],
        &[
            record(
                FLOOR_GUID_HEX,
                "textures/floor.png",
                PNG_IMPORTER_NAME,
                &[(PNG_TEXTURE_ID_SETTING, "1")],
            ),
            record(
                MODEL_GUID_HEX,
                "models/crystal_sentinel.glb",
                "model.glb",
                &[(GLB_MODEL_ID_SETTING, "1")],
            ),
            record(MANIFEST_GUID_HEX, "assets.json", "material-manifest", &[]),
        ],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("manifest texture 2 missing");
    assert!(
        matches!(error, LssmjLoadError::MissingTexture { id: 2 }),
        "{error:?}"
    );

    // All declared textures are cooked, but model 1 is absent.
    let (_temp, cache, manifest) = cook_project(
        "loader-missing-model",
        &[
            ("textures/floor.png", floor.as_slice()),
            ("textures/stone.png", stone.as_slice()),
            ("textures/crystal.png", crystal.as_slice()),
            ("assets.json", assets_json.as_slice()),
        ],
        &[
            record(
                FLOOR_GUID_HEX,
                "textures/floor.png",
                PNG_IMPORTER_NAME,
                &[(PNG_TEXTURE_ID_SETTING, "1")],
            ),
            record(
                STONE_GUID_HEX,
                "textures/stone.png",
                PNG_IMPORTER_NAME,
                &[(PNG_TEXTURE_ID_SETTING, "2")],
            ),
            record(
                CRYSTAL_GUID_HEX,
                "textures/crystal.png",
                PNG_IMPORTER_NAME,
                &[(PNG_TEXTURE_ID_SETTING, "3")],
            ),
            record(MANIFEST_GUID_HEX, "assets.json", "material-manifest", &[]),
        ],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("manifest model 1 missing");
    assert!(
        matches!(error, LssmjLoadError::MissingModel { id: 1 }),
        "{error:?}"
    );
}

#[test]
fn multiple_manifests_merge_and_duplicate_materials_across_manifests_are_rejected() {
    let floor = read_fixture("textures/floor.png");
    let first = single_material_manifest(1);
    let duplicate = single_material_manifest(1);
    let disjoint = single_material_manifest(20);
    let registry = combined_registry();

    let records = [
        record(
            FLOOR_GUID_HEX,
            "textures/floor.png",
            PNG_IMPORTER_NAME,
            &[(PNG_TEXTURE_ID_SETTING, "1")],
        ),
        record(STONE_GUID_HEX, "manifests/a.json", "material-manifest", &[]),
        record(
            CRYSTAL_GUID_HEX,
            "manifests/b.json",
            "material-manifest",
            &[],
        ),
    ];

    // Two manifests both declaring material asset 1: the second (in ascending
    // GUID order) is rejected as a duplicate.
    let (_temp, cache, manifest) = cook_project(
        "loader-dup-material",
        &[
            ("textures/floor.png", floor.as_slice()),
            ("manifests/a.json", first.as_slice()),
            ("manifests/b.json", duplicate.as_slice()),
        ],
        &records,
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("duplicate material");
    assert!(
        matches!(error, LssmjLoadError::DuplicateMaterial(1)),
        "{error:?}"
    );

    // Disjoint material ids across two manifests are merged deterministically.
    let (_temp, cache, manifest) = cook_project(
        "loader-merge-manifests",
        &[
            ("textures/floor.png", floor.as_slice()),
            ("manifests/a.json", first.as_slice()),
            ("manifests/b.json", disjoint.as_slice()),
        ],
        &records,
        &registry,
    );
    let assets = build_from(&cache, &manifest).expect("disjoint manifests merge");
    assert_eq!(assets.material_ids(), &[1, 20]);
    assert_eq!(assets.material_count(), 2);
    assert_eq!(assets.texture_ids(), &[1]);
    assert_eq!(
        assets.source_guids(),
        &[
            guid(FLOOR_GUID_HEX),
            guid(STONE_GUID_HEX),
            guid(CRYSTAL_GUID_HEX)
        ]
    );
    assert!(assets.library().contains_material(20));
    assert!(assets.library().validate().is_ok());
}

#[test]
fn invalid_manifest_artifacts_are_rejected() {
    // Non-UTF-8 manifest artifact bytes.
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.manifest-bytes",
            &[(MATERIAL_MANIFEST_LABEL, b"\xff\xfe")],
        )))
        .expect("register manifest importer");
    let (_temp, cache, manifest) = cook_project(
        "loader-manifest-utf8",
        &[("raw/manifest.bin", b"source")],
        &[record(
            MANIFEST_GUID_HEX,
            "raw/manifest.bin",
            "test.manifest-bytes",
            &[],
        )],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("non-UTF-8 manifest");
    match &error {
        LssmjLoadError::InvalidManifest(message) => {
            assert!(message.contains("UTF-8"), "message: {message}");
        }
        other => panic!("expected InvalidManifest, got {other:?}"),
    }

    // Valid UTF-8 that is not a valid LSSMJ manifest document.
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.manifest-json",
            &[(MATERIAL_MANIFEST_LABEL, b"{\"materials\":[{\"asset\":0}]}")],
        )))
        .expect("register manifest importer");
    let (_temp, cache, manifest) = cook_project(
        "loader-manifest-json",
        &[("raw/manifest.bin", b"source")],
        &[record(
            MANIFEST_GUID_HEX,
            "raw/manifest.bin",
            "test.manifest-json",
            &[],
        )],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("invalid manifest json");
    match &error {
        LssmjLoadError::InvalidManifest(message) => {
            assert!(
                message.contains(&guid(MANIFEST_GUID_HEX).to_string()),
                "message: {message}"
            );
        }
        other => panic!("expected InvalidManifest, got {other:?}"),
    }
}

#[test]
fn corrupt_cooked_image_and_glb_artifacts_are_rejected() {
    // Valid cache entry whose `rgba8` payload is not a cooked image.
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.bad-image",
            &[(PNG_RGBA8_LABEL, b"bad"), (PNG_TEXTURE_ID_LABEL, b"1\n")],
        )))
        .expect("register bad image importer");
    let (_temp, cache, manifest) = cook_project(
        "loader-bad-rgba8",
        &[("raw/image.bin", b"source")],
        &[record(
            FLOOR_GUID_HEX,
            "raw/image.bin",
            "test.bad-image",
            &[],
        )],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("corrupt rgba8");
    match &error {
        LssmjLoadError::InvalidCookedImage(message) => {
            assert!(message.contains("shorter"), "message: {message}");
            assert!(
                message.contains(&guid(FLOOR_GUID_HEX).to_string()),
                "message: {message}"
            );
        }
        other => panic!("expected InvalidCookedImage, got {other:?}"),
    }

    // Valid cooked header with a truncated pixel payload.
    let mut truncated = encode_cooked_image(2, 2, &[0u8; 16]).expect("encode 2x2");
    truncated.pop();
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.truncated-image",
            &[
                (PNG_RGBA8_LABEL, truncated.as_slice()),
                (PNG_TEXTURE_ID_LABEL, b"1\n"),
            ],
        )))
        .expect("register truncated image importer");
    let (_temp, cache, manifest) = cook_project(
        "loader-truncated-rgba8",
        &[("raw/image.bin", b"source")],
        &[record(
            FLOOR_GUID_HEX,
            "raw/image.bin",
            "test.truncated-image",
            &[],
        )],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("truncated rgba8");
    match &error {
        LssmjLoadError::InvalidCookedImage(message) => {
            assert!(message.contains("payload"), "message: {message}");
        }
        other => panic!("expected InvalidCookedImage, got {other:?}"),
    }

    // Valid cache entry whose `glb` payload is not a GLB document.
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.bad-glb",
            &[(GLB_SOURCE_LABEL, b"bad"), (GLB_MODEL_ID_LABEL, b"1\n")],
        )))
        .expect("register bad glb importer");
    let (_temp, cache, manifest) = cook_project(
        "loader-bad-glb",
        &[("raw/model.bin", b"source")],
        &[record(MODEL_GUID_HEX, "raw/model.bin", "test.bad-glb", &[])],
        &registry,
    );
    let error = build_from(&cache, &manifest).expect_err("corrupt glb");
    match &error {
        LssmjLoadError::InvalidGlb(message) => {
            assert!(message.contains("invalid glb"), "message: {message}");
        }
        other => panic!("expected InvalidGlb, got {other:?}"),
    }
}

#[test]
fn unknown_artifact_labels_are_ignored() {
    let payload = encode_cooked_image(1, 2, &[9u8; 8]).expect("encode 1x2");
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.extra-artifacts",
            &[
                ("extra", b"ignored bytes"),
                ("meta", b"ignored meta"),
                (PNG_RGBA8_LABEL, payload.as_slice()),
                (PNG_TEXTURE_ID_LABEL, b"9"),
            ],
        )))
        .expect("register extra-artifact importer");
    registry
        .register(Box::new(FixedArtifactsImporter::new(
            "test.unrelated",
            &[("note", b"not a recognized label")],
        )))
        .expect("register unrelated importer");
    let (_temp, cache, manifest) = cook_project(
        "loader-unknown-artifacts",
        &[("raw/image.bin", b"source"), ("raw/note.bin", b"source")],
        &[
            record(FLOOR_GUID_HEX, "raw/image.bin", "test.extra-artifacts", &[]),
            record(STONE_GUID_HEX, "raw/note.bin", "test.unrelated", &[]),
        ],
        &registry,
    );
    let assets = build_from(&cache, &manifest).expect("unknown artifacts are ignored");
    assert_eq!(assets.texture_ids(), &[9]);
    assert_eq!(assets.model_ids(), &[] as &[u64]);
    assert_eq!(assets.material_ids(), &[] as &[u64]);
    assert_eq!(assets.source_guids(), &[guid(FLOOR_GUID_HEX)]);
    let image = assets
        .library()
        .textures
        .get(TextureId(9))
        .expect("texture 9 loaded");
    assert_eq!((image.width, image.height), (1, 2));
    assert_eq!(image.rgba8, vec![9u8; 8]);
    assert!(assets.library().validate().is_ok());
}

#[test]
fn texture_library_capacity_errors_are_mapped_to_asset_errors() {
    let mut registry = ImporterRegistry::new();
    registry
        .register(Box::new(SettingIdTextureImporter))
        .expect("register id texture importer");

    let paths: Vec<String> = (1..=65)
        .map(|index| format!("raw/texture-{index}.bin"))
        .collect();
    let files: Vec<(&str, &[u8])> = paths
        .iter()
        .map(|path| (path.as_str(), b"source".as_slice()))
        .collect();
    let mut records = Vec::new();
    for (index, path) in paths.iter().enumerate() {
        let texture_id = index + 1;
        let mut source = SourceRecord::new(
            AssetGuid::from_bytes([texture_id as u8; 16]),
            path.as_str(),
            importer_id("test.setting-id-texture"),
        );
        source = source.with_setting(PNG_TEXTURE_ID_SETTING, texture_id.to_string());
        records.push(source);
    }

    let (_temp, cache, manifest) =
        cook_project("loader-texture-capacity", &files, &records, &registry);
    let error = build_from(&cache, &manifest).expect_err("65th texture exceeds the library limit");
    match &error {
        LssmjLoadError::Asset(AssetError::TextureCountLimit { max }) => assert_eq!(*max, 64),
        other => panic!("expected Asset(TextureCountLimit), got {other:?}"),
    }
    assert!(
        error.to_string().contains("count limit"),
        "message: {error}"
    );
}
