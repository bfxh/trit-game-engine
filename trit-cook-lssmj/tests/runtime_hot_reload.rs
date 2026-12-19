//! Hot-reload tests for `LssmjAssetHotReload`: atomic replacement of the LSSMJ
//! runtime assets, error retention and recovery.
//!
//! Every test writes only below a unique `D:/tmp/trit-cook-lssmj-*` directory
//! that is removed when the test's `TempDir` guard drops.

mod common;

use std::fs;

use lssmj_assets::{AssetManifest, ImageAsset, ModelId, TextureId};
use trit_assets::RuntimeAssetLibrary;
use trit_cook::SourceRecord;
use trit_cook_lssmj::{
    LssmjAssetHotReload, LssmjLoadError, PNG_IMPORTER_NAME, PNG_TEXTURE_ID_SETTING,
};

use common::{FIXTURE_MATERIAL_IDS, RuntimeProject, STONE_TEXTURE_ID, importer_id, read_fixture};

/// `assets/assets.json` as text.
fn assets_json_text() -> String {
    String::from_utf8(read_fixture("assets.json")).expect("assets.json is UTF-8")
}

/// Returns `assets.json` with an extra material `asset = 20` bound to texture 3
/// and model 1.
fn assets_json_with_material_20() -> Vec<u8> {
    let original = assets_json_text();
    let marker = "\n  ]\n}";
    let position = original
        .rfind(marker)
        .expect("assets.json ends with the materials array");
    let extra = r#",
    {
      "asset": 20,
      "base_color": [0.9, 0.8, 0.1, 1.0],
      "metallic": 0.5,
      "roughness": 0.25,
      "emissive": [0.0, 0.0, 0.0],
      "emissive_strength": 0.0,
      "texture": 3,
      "model": 1,
      "uv_scale": 4.0
    }"#;
    format!(
        "{}{}{}",
        &original[..position],
        extra,
        &original[position..]
    )
    .into_bytes()
}

/// Removes the `texture_id` setting from the stone texture record.
fn strip_stone_texture_id(project: &mut RuntimeProject) {
    project
        .db
        .update(SourceRecord::new(
            project.stone_guid,
            "textures/stone.png",
            importer_id(PNG_IMPORTER_NAME),
        ))
        .expect("update stone record without texture_id");
}

/// Restores the stone texture record with `texture_id = 2`.
fn restore_stone_texture_id(project: &mut RuntimeProject) {
    project
        .db
        .update(
            SourceRecord::new(
                project.stone_guid,
                "textures/stone.png",
                importer_id(PNG_IMPORTER_NAME),
            )
            .with_setting(PNG_TEXTURE_ID_SETTING, STONE_TEXTURE_ID.to_string()),
        )
        .expect("restore stone record with texture_id");
}

#[test]
fn hot_reload_swaps_assets_atomically_when_manifest_changes() {
    let mut project = RuntimeProject::new("hot-swap");
    let mut hot = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect("initial hot reload");
    assert_eq!(hot.manifest_path(), project.manifest_path.as_path());
    assert!(hot.last_error().is_none());
    assert_eq!(hot.assets().texture_count(), 3);
    assert_eq!(hot.assets().model_count(), 1);
    assert_eq!(hot.assets().material_count(), 10);
    assert_eq!(hot.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert!(hot.library().validate().is_ok());
    assert_eq!(hot.runtime_library().len(), 5);
    assert_eq!(hot.runtime_hot_reload().last_error(), None);

    // Unchanged manifest: no reload, no error.
    assert_eq!(hot.poll().expect("unchanged poll"), None);
    assert!(hot.last_error().is_none());

    // Change two sources: floor.png becomes the 8x8 white fixture and
    // assets.json gains material 20.
    fs::write(
        project.root.join("textures/floor.png"),
        read_fixture("textures/white.png"),
    )
    .expect("replace floor source");
    fs::write(
        project.root.join("assets.json"),
        assets_json_with_material_20(),
    )
    .expect("update assets.json source");
    let cook_report = project.cook_and_save();
    assert!(cook_report.cooked.contains(&project.floor_guid));
    assert!(cook_report.cooked.contains(&project.material_manifest_guid));

    let report = hot
        .poll()
        .expect("changed poll succeeds")
        .expect("manifest changed");
    assert_eq!(
        report.reload.updated,
        vec![project.floor_guid, project.material_manifest_guid]
    );
    assert!(report.reload.added.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(report.textures, 3);
    assert_eq!(report.models, 1);
    assert_eq!(report.materials, 11);
    assert!(hot.last_error().is_none());

    // The new library reflects both changes.
    let library = hot.library();
    assert!(library.validate().is_ok());
    assert_eq!(hot.assets().texture_ids(), &[1, 2, 3]);
    assert_eq!(hot.assets().model_ids(), &[1]);
    assert_eq!(
        hot.assets().material_ids(),
        &[1, 2, 10, 11, 12, 13, 14, 15, 16, 17, 20]
    );
    let floor = library
        .textures
        .get(TextureId(1))
        .expect("floor texture loaded");
    assert_eq!((floor.width, floor.height), (8, 8));
    assert!(floor.rgba8.iter().all(|&byte| byte == 255));
    let white = ImageAsset::from_png(&read_fixture("textures/white.png")).expect("white png");
    assert_eq!(floor.rgba8, white.rgba8);
    // Untouched textures keep their previous pixels.
    let stone = library
        .textures
        .get(TextureId(2))
        .expect("stone texture loaded");
    let stone_direct =
        ImageAsset::from_png(&read_fixture("textures/stone.png")).expect("stone png");
    assert_eq!((stone.width, stone.height), (96, 96));
    assert_eq!(stone.rgba8, stone_direct.rgba8);
    assert!(library.contains_material(20));
    assert!(library.contains_material(10));
    assert_eq!(library.model_id_for_asset(20), Some(ModelId(1)));
    let updated_text = String::from_utf8(assets_json_with_material_20()).expect("utf8");
    let updated_manifest = AssetManifest::from_json(&updated_text).expect("updated json parses");
    for asset_id in [10u64, 20] {
        let expected = updated_manifest
            .materials
            .iter()
            .find(|entry| entry.asset == asset_id)
            .unwrap_or_else(|| panic!("material {asset_id} in updated manifest"));
        assert_eq!(
            library.materials.get(asset_id),
            Some(&expected.to_material_spec()),
            "material {asset_id} fields"
        );
    }

    // Further polls without file changes return None; the updated ids stay.
    assert_eq!(hot.poll().expect("second unchanged poll"), None);
    assert!(hot.last_error().is_none());
    assert_eq!(
        hot.library().material_ids(),
        vec![1, 2, 10, 11, 12, 13, 14, 15, 16, 17, 20]
    );
}

#[test]
fn hot_reload_runtime_failure_keeps_old_library_and_recovers() {
    let project = RuntimeProject::new("hot-runtime-fail");
    let saved_manifest = fs::read(&project.manifest_path).expect("read valid manifest");
    let mut hot = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect("initial hot reload");
    let floor_direct =
        ImageAsset::from_png(&read_fixture("textures/floor.png")).expect("floor png");

    // Break the manifest file on disk.
    fs::write(&project.manifest_path, b"not a cook manifest\n").expect("write broken manifest");
    let error = hot.poll().expect_err("broken manifest fails");
    let text = error.to_string();
    match &error {
        LssmjLoadError::HotReload(message) => {
            assert!(
                message.contains("invalid cook manifest"),
                "message: {message}"
            );
        }
        other => panic!("expected HotReload, got {other:?}"),
    }
    assert_eq!(hot.last_error(), Some(text.as_str()));
    assert!(hot.runtime_hot_reload().last_error().is_some());

    // A new watcher cannot start from the broken manifest either.
    let initial = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect_err("broken initial manifest fails");
    assert!(
        matches!(initial, LssmjLoadError::AssetLibrary(_)),
        "{initial:?}"
    );

    // The previous LSSMJ library is untouched.
    assert!(hot.library().validate().is_ok());
    assert_eq!(hot.assets().texture_count(), 3);
    assert_eq!(hot.assets().model_count(), 1);
    assert_eq!(hot.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    let floor = hot
        .library()
        .textures
        .get(TextureId(1))
        .expect("floor texture loaded");
    assert_eq!((floor.width, floor.height), (128, 128));
    assert_eq!(floor.rgba8, floor_direct.rgba8);

    // The unchanged bad file does not retrigger work; last_error is kept.
    assert_eq!(hot.poll().expect("unchanged bad manifest"), None);
    assert!(hot.last_error().is_some());

    // Restoring the valid manifest recovers and clears the error.
    fs::write(&project.manifest_path, &saved_manifest).expect("restore manifest");
    let report = hot
        .poll()
        .expect("restored manifest reloads")
        .expect("fingerprint changed");
    assert!(report.reload.added.is_empty());
    assert!(report.reload.updated.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(report.textures, 3);
    assert_eq!(report.models, 1);
    assert_eq!(report.materials, 10);
    assert!(hot.last_error().is_none());
    assert!(hot.runtime_hot_reload().last_error().is_none());
    assert_eq!(hot.library().material_ids(), FIXTURE_MATERIAL_IDS.to_vec());
}

#[test]
fn hot_reload_lssmj_failure_is_atomic_and_recovers_on_next_poll() {
    let mut project = RuntimeProject::new("hot-lssmj-fail");
    let original_manifest = project.manifest.clone();
    let mut hot = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect("initial hot reload");
    let stone_direct =
        ImageAsset::from_png(&read_fixture("textures/stone.png")).expect("stone png");

    // Re-cook with the stone texture no longer declaring a texture_id.
    strip_stone_texture_id(&mut project);
    let cook_report = project.cook_and_save();
    assert_eq!(cook_report.cooked, vec![project.stone_guid]);
    assert_ne!(project.manifest, original_manifest);

    let error = hot.poll().expect_err("LSSMJ conversion fails");
    let text = error.to_string();
    match &error {
        LssmjLoadError::MissingTextureId { entry } => {
            assert_eq!(*entry, project.stone_guid);
        }
        other => panic!("expected MissingTextureId, got {other:?}"),
    }
    assert!(text.contains("texture_id"), "message: {text}");
    assert_eq!(hot.last_error(), Some(text.as_str()));

    // The runtime layer accepted the new manifest, the LSSMJ layer did not.
    assert_eq!(
        hot.runtime_hot_reload().library().manifest(),
        &project.manifest
    );
    assert!(hot.runtime_hot_reload().last_error().is_none());
    assert_eq!(hot.assets().source_guids().len(), 5);
    assert_eq!(hot.assets().texture_ids(), &[1, 2, 3]);
    assert_eq!(hot.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    let stone = hot
        .library()
        .textures
        .get(TextureId(2))
        .expect("old stone texture loaded");
    assert_eq!((stone.width, stone.height), (96, 96));
    assert_eq!(stone.rgba8, stone_direct.rgba8);
    assert!(hot.library().validate().is_ok());

    // Same unchanged manifest again: Ok(None), error retained.
    assert_eq!(
        hot.poll().expect("unchanged manifest after LSSMJ failure"),
        None
    );
    assert!(hot.last_error().is_some());
    assert_eq!(
        hot.runtime_hot_reload().library().manifest(),
        &project.manifest
    );

    // Fix the source, re-cook and save the manifest: the next poll recovers.
    restore_stone_texture_id(&mut project);
    let cook_report = project.cook_and_save();
    assert_eq!(cook_report.cooked, vec![project.stone_guid]);
    assert_eq!(project.manifest, original_manifest);
    let report = hot
        .poll()
        .expect("fixed manifest reloads")
        .expect("manifest content changed back");
    assert_eq!(report.reload.updated, vec![project.stone_guid]);
    assert!(report.reload.added.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.textures, 3);
    assert_eq!(report.models, 1);
    assert_eq!(report.materials, 10);
    assert!(hot.last_error().is_none());
    assert_eq!(
        hot.runtime_hot_reload().library().manifest(),
        &original_manifest
    );
    assert_eq!(hot.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    let stone = hot
        .library()
        .textures
        .get(TextureId(2))
        .expect("stone texture restored");
    assert_eq!(stone.rgba8, stone_direct.rgba8);
    assert!(hot.library().validate().is_ok());
}

#[test]
fn hot_reload_reload_now_recovers_after_cache_artifact_is_restored() {
    let mut project = RuntimeProject::new("hot-cache-restore");
    let mut hot = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect("initial hot reload");

    // Update assets.json to add material 20 and re-cook.
    fs::write(
        project.root.join("assets.json"),
        assets_json_with_material_20(),
    )
    .expect("update assets.json source");
    project.cook_and_save();

    // Remove the cached `manifest` artifact the new manifest references.
    let manifest_entry = project
        .manifest
        .get(project.material_manifest_guid)
        .expect("manifest entry");
    let manifest_artifact = manifest_entry
        .artifacts
        .iter()
        .find(|artifact| artifact.label == "manifest")
        .expect("manifest artifact");
    let cached_bytes = project
        .cache
        .get(&manifest_artifact.hash)
        .expect("read cached manifest artifact")
        .expect("manifest artifact exists");
    fs::remove_file(project.cache.artifact_path(&manifest_artifact.hash))
        .expect("remove cached manifest artifact");
    assert!(!project.cache.contains(&manifest_artifact.hash));

    let error = hot.poll().expect_err("missing cache artifact fails");
    let text = error.to_string();
    assert!(matches!(error, LssmjLoadError::HotReload(_)), "{error:?}");
    assert!(text.contains("missing"), "message: {text}");
    assert_eq!(hot.last_error(), Some(text.as_str()));
    assert_eq!(hot.assets().material_count(), 10);
    assert!(!hot.library().contains_material(20));
    assert!(hot.runtime_hot_reload().last_error().is_some());
    assert_ne!(hot.runtime_library().manifest(), &project.manifest);

    // Restore the cached artifact without touching the manifest file.
    let restored = project
        .cache
        .put(&cached_bytes)
        .expect("restore cached artifact");
    assert_eq!(restored, manifest_artifact.hash);

    let report = hot
        .reload_now()
        .expect("forced reload succeeds after restore");
    assert_eq!(report.reload.updated, vec![project.material_manifest_guid]);
    assert!(report.reload.added.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(report.textures, 3);
    assert_eq!(report.models, 1);
    assert_eq!(report.materials, 11);
    assert!(hot.last_error().is_none());
    assert!(hot.runtime_hot_reload().last_error().is_none());
    assert!(hot.library().contains_material(20));
    assert_eq!(hot.library().model_id_for_asset(20), Some(ModelId(1)));
    assert_eq!(
        hot.assets().material_ids(),
        &[1, 2, 10, 11, 12, 13, 14, 15, 16, 17, 20]
    );
    assert!(hot.library().validate().is_ok());

    // Forcing another reload without any change verifies everything again.
    let report = hot.reload_now().expect("forced reload without changes");
    assert!(report.reload.added.is_empty());
    assert!(report.reload.updated.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(report.textures, 3);
    assert_eq!(report.models, 1);
    assert_eq!(report.materials, 11);
    assert!(hot.last_error().is_none());
}

#[test]
fn hot_reload_new_rejects_missing_and_unconvertible_initial_manifests() {
    // Missing manifest file: the runtime layer rejects the initial load.
    let project = RuntimeProject::new("hot-initial-missing-file");
    fs::remove_file(&project.manifest_path).expect("remove manifest file");
    let error = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect_err("missing manifest file fails");
    assert!(
        matches!(error, LssmjLoadError::AssetLibrary(_)),
        "{error:?}"
    );

    // Unconvertible initial manifest: the runtime layer accepts it, the LSSMJ
    // conversion fails, so no watcher is created.
    let mut project = RuntimeProject::new("hot-initial-unconvertible");
    strip_stone_texture_id(&mut project);
    project.cook_and_save();
    let error = LssmjAssetHotReload::new(&project.cache_root, &project.manifest_path)
        .expect_err("unconvertible initial manifest fails");
    match &error {
        LssmjLoadError::MissingTextureId { entry } => assert_eq!(*entry, project.stone_guid),
        other => panic!("expected MissingTextureId, got {other:?}"),
    }
    let runtime = RuntimeAssetLibrary::load(&project.cache_root, &project.manifest_path)
        .expect("runtime layer loads the manifest file");
    assert_eq!(runtime.len(), 5);
}
