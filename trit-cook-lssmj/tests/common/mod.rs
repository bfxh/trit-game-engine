//! Shared helpers for the `trit-cook-lssmj` integration tests.
//!
//! Temporary data is always created below `D:/tmp` in a unique directory and
//! removed by [`TempDir`]'s `Drop` implementation.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use lssmj_assets::ModelAsset;
use trit_assets::{RuntimeAssetLibrary, builtin_registry};
use trit_cook::{
    AssetDatabase, AssetGuid, CookCache, CookError, CookManifest, CookReport, ImportInput,
    ImportOutput, Importer, ImporterId, ImporterRegistry, SourceRecord, cook,
};
use trit_cook_lssmj::{
    GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_IMPORTER_NAME, GLB_MODEL_ID_SETTING, PNG_IMPORTER_NAME,
    PNG_TEXTURE_ID_SETTING, register_lssmj_importers,
};

/// Base directory for temporary test data (never the C: drive).
pub const TEMP_BASE: &str = "D:/tmp";

/// Returns the path of a fixture below `50-app/assets`.
pub fn fixture_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("assets")
        .join(relative)
}

/// Reads a fixture below `50-app/assets`.
pub fn read_fixture(relative: &str) -> Vec<u8> {
    let path = fixture_path(relative);
    fs::read(&path).unwrap_or_else(|error| panic!("read fixture {}: {error}", path.display()))
}

/// Unique temporary directory below `D:/tmp`, removed on drop.
pub struct TempDir {
    path: PathBuf,
}

impl TempDir {
    /// Creates a unique directory `D:/tmp/trit-cook-lssmj-<label>-<pid>-<nanos>-<n>`.
    pub fn new(label: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let base = Path::new(TEMP_BASE);
        fs::create_dir_all(base).expect("create D:/tmp base directory");
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let unique = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!(
            "trit-cook-lssmj-{label}-{}-{nanos}-{unique}",
            std::process::id()
        );
        let path = base.join(name);
        assert!(
            path.starts_with(base),
            "temporary path must stay under {TEMP_BASE}"
        );
        fs::create_dir_all(&path).expect("create unique temporary directory under D:/tmp");
        Self { path }
    }

    /// Absolute path of the temporary directory.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Deterministic test asset GUID (all 16 bytes set to `index`).
pub fn test_guid(index: u8) -> AssetGuid {
    AssetGuid::from_bytes([index; 16])
}

/// Builds a settings map from literal pairs.
pub fn settings(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect()
}

/// Runs `importer.import` with an explicit input.
pub fn import_with(
    importer: &dyn Importer,
    guid: AssetGuid,
    path: &str,
    settings: &BTreeMap<String, String>,
    source: &[u8],
) -> Result<ImportOutput, CookError> {
    let input = ImportInput {
        guid,
        path,
        settings,
        source,
    };
    importer.import(&input)
}

/// Runs `importer.import` with a fixed guid/path and empty settings.
pub fn import_default(importer: &dyn Importer, source: &[u8]) -> Result<ImportOutput, CookError> {
    let empty = BTreeMap::new();
    import_with(importer, test_guid(1), "test/source.bin", &empty, source)
}

/// Sorted artifact labels of an import output.
pub fn labels(output: &ImportOutput) -> Vec<&str> {
    let mut labels: Vec<&str> = output
        .artifacts
        .iter()
        .map(|artifact| artifact.label.as_str())
        .collect();
    labels.sort_unstable();
    labels
}

/// Returns the bytes of the artifact with `label`.
pub fn artifact<'a>(output: &'a ImportOutput, label: &str) -> &'a [u8] {
    output
        .artifacts
        .iter()
        .find(|artifact| artifact.label == label)
        .unwrap_or_else(|| panic!("artifact {label:?} not found"))
        .bytes
        .as_slice()
}

/// Asserts that `result` is `CookError::Importer` for `guid`/`importer` and
/// returns its message.
pub fn assert_importer_error(
    result: Result<ImportOutput, CookError>,
    guid: AssetGuid,
    importer: &str,
) -> String {
    match result {
        Err(CookError::Importer {
            asset,
            importer: actual,
            message,
        }) => {
            assert_eq!(asset, guid, "error asset");
            assert_eq!(actual.as_str(), importer, "error importer");
            message
        }
        other => panic!("expected CookError::Importer, got {other:?}"),
    }
}

/// Splits LF-only metadata text into its header line and key/value fields.
pub fn meta_fields(meta: &[u8]) -> (String, BTreeMap<String, String>) {
    let text = std::str::from_utf8(meta).expect("meta is UTF-8");
    assert!(text.ends_with('\n'), "meta must end with a trailing LF");
    assert!(!text.contains('\r'), "meta must be LF-only");
    assert!(!text.contains("\n\n"), "meta must not contain empty lines");
    let mut lines = text.lines();
    let header = lines.next().expect("meta header line").to_string();
    let mut fields = BTreeMap::new();
    for line in lines {
        let (key, value) = line
            .split_once(' ')
            .unwrap_or_else(|| panic!("meta line {line:?} is not `key value`"));
        assert!(
            fields.insert(key.to_string(), value.to_string()).is_none(),
            "duplicate meta key {key:?}"
        );
    }
    (header, fields)
}

/// Expected `meta` artifact text of the PNG importer.
pub fn expected_png_meta(width: u32, height: u32, rgba_artifact_len: usize) -> String {
    format!(
        "trit-image-meta 1\nwidth {width}\nheight {height}\npixels {}\nbytes {rgba_artifact_len}\n",
        u64::from(width) * u64::from(height)
    )
}

/// Expected `meta` artifact text of the GLB importer, derived directly from
/// the LSSMJ model asset and the documented formula.
pub fn expected_model_meta(model: &ModelAsset) -> String {
    let indices = model.indices().len();
    let seconds = model.animation_seconds();
    let animation_us = if !seconds.is_finite() || seconds <= 0.0 {
        0
    } else {
        let micros = (f64::from(seconds) * 1_000_000.0).round();
        if micros >= u64::MAX as f64 {
            u64::MAX
        } else {
            micros as u64
        }
    };
    format!(
        "trit-model-meta 1\nvertices {}\nindices {indices}\ntriangles {}\nskinned {}\njoints {}\nclips {}\nanimation_us {animation_us}\n",
        model.vertices().len(),
        indices / 3,
        model.is_skinned(),
        model.skin_joint_count(),
        model.clip_count(),
    )
}

/// Validated importer id for a static importer name.
pub fn importer_id(name: &str) -> ImporterId {
    ImporterId::new(name).expect("valid importer id")
}

/// Registry with the three `trit-assets` built-in importers and both LSSMJ
/// importers.
pub fn combined_registry() -> ImporterRegistry {
    let mut registry = builtin_registry();
    register_lssmj_importers(&mut registry).expect("register lssmj importers");
    registry
}

/// Standard numeric ids of the five-asset fixture project.
pub const FLOOR_GUID_HEX: &str = "11111111111111111111111111111111";
/// GUID of the stone texture source.
pub const STONE_GUID_HEX: &str = "22222222222222222222222222222222";
/// GUID of the crystal texture source.
pub const CRYSTAL_GUID_HEX: &str = "33333333333333333333333333333333";
/// GUID of the model source.
pub const MODEL_GUID_HEX: &str = "44444444444444444444444444444444";
/// GUID of the material manifest source.
pub const MANIFEST_GUID_HEX: &str = "55555555555555555555555555555555";

/// Texture id assigned to `textures/floor.png`.
pub const FLOOR_TEXTURE_ID: u64 = 1;
/// Texture id assigned to `textures/stone.png`.
pub const STONE_TEXTURE_ID: u64 = 2;
/// Texture id assigned to `textures/crystal.png`.
pub const CRYSTAL_TEXTURE_ID: u64 = 3;
/// Model id assigned to `models/crystal_sentinel.glb`.
pub const MODEL_ID: u64 = 1;

/// Sorted material asset ids declared by `assets/assets.json`.
pub const FIXTURE_MATERIAL_IDS: [u64; 10] = [1, 2, 10, 11, 12, 13, 14, 15, 16, 17];

/// Parses a canonical 32-hex-digit GUID.
pub fn guid(hex: &str) -> AssetGuid {
    AssetGuid::from_hex(hex).expect("valid 32-hex-digit guid")
}

/// A cooked five-asset fixture project (floor/stone/crystal textures with ids
/// 1/2/3, crystal_sentinel model with id 1, and `assets.json` as material
/// manifest) inside a unique `D:/tmp/trit-cook-lssmj-*` directory.
pub struct RuntimeProject {
    /// RAII temporary directory; removed on drop.
    pub temp: TempDir,
    /// Source root containing the copied fixtures.
    pub root: PathBuf,
    /// Cook cache root.
    pub cache_root: PathBuf,
    /// Manifest file written by [`RuntimeProject::cook_and_save`].
    pub manifest_path: PathBuf,
    /// Source database with the five fixture records.
    pub db: AssetDatabase,
    /// Combined registry (`trit-assets` built-ins plus LSSMJ importers).
    pub registry: ImporterRegistry,
    /// Opened cook cache.
    pub cache: CookCache,
    /// Manifest of the most recent cook.
    pub manifest: CookManifest,
    /// GUID of `textures/floor.png`.
    pub floor_guid: AssetGuid,
    /// GUID of `textures/stone.png`.
    pub stone_guid: AssetGuid,
    /// GUID of `textures/crystal.png`.
    pub crystal_guid: AssetGuid,
    /// GUID of `models/crystal_sentinel.glb`.
    pub model_guid: AssetGuid,
    /// GUID of `assets.json`.
    pub material_manifest_guid: AssetGuid,
}

impl RuntimeProject {
    /// Creates the fixture project, cooks it once and saves the manifest file.
    pub fn new(label: &str) -> Self {
        let temp = TempDir::new(label);
        let root = temp.path().join("sources");
        let cache_root = temp.path().join("cache");
        let manifest_path = temp.path().join("manifest.txt");
        for relative in [
            "textures/floor.png",
            "textures/stone.png",
            "textures/crystal.png",
            "models/crystal_sentinel.glb",
            "assets.json",
        ] {
            let target = root.join(relative);
            fs::create_dir_all(target.parent().expect("fixture parent"))
                .expect("create fixture source directory");
            fs::write(&target, read_fixture(relative)).expect("copy fixture source");
        }

        let floor_guid = guid(FLOOR_GUID_HEX);
        let stone_guid = guid(STONE_GUID_HEX);
        let crystal_guid = guid(CRYSTAL_GUID_HEX);
        let model_guid = guid(MODEL_GUID_HEX);
        let material_manifest_guid = guid(MANIFEST_GUID_HEX);

        let mut db = AssetDatabase::new();
        db.register(
            SourceRecord::new(
                floor_guid,
                "textures/floor.png",
                importer_id(PNG_IMPORTER_NAME),
            )
            .with_setting(PNG_TEXTURE_ID_SETTING, FLOOR_TEXTURE_ID.to_string()),
        )
        .expect("register floor");
        db.register(
            SourceRecord::new(
                stone_guid,
                "textures/stone.png",
                importer_id(PNG_IMPORTER_NAME),
            )
            .with_setting(PNG_TEXTURE_ID_SETTING, STONE_TEXTURE_ID.to_string()),
        )
        .expect("register stone");
        db.register(
            SourceRecord::new(
                crystal_guid,
                "textures/crystal.png",
                importer_id(PNG_IMPORTER_NAME),
            )
            .with_setting(PNG_TEXTURE_ID_SETTING, CRYSTAL_TEXTURE_ID.to_string()),
        )
        .expect("register crystal");
        db.register(
            SourceRecord::new(
                model_guid,
                "models/crystal_sentinel.glb",
                importer_id(GLB_IMPORTER_NAME),
            )
            .with_setting(GLB_FORMAT_SETTING, GLB_FORMAT_GLB)
            .with_setting(GLB_MODEL_ID_SETTING, MODEL_ID.to_string()),
        )
        .expect("register model");
        db.register(SourceRecord::new(
            material_manifest_guid,
            "assets.json",
            importer_id("material-manifest"),
        ))
        .expect("register material manifest");

        let registry = combined_registry();
        let cache = CookCache::open(&cache_root).expect("open cook cache");
        let mut project = Self {
            temp,
            root,
            cache_root,
            manifest_path,
            db,
            registry,
            cache,
            manifest: CookManifest::new(),
            floor_guid,
            stone_guid,
            crystal_guid,
            model_guid,
            material_manifest_guid,
        };
        project.cook_and_save();
        project
    }

    /// Cooks every registered source (reusing unchanged entries from the
    /// previous manifest), writes the new manifest atomically to
    /// [`RuntimeProject::manifest_path`] and stores it.
    pub fn cook_and_save(&mut self) -> CookReport {
        let report = cook(
            &self.root,
            &self.db,
            &self.registry,
            &self.cache,
            Some(&self.manifest),
        )
        .expect("cook fixture project");
        report
            .manifest
            .save(&self.manifest_path)
            .expect("save cook manifest");
        self.manifest = report.manifest.clone();
        report
    }

    /// Loads the current manifest file as a verified runtime library.
    pub fn runtime_library(&self) -> RuntimeAssetLibrary {
        RuntimeAssetLibrary::load(&self.cache_root, &self.manifest_path)
            .expect("load verified runtime library")
    }
}
