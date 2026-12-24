//! Runtime manifest loading, hot reload and asset reference validation for both
//! the World demo and the generic `trit-scene` demo.

use std::error::Error;
use std::fs;
use std::path::{Path, PathBuf};

use lssmj_assets::{AssetHotReload, AssetLibrary};
use trit_assets::{ProjectAsset, ProjectConfig, builtin_registry};
use trit_cook::{
    AssetGuid, CookCache, CookManifest, CookReport, ImporterId, ImporterRegistry, cook,
};
use trit_cook_lssmj::{
    AssetRefRules, CookedAssetRuntime, GLB_FORMAT_GLB, GLB_FORMAT_SETTING, GLB_IMPORTER_NAME,
    GLB_MODEL_ID_SETTING, LssmjRuntimeAssets, PNG_IMPORTER_NAME, PNG_TEXTURE_ID_SETTING,
    register_lssmj_importers, validate_scene_asset_refs,
};
use trit_scene::{ComponentValue, Scene};
use trit_world::World;

use crate::scene_mode::{COLLECTIBLE_COMPONENT, RENDER_ASSET_COMPONENT, RENDER_HALF_MM_COMPONENT};

/// Cooked project configuration relative to [`asset_root`].
pub const COOK_PROJECT_RELATIVE: &str = "cook.project";
/// Cooked runtime manifest relative to [`asset_root`].
pub const COOK_MANIFEST_RELATIVE: &str = "cooked/manifest.txt";
/// Cook artifact store root relative to [`asset_root`].
pub const COOK_CACHE_RELATIVE: &str = "cooked/store";
/// Source GUID of `textures/floor.png` in `cook.project` (texture id 1).
pub const FLOOR_GUID_HEX: &str = "11111111111111111111111111111111";
/// Source GUID of `textures/stone.png` (texture id 2).
pub const STONE_GUID_HEX: &str = "22222222222222222222222222222222";
/// Source GUID of `textures/crystal.png` (texture id 3).
pub const CRYSTAL_GUID_HEX: &str = "33333333333333333333333333333333";
/// Source GUID of `models/crystal_sentinel.glb` (model id 1).
pub const MODEL_GUID_HEX: &str = "44444444444444444444444444444444";
/// Source GUID of `assets.json` (material manifest, asset ids 1, 2, 10..=17).
pub const MANIFEST_GUID_HEX: &str = "55555555555555555555555555555555";

/// Asset root (`50-app/assets`) validated by the resource pipeline.
pub fn asset_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets")
}

/// PIE 场景覆盖：编辑器「▶ 运行」把当前内核场景（含未保存编辑）写成临时 `.scene`，
/// 通过环境变量 `TRIT_WINDOW_SCENE` 交给游戏进程启动时读取。没设 / 为空 → `None`（走工程默认场景）。
pub fn scene_override_path() -> Option<PathBuf> {
    std::env::var_os("TRIT_WINDOW_SCENE")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// Path of the committed cooked project file.
pub fn cook_project_path() -> PathBuf {
    asset_root().join(COOK_PROJECT_RELATIVE)
}

/// Path of the cooked runtime manifest.
pub fn cooked_manifest_path() -> PathBuf {
    asset_root().join(COOK_MANIFEST_RELATIVE)
}

/// Root of the content-addressed cook artifact store.
pub fn cooked_cache_path() -> PathBuf {
    asset_root().join(COOK_CACHE_RELATIVE)
}

/// Source GUID of the floor texture (`0x11` repeated).
pub fn floor_guid() -> AssetGuid {
    AssetGuid::from_bytes([0x11; 16])
}

/// Source GUID of the stone texture (`0x22` repeated).
pub fn stone_guid() -> AssetGuid {
    AssetGuid::from_bytes([0x22; 16])
}

/// Source GUID of the crystal texture (`0x33` repeated).
pub fn crystal_guid() -> AssetGuid {
    AssetGuid::from_bytes([0x33; 16])
}

/// Source GUID of the skinned sentinel model (`0x44` repeated).
pub fn model_guid() -> AssetGuid {
    AssetGuid::from_bytes([0x44; 16])
}

/// Source GUID of the material manifest (`0x55` repeated).
pub fn manifest_guid() -> AssetGuid {
    AssetGuid::from_bytes([0x55; 16])
}

/// Importer registry containing the five `trit-assets` built-ins plus the
/// LSSMJ PNG and GLB importers.
pub fn combined_registry() -> ImporterRegistry {
    let mut registry = builtin_registry();
    register_lssmj_importers(&mut registry).expect("LSSMJ importer registration is valid");
    registry
}

/// Builds the canonical `trit-cook-project 1` configuration for the demo
/// assets: three PNG textures with ids 1..=3, the skinned GLB with model id 1
/// and the material manifest depending on all four sources.
pub fn build_cook_project() -> Result<ProjectConfig, Box<dyn Error>> {
    let png = ImporterId::new(PNG_IMPORTER_NAME)?;
    let glb = ImporterId::new(GLB_IMPORTER_NAME)?;
    let manifest_importer = ImporterId::new("material-manifest")?;
    let floor = ProjectAsset::new(floor_guid(), png.clone(), "textures/floor.png")
        .with_setting(PNG_TEXTURE_ID_SETTING, "1")
        .with_label("texture");
    let stone = ProjectAsset::new(stone_guid(), png.clone(), "textures/stone.png")
        .with_setting(PNG_TEXTURE_ID_SETTING, "2")
        .with_label("texture");
    let crystal = ProjectAsset::new(crystal_guid(), png, "textures/crystal.png")
        .with_setting(PNG_TEXTURE_ID_SETTING, "3")
        .with_label("texture");
    let model = ProjectAsset::new(model_guid(), glb, "models/crystal_sentinel.glb")
        .with_setting(GLB_FORMAT_SETTING, GLB_FORMAT_GLB)
        .with_setting(GLB_MODEL_ID_SETTING, "1")
        .with_label("model");
    let manifest = ProjectAsset::new(manifest_guid(), manifest_importer, "assets.json")
        .with_dependency(floor_guid())
        .with_dependency(stone_guid())
        .with_dependency(crystal_guid())
        .with_dependency(model_guid())
        .with_label("manifest");
    Ok(ProjectConfig::new(
        ".",
        COOK_MANIFEST_RELATIVE,
        COOK_CACHE_RELATIVE,
        vec![floor, stone, crystal, model, manifest],
    )?)
}

/// Saves `config` to `project_file` and cooks every registered source under the
/// paths resolved from that project file, reusing unchanged cached entries
/// from the existing manifest when present.
pub fn cook_project(
    config: &ProjectConfig,
    project_file: &Path,
) -> Result<CookReport, Box<dyn Error>> {
    if let Some(parent) = project_file.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    config.save(project_file)?;
    let paths = config.resolve_paths_for_file(project_file);
    let database = config.to_database()?;
    let registry = combined_registry();
    let cache = CookCache::open(&paths.cache)?;
    let previous = if paths.manifest.exists() {
        CookManifest::load(&paths.manifest).ok()
    } else {
        None
    };
    let report = cook(&paths.root, &database, &registry, &cache, previous.as_ref())?;
    report.manifest.save(&paths.manifest)?;
    Ok(report)
}

/// Cooks the demo assets in place under `50-app/assets`.
pub fn cook_demo_assets() -> Result<CookReport, Box<dyn Error>> {
    let config = build_cook_project()?;
    cook_project(&config, &cook_project_path())
}

/// Loads the cooked runtime manifest and verifies every artifact; a missing or
/// invalid manifest/cache is repaired by re-cooking the demo sources once.
pub fn load_cooked_runtime() -> Result<CookedAssetRuntime, Box<dyn Error>> {
    let manifest = cooked_manifest_path();
    let cache = cooked_cache_path();
    if !manifest.exists() {
        cook_demo_assets()?;
    }
    match CookedAssetRuntime::new(&cache, &manifest) {
        Ok(runtime) => Ok(runtime),
        Err(first) => {
            eprintln!("cooked asset manifest rejected ({first}); re-cooking demo assets");
            cook_demo_assets()?;
            Ok(CookedAssetRuntime::new(&cache, &manifest)?)
        }
    }
}

/// Validates a slice scene against the loaded cooked assets: render contract
/// components (`render.asset`, `render.half_mm`, `collectible`, transforms)
/// plus every scene asset reference scanned with [`AssetRefRules::default`].
pub fn validate_slice_scene(scene: &Scene, assets: &LssmjRuntimeAssets) -> Result<(), String> {
    validate_scene(scene, assets.library())?;
    let validation = validate_scene_asset_refs(scene, &AssetRefRules::default(), assets)
        .map_err(|error| format!("scene asset reference scan failed: {error}"))?;
    if !validation.is_ok() {
        let issues = validation
            .issues
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("; ");
        return Err(format!("unresolved scene asset references: {issues}"));
    }
    Ok(())
}

/// Load the JSON material/model/texture manifest and prepare hot reload polling.
pub fn load_watcher() -> Result<AssetHotReload, Box<dyn std::error::Error>> {
    Ok(AssetHotReload::new(asset_root(), "assets.json")?)
}

/// Ensure every non-zero asset id used by the editor-authored world resolves to a material.
pub fn validate_world(world: &World, assets: &AssetLibrary) -> Result<(), String> {
    for zone in world.zones() {
        for body in zone.bodies() {
            if body.asset != 0 && !assets.contains_material(body.asset) {
                return Err(format!(
                    "scene body {} in zone {} references unknown asset {}",
                    body.id,
                    zone.id(),
                    body.asset
                ));
            }
        }
        for wall in zone.statics() {
            let asset = world.static_asset(wall.id()).unwrap_or(0);
            if asset != 0 && !assets.contains_material(asset) {
                return Err(format!(
                    "scene static {} in zone {} references unknown asset {}",
                    wall.id(),
                    zone.id(),
                    asset
                ));
            }
        }
    }
    Ok(())
}

/// Validate generic-scene render components against loaded assets:
/// every entity with [`RENDER_ASSET_COMPONENT`] must reference a known
/// material, [`RENDER_HALF_MM_COMPONENT`] must be a positive `Vec3i`,
/// [`COLLECTIBLE_COMPONENT`] must be a bool and a collectible needs a render
/// asset, and rendered/collectible entities must have a computable world
/// transform.
pub fn validate_scene(scene: &Scene, assets: &AssetLibrary) -> Result<(), String> {
    validate_scene_with(scene, |asset| assets.contains_material(asset))
}

/// [`validate_scene`] with a caller-supplied material lookup (used by tests).
pub fn validate_scene_with(
    scene: &Scene,
    has_material: impl Fn(u64) -> bool,
) -> Result<(), String> {
    for entity in scene.iter_entities() {
        let id = entity.id();
        let label = match entity.name() {
            Some(name) => format!("entity {id} ({name})"),
            None => format!("entity {id}"),
        };
        // Parses the optional `visible` component; malformed values are rejected.
        let _visible = scene
            .visible(id)
            .map_err(|error| format!("{label}: visible: {error}"))?;

        let mut rendered = false;
        if let Some(value) = entity.component(RENDER_ASSET_COMPONENT) {
            match value {
                ComponentValue::Int(asset) if *asset > 0 => {
                    rendered = true;
                    let asset = u64::try_from(*asset).map_err(|_| {
                        format!("{label}: {RENDER_ASSET_COMPONENT} {asset} does not fit u64")
                    })?;
                    if !has_material(asset) {
                        return Err(format!(
                            "{label}: {RENDER_ASSET_COMPONENT} references unknown asset {asset}"
                        ));
                    }
                }
                other => {
                    return Err(format!(
                        "{label}: {RENDER_ASSET_COMPONENT} must be a positive Int, found {}",
                        other.kind()
                    ));
                }
            }
        }
        if let Some(value) = entity.component(RENDER_HALF_MM_COMPONENT) {
            match value {
                ComponentValue::Vec3i(half) if half.iter().all(|axis| *axis > 0) => {}
                other => {
                    return Err(format!(
                        "{label}: {RENDER_HALF_MM_COMPONENT} must be a positive Vec3i, found {}",
                        other.kind()
                    ));
                }
            }
        }
        let collectible = match entity.component(COLLECTIBLE_COMPONENT) {
            None => false,
            Some(ComponentValue::Bool(value)) => *value,
            Some(other) => {
                return Err(format!(
                    "{label}: {COLLECTIBLE_COMPONENT} must be a Bool, found {}",
                    other.kind()
                ));
            }
        };
        if collectible && !rendered {
            return Err(format!(
                "{label}: {COLLECTIBLE_COMPONENT} entity needs a valid {RENDER_ASSET_COMPONENT}"
            ));
        }
        if rendered || collectible {
            scene
                .world_transform(id)
                .map_err(|error| format!("{label}: transform: {error}"))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_mode::build_demo_scene;

    #[test]
    fn generic_demo_scene_passes_validation_and_bad_refs_are_rejected() {
        let demo = build_demo_scene().unwrap();
        validate_scene_with(demo.scene(), |asset| matches!(asset, 1 | 2 | 10..=17)).unwrap();

        let missing = validate_scene_with(demo.scene(), |asset| asset != 17);
        assert!(missing.unwrap_err().contains("unknown asset 17"));

        let mut scene = demo.scene().clone();
        let entity = scene
            .entities()
            .into_iter()
            .find(|id| scene.name(*id) == Some("crystal-8"))
            .unwrap();
        scene
            .set_component(entity, COLLECTIBLE_COMPONENT, ComponentValue::Int(1))
            .unwrap();
        let error = validate_scene_with(&scene, |_| true).unwrap_err();
        assert!(error.contains("collectible"), "unexpected error: {error}");
    }

    #[test]
    fn collectible_without_render_asset_is_rejected() {
        let mut scene = Scene::new();
        let entity = scene.try_spawn().unwrap();
        scene
            .set_component(entity, COLLECTIBLE_COMPONENT, ComponentValue::Bool(true))
            .unwrap();
        let error = validate_scene_with(&scene, |_| true).unwrap_err();
        assert!(error.contains("needs a valid"), "unexpected error: {error}");
    }

    fn temp_dir(label: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "trit-window-assets-{label}-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn copy_demo_sources(dest: &Path) {
        for relative in [
            "textures/floor.png",
            "textures/stone.png",
            "textures/crystal.png",
            "models/crystal_sentinel.glb",
            "assets.json",
        ] {
            let source = asset_root().join(relative);
            let target = dest.join(relative);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).expect("create fixture parent");
            }
            fs::copy(&source, &target)
                .unwrap_or_else(|error| panic!("copy {}: {error}", source.display()));
        }
    }

    #[test]
    fn demo_cook_project_round_trips_and_hot_reloads_into_cooked_runtime() {
        let temp = temp_dir("cook");
        copy_demo_sources(&temp);
        let config = build_cook_project().expect("build cook project");
        let project_file = temp.join(COOK_PROJECT_RELATIVE);
        let report = cook_project(&config, &project_file).expect("cook temp project");
        assert_eq!(report.manifest.len(), 5);
        assert_eq!(report.cooked.len(), 5);
        assert!(report.reused.is_empty());
        assert!(project_file.exists());
        let paths = config.resolve_paths_for_file(&project_file);
        assert!(paths.manifest.exists());

        let second = cook_project(&config, &project_file).expect("second cook reuses cache");
        assert_eq!(second.manifest.len(), 5);
        assert!(second.cooked.is_empty(), "unchanged sources must reuse");
        assert_eq!(second.reused.len(), 5);

        let mut runtime =
            CookedAssetRuntime::new(&paths.cache, &paths.manifest).expect("load cooked runtime");
        assert_eq!(runtime.generation(), 1);
        assert_eq!(runtime.assets().texture_ids(), &[1, 2, 3]);
        assert_eq!(runtime.assets().model_ids(), &[1]);
        assert_eq!(
            runtime.assets().material_ids(),
            &[1, 2, 10, 11, 12, 13, 14, 15, 16, 17]
        );

        let manifest_source = temp.join("assets.json");
        let original = fs::read_to_string(&manifest_source).expect("read manifest source");
        let modified = original.replacen(
            "\"emissive_strength\": 1.35",
            "\"emissive_strength\": 1.6",
            1,
        );
        assert_ne!(original, modified);
        fs::write(&manifest_source, modified).expect("edit manifest source");
        let recooked = cook_project(&config, &project_file).expect("recook manifest");
        assert_eq!(recooked.cooked, vec![manifest_guid()]);
        assert_eq!(recooked.reused.len(), 4);

        let switched = runtime
            .poll_and_apply(|library| {
                if library.materials.get(10).is_some() {
                    Ok(())
                } else {
                    Err("material 10 missing from candidate".to_owned())
                }
            })
            .expect("hot switch")
            .expect("manifest changed");
        assert_eq!(switched.generation, 2);
        assert!(switched.backend_applied);
        assert!(switched.changes.iter().any(|change| {
            change.guid == manifest_guid()
                && change.kind == trit_cook_lssmj::CookedAssetChangeKind::Updated
        }));
        let material = runtime.library().materials.get(10).expect("material 10");
        assert!((material.emissive_strength - 1.6).abs() < 1.0e-6);
        assert!(
            runtime
                .poll_and_apply(|_| Ok(()))
                .expect("poll after switch")
                .is_none()
        );
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn cook_project_writes_canonical_text_with_manifest_dependencies() {
        let config = build_cook_project().expect("build cook project");
        let text = config.try_to_text().expect("canonical project text");
        let parsed = ProjectConfig::from_text(&text).expect("parse canonical project");
        assert_eq!(parsed, config);
        assert!(text.starts_with("trit-cook-project 1\n"));
        assert!(
            text.contains("dep 55555555555555555555555555555555 11111111111111111111111111111111")
        );
        assert!(text.contains("setting 44444444444444444444444444444444 model_id \"1\""));
        assert!(text.contains("setting 33333333333333333333333333333333 texture_id \"3\""));
    }
}
