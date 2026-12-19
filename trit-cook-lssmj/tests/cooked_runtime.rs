//! Integration tests for [`CookedAssetRuntime`]: GUID index queries, reference
//! counting, atomic manifest switches with backend callbacks, pending retry
//! and dependency-closure unloading.
//!
//! Every test writes only below a unique `D:/tmp/trit-cook-lssmj-*` directory
//! that is removed when the test's `TempDir` guard drops.

mod common;

use std::cell::Cell;
use std::fs;

use lssmj_assets::{ImageAsset, ModelId, TextureId};
use lssmj_scene_wgpu::SceneWgpuBackend;
use trit_cook::SourceRecord;
use trit_cook_lssmj::{
    CookedApplyReport, CookedAssetChange, CookedAssetChangeKind, CookedAssetRuntime,
    LoadedAssetKind, LssmjLoadError, PNG_IMPORTER_NAME, PNG_RGBA8_LABEL, PNG_TEXTURE_ID_SETTING,
};

use common::{
    FIXTURE_MATERIAL_IDS, FLOOR_TEXTURE_ID, RuntimeProject, STONE_TEXTURE_ID, guid, importer_id,
    read_fixture, test_guid,
};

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

/// Writes `assets.json` with material 20 added and re-cooks the project.
fn add_material_20(project: &mut RuntimeProject) {
    fs::write(
        project.root.join("assets.json"),
        assets_json_with_material_20(),
    )
    .expect("update assets.json source");
    let report = project.cook_and_save();
    assert!(
        report.cooked.contains(&project.material_manifest_guid),
        "material manifest must be re-cooked: {:?}",
        report.cooked
    );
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

/// Re-registers the `assets.json` material manifest source and re-cooks.
fn register_material_manifest(project: &mut RuntimeProject) {
    project
        .db
        .register(SourceRecord::new(
            project.material_manifest_guid,
            "assets.json",
            importer_id("material-manifest"),
        ))
        .expect("register material manifest");
    let report = project.cook_and_save();
    assert!(
        report.cooked.contains(&project.material_manifest_guid),
        "material manifest must be re-cooked: {:?}",
        report.cooked
    );
}

#[test]
fn runtime_initial_load_builds_guid_index_and_reverse_maps() {
    let project = RuntimeProject::new("rt-index");
    let runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.manifest_path(), project.manifest_path.as_path());
    assert!(runtime.last_error().is_none());
    assert_eq!(runtime.total_refs(), 0);
    assert!(runtime.referenced_guids().is_empty());
    assert_eq!(runtime.references(project.floor_guid), 0);

    let assets = runtime.assets();
    assert_eq!(assets.texture_count(), 3);
    assert_eq!(assets.model_count(), 1);
    assert_eq!(assets.material_count(), 10);
    assert_eq!(assets.texture_ids(), &[1, 2, 3]);
    assert_eq!(assets.model_ids(), &[1]);
    assert_eq!(assets.material_ids(), &FIXTURE_MATERIAL_IDS);
    assert_eq!(assets.numeric_material_ids(), FIXTURE_MATERIAL_IDS);
    assert!(runtime.library().validate().is_ok());

    let expected_sources = vec![
        project.floor_guid,
        project.stone_guid,
        project.crystal_guid,
        project.model_guid,
        project.material_manifest_guid,
    ];
    assert_eq!(assets.source_guids(), expected_sources.as_slice());
    assert_eq!(
        assets
            .asset_infos()
            .map(|info| info.guid)
            .collect::<Vec<_>>(),
        expected_sources
    );

    let floor_info = assets.asset_info(project.floor_guid).expect("floor info");
    assert_eq!(floor_info.guid, project.floor_guid);
    assert_eq!(floor_info.kind, LoadedAssetKind::Texture { texture_id: 1 });
    assert!(floor_info.dependencies.is_empty());

    let stone_info = assets.asset_info(project.stone_guid).expect("stone info");
    assert_eq!(stone_info.kind, LoadedAssetKind::Texture { texture_id: 2 });
    assert!(stone_info.dependencies.is_empty());

    let crystal_info = assets
        .asset_info(project.crystal_guid)
        .expect("crystal info");
    assert_eq!(
        crystal_info.kind,
        LoadedAssetKind::Texture { texture_id: 3 }
    );
    assert!(crystal_info.dependencies.is_empty());

    let model_info = assets.asset_info(project.model_guid).expect("model info");
    assert_eq!(model_info.kind, LoadedAssetKind::Model { model_id: 1 });
    assert!(model_info.dependencies.is_empty());

    let manifest_info = assets
        .asset_info(project.material_manifest_guid)
        .expect("manifest info");
    assert_eq!(
        manifest_info.kind,
        LoadedAssetKind::MaterialManifest {
            material_ids: FIXTURE_MATERIAL_IDS.to_vec(),
            texture_ids: vec![1, 2, 3],
            model_ids: vec![1],
        }
    );
    assert_eq!(
        manifest_info.dependencies,
        vec![
            project.floor_guid,
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
        ]
    );

    // GUID -> numeric id.
    assert_eq!(assets.texture_id_guid(1), Some(project.floor_guid));
    assert_eq!(assets.texture_id_guid(2), Some(project.stone_guid));
    assert_eq!(assets.texture_id_guid(3), Some(project.crystal_guid));
    assert_eq!(assets.texture_id_guid(4), None);
    assert_eq!(assets.model_id_guid(1), Some(project.model_guid));
    assert_eq!(assets.model_id_guid(2), None);
    for material_id in FIXTURE_MATERIAL_IDS {
        assert_eq!(
            assets.material_guid(material_id),
            Some(project.material_manifest_guid),
            "material {material_id} guid"
        );
    }
    assert_eq!(assets.material_guid(3), None);
    assert_eq!(assets.material_guid(999), None);

    // Numeric id -> GUID (reverse helpers).
    assert_eq!(assets.guid_for_texture(1), Some(project.floor_guid));
    assert_eq!(assets.guid_for_texture(2), Some(project.stone_guid));
    assert_eq!(assets.guid_for_texture(3), Some(project.crystal_guid));
    assert_eq!(assets.guid_for_texture(99), None);
    assert_eq!(assets.guid_for_model(1), Some(project.model_guid));
    assert_eq!(assets.guid_for_model(7), None);
    for material_id in FIXTURE_MATERIAL_IDS {
        assert_eq!(
            assets.guid_for_material(material_id),
            Some(project.material_manifest_guid)
        );
    }
    assert_eq!(assets.guid_for_material(3), None);

    let unknown = test_guid(0xee);
    assert!(assets.asset_info(unknown).is_none());
    assert!(
        runtime
            .assets()
            .asset_info(guid("99999999999999999999999999999999"))
            .is_none()
    );
}

#[test]
fn runtime_acquire_release_and_refcount_errors() {
    let project = RuntimeProject::new("rt-refs");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");

    assert_eq!(
        runtime.acquire(project.floor_guid).expect("acquire floor"),
        1
    );
    assert_eq!(
        runtime.acquire(project.floor_guid).expect("acquire floor"),
        2
    );
    assert_eq!(
        runtime.acquire(project.stone_guid).expect("acquire stone"),
        1
    );
    assert_eq!(runtime.references(project.floor_guid), 2);
    assert_eq!(runtime.references(project.stone_guid), 1);
    assert_eq!(runtime.references(project.crystal_guid), 0);
    assert_eq!(runtime.total_refs(), 3);
    assert_eq!(
        runtime.referenced_guids(),
        vec![project.floor_guid, project.stone_guid]
    );

    assert_eq!(runtime.release(project.floor_guid).expect("release"), 1);
    assert_eq!(runtime.release(project.floor_guid).expect("release"), 0);
    assert_eq!(runtime.release(project.stone_guid).expect("release"), 0);
    assert_eq!(runtime.total_refs(), 0);
    assert!(runtime.referenced_guids().is_empty());
    assert_eq!(runtime.references(project.floor_guid), 0);

    // Releasing without an outstanding reference fails without changes.
    let underflow = runtime
        .release(project.floor_guid)
        .expect_err("release underflow");
    match &underflow {
        LssmjLoadError::RefsUnderflow(guid) => assert_eq!(*guid, project.floor_guid),
        other => panic!("expected RefsUnderflow, got {other:?}"),
    }
    let text = underflow.to_string();
    assert!(text.contains("no outstanding references"), "{text}");
    assert_eq!(runtime.last_error(), Some(text.as_str()));
    assert_eq!(runtime.references(project.floor_guid), 0);
    assert_eq!(runtime.total_refs(), 0);
    assert!(runtime.referenced_guids().is_empty());

    // Unknown GUIDs fail for both acquire and release without changes.
    let unknown = test_guid(0xee);
    let err = runtime.acquire(unknown).expect_err("acquire unknown");
    match &err {
        LssmjLoadError::UnknownGuid(guid) => assert_eq!(*guid, unknown),
        other => panic!("expected UnknownGuid, got {other:?}"),
    }
    assert_eq!(runtime.last_error(), Some(err.to_string().as_str()));
    assert_eq!(runtime.references(unknown), 0);
    assert_eq!(runtime.total_refs(), 0);

    let err = runtime.release(unknown).expect_err("release unknown");
    assert!(matches!(err, LssmjLoadError::UnknownGuid(guid) if guid == unknown));
    assert_eq!(runtime.last_error(), Some(err.to_string().as_str()));
    assert_eq!(runtime.references(unknown), 0);
    assert_eq!(runtime.total_refs(), 0);

    // Known GUIDs still work after errors.
    assert_eq!(
        runtime.acquire(project.floor_guid).expect("acquire floor"),
        1
    );
    assert_eq!(runtime.total_refs(), 1);

    // `retain_all` retains every loaded source GUID.
    let mut fresh =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(fresh.retain_all().expect("retain all"), 5);
    assert_eq!(fresh.total_refs(), 5);
    assert_eq!(
        fresh.referenced_guids(),
        vec![
            project.floor_guid,
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
            project.material_manifest_guid,
        ]
    );
    let report = fresh.unload_unreferenced().expect("unload keeps all");
    assert!(report.unloaded_guids.is_empty());
    assert_eq!(
        report.kept_guids,
        vec![
            project.floor_guid,
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
            project.material_manifest_guid,
        ]
    );
    assert!(report.removed_textures.is_empty());
    assert!(report.removed_models.is_empty());
    assert!(report.removed_materials.is_empty());
    assert_eq!(fresh.generation(), 1);
}

#[test]
fn runtime_poll_none_and_forced_reload_and_apply() {
    let project = RuntimeProject::new("rt-reload-unchanged");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);

    assert!(runtime.poll().expect("unchanged poll").is_none());
    assert_eq!(runtime.generation(), 1);

    let mut callback_calls = 0u32;
    let report = runtime
        .reload_and_apply(|library| {
            callback_calls += 1;
            assert!(library.validate().is_ok());
            assert_eq!(library.material_ids().len(), 10);
            assert_eq!(library.model_id_for_asset(10), Some(ModelId(1)));
            Ok(())
        })
        .expect("reload_and_apply");
    assert_eq!(callback_calls, 1);
    assert_eq!(report.generation, 2);
    assert!(report.changes.is_empty());
    assert!(report.reload.added.is_empty());
    assert!(report.reload.updated.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 10)
    );
    assert!(report.missing_refs.is_empty());
    assert!(report.backend_applied);
    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.total_refs(), 1);
    assert!(runtime.last_error().is_none());

    // `reload_now_and_apply` is the same operation and increments again.
    let report = runtime
        .reload_now_and_apply(|library| {
            assert!(library.validate().is_ok());
            Ok(())
        })
        .expect("reload_now_and_apply");
    assert_eq!(report.generation, 3);
    assert!(report.changes.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert!(report.backend_applied);
    assert_eq!(runtime.generation(), 3);
    assert_eq!(runtime.references(project.floor_guid), 1);

    // Unchanged manifest afterwards: nothing to do.
    assert!(runtime.poll().expect("unchanged poll").is_none());
    assert_eq!(runtime.generation(), 3);
    assert_eq!(runtime.references(project.floor_guid), 1);
}

#[test]
fn runtime_poll_and_apply_switches_assets_and_reports_changes() {
    let mut project = RuntimeProject::new("rt-switch");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);
    assert_eq!(runtime.acquire(project.stone_guid).expect("acquire"), 1);

    // Change floor.png to the 8x8 white fixture and add material 20.
    fs::write(
        project.root.join("textures/floor.png"),
        read_fixture("textures/white.png"),
    )
    .expect("replace floor source");
    add_material_20(&mut project);

    let calls = Cell::new(0u32);
    let report = runtime
        .poll_and_apply(|library| {
            calls.set(calls.get() + 1);
            assert!(library.validate().is_ok(), "new library must be valid");
            assert!(library.contains_material(20));
            assert_eq!(library.material_ids().len(), 11);
            assert_eq!(library.model_id_for_asset(20), Some(ModelId(1)));
            Ok(())
        })
        .expect("poll_and_apply")
        .expect("manifest changed");
    assert_eq!(calls.get(), 1);

    assert_eq!(report.generation, 2);
    assert_eq!(
        report.changes,
        vec![
            CookedAssetChange {
                guid: project.floor_guid,
                kind: CookedAssetChangeKind::Updated,
            },
            CookedAssetChange {
                guid: project.material_manifest_guid,
                kind: CookedAssetChangeKind::Updated,
            },
        ]
    );
    assert_eq!(
        report.reload.updated,
        vec![project.floor_guid, project.material_manifest_guid]
    );
    assert!(report.reload.added.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 11)
    );
    assert!(report.missing_refs.is_empty());
    assert!(report.backend_applied);

    // The new library is active and the references are retained.
    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.references(project.stone_guid), 1);
    assert_eq!(runtime.total_refs(), 2);
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.library().contains_material(20));
    assert_eq!(runtime.library().model_id_for_asset(20), Some(ModelId(1)));
    assert_eq!(
        runtime.assets().material_ids(),
        &[1, 2, 10, 11, 12, 13, 14, 15, 16, 17, 20]
    );
    let floor = runtime
        .library()
        .textures
        .get(TextureId(1))
        .expect("floor texture");
    assert_eq!((floor.width, floor.height), (8, 8));
    assert!(floor.rgba8.iter().all(|&byte| byte == 255));
    let white = ImageAsset::from_png(&read_fixture("textures/white.png")).expect("white png");
    assert_eq!(floor.rgba8, white.rgba8);
    assert!(runtime.last_error().is_none());
    assert!(!runtime.has_pending_switch());

    // Unchanged manifest: no callback, no report.
    let report = runtime
        .poll_and_apply(|_| panic!("apply callback must not run for an unchanged manifest"))
        .expect("unchanged poll");
    assert!(report.is_none());
    assert_eq!(runtime.generation(), 2);
}

#[test]
fn runtime_apply_failure_is_atomic_and_pending_retry_succeeds() {
    let mut project = RuntimeProject::new("rt-apply-fail");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);
    add_material_20(&mut project);

    let calls = Cell::new(0u32);
    let error = runtime
        .poll_and_apply(|library| {
            calls.set(calls.get() + 1);
            assert!(library.contains_material(20));
            Err("backend offline".to_string())
        })
        .expect_err("apply failure");
    assert_eq!(calls.get(), 1);
    match &error {
        LssmjLoadError::Backend(message) => assert_eq!(message, "backend offline"),
        other => panic!("expected Backend, got {other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("backend offline"), "{text}");
    assert_eq!(runtime.last_error(), Some(text.as_str()));

    // Old assets stay active; generation and refs are unchanged.
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().material_count(), 10);
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert!(!runtime.library().contains_material(20));
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.total_refs(), 1);
    assert!(runtime.has_pending_switch());

    // Retrying through `poll_and_apply` applies the pending switch even though
    // the manifest file itself did not change again.
    let retry_calls = Cell::new(0u32);
    let report = runtime
        .poll_and_apply(|library| {
            retry_calls.set(retry_calls.get() + 1);
            assert!(library.contains_material(20));
            assert_eq!(library.material_ids().len(), 11);
            Ok(())
        })
        .expect("pending retry poll")
        .expect("pending switch is armed");
    assert_eq!(retry_calls.get(), 1);
    assert_eq!(report.generation, 2);
    assert!(report.backend_applied);
    assert_eq!(
        report.changes,
        vec![CookedAssetChange {
            guid: project.material_manifest_guid,
            kind: CookedAssetChangeKind::Updated,
        }]
    );
    assert_eq!(report.reload.updated, vec![project.material_manifest_guid]);
    assert!(report.reload.added.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 11)
    );
    assert!(report.missing_refs.is_empty());

    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert!(runtime.library().contains_material(20));
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.last_error().is_none());
    assert!(!runtime.has_pending_switch());

    // The switch is now settled: another poll yields nothing.
    assert!(
        runtime
            .poll_and_apply(|_| panic!("callback must not run after settle"))
            .expect("settled poll")
            .is_none()
    );
}

#[test]
fn runtime_conversion_failure_is_atomic_and_pending_retry_switches_when_fixed() {
    let mut project = RuntimeProject::new("rt-convert-fail");
    let original_manifest = project.manifest.clone();
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);
    assert_eq!(runtime.acquire(project.stone_guid).expect("acquire"), 1);

    // Break the stone texture: the cooked manifest has no texture_id artifact.
    strip_stone_texture_id(&mut project);
    project.cook_and_save();

    let calls = Cell::new(0u32);
    let error = runtime
        .poll_and_apply(|_| {
            calls.set(calls.get() + 1);
            Ok(())
        })
        .expect_err("conversion failure");
    assert_eq!(calls.get(), 0, "apply must not run on conversion failure");
    match &error {
        LssmjLoadError::MissingTextureId { entry } => assert_eq!(*entry, project.stone_guid),
        other => panic!("expected MissingTextureId, got {other:?}"),
    }
    let text = error.to_string();
    assert!(text.contains("texture_id"), "{text}");
    assert_eq!(runtime.last_error(), Some(text.as_str()));

    // Old assets, generation and references are unchanged.
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().texture_ids(), &[1, 2, 3]);
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    let stone = runtime
        .library()
        .textures
        .get(TextureId(2))
        .expect("old stone texture");
    assert_eq!((stone.width, stone.height), (96, 96));
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.references(project.stone_guid), 1);
    assert!(runtime.has_pending_switch());

    // The pending (still unconvertible) manifest is retried on the next poll
    // before the callback runs.
    let error = runtime
        .poll_and_apply(|_| panic!("apply must not run on conversion failure"))
        .expect_err("pending conversion still fails");
    assert!(matches!(
        error,
        LssmjLoadError::MissingTextureId { entry } if entry == project.stone_guid
    ));
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().texture_count(), 3);
    assert!(runtime.has_pending_switch());

    // Restore the source and re-cook so the manifest file returns to its
    // original content; the next poll detects the file change and switches.
    restore_stone_texture_id(&mut project);
    project.cook_and_save();
    assert_eq!(project.manifest, original_manifest);

    let calls = Cell::new(0u32);
    let report = runtime
        .poll_and_apply(|library| {
            calls.set(calls.get() + 1);
            assert!(library.validate().is_ok());
            assert_eq!(library.textures.get(TextureId(2)).expect("stone").width, 96);
            Ok(())
        })
        .expect("fixed manifest reloads")
        .expect("manifest changed back");
    assert_eq!(calls.get(), 1);
    assert_eq!(report.generation, 2);
    assert!(report.backend_applied);
    assert!(report.changes.is_empty());
    assert!(report.reload.added.is_empty());
    assert!(report.reload.updated.is_empty());
    assert!(report.reload.removed.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 10)
    );
    assert!(report.missing_refs.is_empty());
    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.references(project.stone_guid), 1);
    assert!(runtime.last_error().is_none());
    assert!(!runtime.has_pending_switch());
}

#[test]
fn runtime_retry_resolves_pending_conversion_failure_after_fix() {
    let mut project = RuntimeProject::new("rt-retry");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");

    strip_stone_texture_id(&mut project);
    project.cook_and_save();
    let error = runtime.poll().expect_err("conversion failure");
    assert!(matches!(
        error,
        LssmjLoadError::MissingTextureId { entry } if entry == project.stone_guid
    ));
    assert_eq!(runtime.generation(), 1);
    assert!(runtime.has_pending_switch());
    assert!(runtime.last_error().is_some());

    restore_stone_texture_id(&mut project);
    project.cook_and_save();

    let report = runtime
        .retry()
        .expect("retry after fix")
        .expect("retry always yields a switch result");
    assert_eq!(report.generation, 2);
    assert!(!report.backend_applied);
    assert!(report.changes.is_empty());
    assert!(report.reload.updated.is_empty());
    assert_eq!(report.reload.artifacts_verified, 13);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 10)
    );
    assert!(report.missing_refs.is_empty());
    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.assets().source_guids().len(), 5);
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.last_error().is_none());
    assert!(!runtime.has_pending_switch());
}

#[test]
fn runtime_manifest_parse_failure_keeps_old_assets_and_recovers() {
    let mut project = RuntimeProject::new("rt-parse-fail");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);

    fs::write(&project.manifest_path, b"not a cook manifest\n").expect("write broken manifest");
    let error = runtime.poll().expect_err("broken manifest fails");
    let text = error.to_string();
    assert!(matches!(error, LssmjLoadError::HotReload(_)), "{error:?}");
    assert!(text.contains("hot reload failed"), "{text}");
    assert_eq!(runtime.last_error(), Some(text.as_str()));
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().source_guids().len(), 5);
    assert_eq!(runtime.assets().texture_ids(), &[1, 2, 3]);
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert!(!runtime.has_pending_switch());

    // A new valid manifest written later is picked up and recovers.
    add_material_20(&mut project);
    let calls = Cell::new(0u32);
    let report = runtime
        .poll_and_apply(|library| {
            calls.set(calls.get() + 1);
            assert!(library.contains_material(20));
            Ok(())
        })
        .expect("recovered poll")
        .expect("manifest changed");
    assert_eq!(calls.get(), 1);
    assert_eq!(report.generation, 2);
    assert!(report.backend_applied);
    assert_eq!(
        report.changes,
        vec![CookedAssetChange {
            guid: project.material_manifest_guid,
            kind: CookedAssetChangeKind::Updated,
        }]
    );
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 11)
    );
    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert!(runtime.library().contains_material(20));
    assert!(runtime.last_error().is_none());
}

#[test]
fn runtime_missing_refs_are_leaked_and_reported_on_hot_switch() {
    let mut project = RuntimeProject::new("rt-leak");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);
    assert_eq!(runtime.acquire(project.stone_guid).expect("acquire"), 1);
    assert_eq!(
        runtime
            .acquire(project.material_manifest_guid)
            .expect("acquire manifest"),
        1
    );
    assert_eq!(runtime.total_refs(), 3);

    // Remove the material manifest source: the manifest entry disappears.
    let removed = project.db.remove(project.material_manifest_guid);
    assert!(removed.is_some());
    project.cook_and_save();

    let report = runtime
        .poll_and_apply(|library| {
            assert!(library.validate().is_ok());
            assert!(library.material_ids().is_empty());
            Ok(())
        })
        .expect("removal poll")
        .expect("manifest changed");
    assert_eq!(report.generation, 2);
    assert!(report.backend_applied);
    assert_eq!(
        report.changes,
        vec![CookedAssetChange {
            guid: project.material_manifest_guid,
            kind: CookedAssetChangeKind::Removed,
        }]
    );
    assert!(report.reload.added.is_empty());
    assert!(report.reload.updated.is_empty());
    assert_eq!(report.reload.removed, vec![project.material_manifest_guid]);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 0)
    );
    assert_eq!(report.missing_refs, vec![project.material_manifest_guid]);

    // The missing GUID's count moved to the leaked table; other refs stay.
    assert_eq!(runtime.references(project.material_manifest_guid), 0);
    assert_eq!(runtime.leaked_references(project.material_manifest_guid), 1);
    assert_eq!(runtime.leaked_guids(), vec![project.material_manifest_guid]);
    assert_eq!(
        runtime.referenced_guids(),
        vec![project.floor_guid, project.stone_guid]
    );
    assert_eq!(runtime.total_refs(), 2);
    assert!(
        runtime
            .assets()
            .asset_info(project.material_manifest_guid)
            .is_none()
    );
    assert_eq!(runtime.assets().source_guids().len(), 4);
    assert!(runtime.library().validate().is_ok());
    assert!(!runtime.library().contains_material(10));

    // Re-adding the manifest reports Added and keeps the existing refs.
    register_material_manifest(&mut project);
    let report = runtime
        .poll_and_apply(|library| {
            assert!(library.validate().is_ok());
            assert_eq!(library.material_ids().len(), 10);
            Ok(())
        })
        .expect("re-add poll")
        .expect("manifest changed");
    assert_eq!(report.generation, 3);
    assert!(report.backend_applied);
    assert_eq!(
        report.changes,
        vec![CookedAssetChange {
            guid: project.material_manifest_guid,
            kind: CookedAssetChangeKind::Added,
        }]
    );
    assert_eq!(report.reload.added, vec![project.material_manifest_guid]);
    assert!(report.reload.updated.is_empty());
    assert!(report.reload.removed.is_empty());
    assert!(report.missing_refs.is_empty());
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 10)
    );
    assert_eq!(runtime.references(project.material_manifest_guid), 0);
    assert_eq!(runtime.leaked_references(project.material_manifest_guid), 1);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.references(project.stone_guid), 1);
    assert_eq!(runtime.total_refs(), 2);
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.last_error().is_none());
}

#[test]
fn runtime_unload_keeps_referenced_asset_and_release_unloads_rest() {
    let project = RuntimeProject::new("rt-unload");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    let floor_direct =
        ImageAsset::from_png(&read_fixture("textures/floor.png")).expect("floor png");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);

    let report = runtime.unload_unreferenced().expect("unload unreferenced");
    assert_eq!(report.kept_guids, vec![project.floor_guid]);
    assert_eq!(
        report.unloaded_guids,
        vec![
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
            project.material_manifest_guid,
        ]
    );
    assert_eq!(report.removed_textures, vec![2, 3]);
    assert_eq!(report.removed_models, vec![1]);
    assert_eq!(report.removed_materials, FIXTURE_MATERIAL_IDS.to_vec());

    // Library now holds only the referenced texture; validate still passes.
    assert_eq!(runtime.generation(), 1, "unload does not change generation");
    assert_eq!(runtime.assets().texture_ids(), &[1]);
    assert!(runtime.assets().model_ids().is_empty());
    assert!(runtime.assets().material_ids().is_empty());
    assert_eq!(runtime.assets().source_guids(), &[project.floor_guid]);
    assert_eq!(runtime.assets().asset_infos().count(), 1);
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.library().textures.get(TextureId(2)).is_none());
    assert!(runtime.library().textures.get(TextureId(3)).is_none());
    assert!(runtime.library().models.get(ModelId(1)).is_none());
    assert!(runtime.library().material_ids().is_empty());
    let floor = runtime
        .library()
        .textures
        .get(TextureId(1))
        .expect("floor still loaded");
    assert_eq!((floor.width, floor.height), (128, 128));
    assert_eq!(floor.rgba8, floor_direct.rgba8);
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.total_refs(), 1);
    assert_eq!(runtime.assets().material_guid(1), None);
    assert_eq!(
        runtime.assets().texture_id_guid(1),
        Some(project.floor_guid)
    );
    assert_eq!(runtime.assets().texture_id_guid(2), None);

    // Unloaded GUIDs are unknown to reference-count operations.
    let error = runtime
        .acquire(project.stone_guid)
        .expect_err("stone was unloaded");
    assert!(matches!(
        error,
        LssmjLoadError::UnknownGuid(guid) if guid == project.stone_guid
    ));
    assert_eq!(runtime.references(project.stone_guid), 0);
    assert_eq!(runtime.total_refs(), 1);

    // Releasing the last reference and unloading again empties the library.
    assert_eq!(runtime.release(project.floor_guid).expect("release"), 0);
    let report = runtime.unload_unreferenced().expect("unload all");
    assert!(report.kept_guids.is_empty());
    assert_eq!(report.unloaded_guids, vec![project.floor_guid]);
    assert_eq!(report.removed_textures, vec![1]);
    assert!(report.removed_models.is_empty());
    assert!(report.removed_materials.is_empty());
    assert!(runtime.assets().is_empty());
    assert_eq!(runtime.assets().texture_count(), 0);
    assert_eq!(runtime.assets().model_count(), 0);
    assert_eq!(runtime.assets().material_count(), 0);
    assert!(runtime.assets().source_guids().is_empty());
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.total_refs(), 0);

    // Polling an unchanged manifest does not resurrect unloaded entries.
    assert!(runtime.poll().expect("poll after unload").is_none());
    assert!(runtime.assets().is_empty());
    assert_eq!(runtime.generation(), 1);

    // Forcing a re-read of the manifest file restores the full library and
    // reports every entry as added relative to the filtered manifest.
    let report = runtime
        .reload_and_apply(|library| {
            assert!(library.validate().is_ok());
            assert_eq!(library.material_ids().len(), 10);
            Ok(())
        })
        .expect("reload restores unloaded entries");
    assert_eq!(report.generation, 2);
    assert!(report.backend_applied);
    let all_guids = vec![
        project.floor_guid,
        project.stone_guid,
        project.crystal_guid,
        project.model_guid,
        project.material_manifest_guid,
    ];
    assert_eq!(report.reload.added, all_guids);
    assert!(report.reload.updated.is_empty());
    assert!(report.reload.removed.is_empty());
    let expected_changes: Vec<CookedAssetChange> = all_guids
        .iter()
        .map(|guid| CookedAssetChange {
            guid: *guid,
            kind: CookedAssetChangeKind::Added,
        })
        .collect();
    assert_eq!(report.changes, expected_changes);
    assert_eq!(
        (report.textures, report.models, report.materials),
        (3, 1, 10)
    );
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert_eq!(runtime.assets().texture_ids(), &[1, 2, 3]);
    assert_eq!(runtime.assets().model_ids(), &[1]);
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.total_refs(), 0);
}

#[test]
fn runtime_unload_keeps_dependency_closure_of_referenced_guid() {
    let mut project = RuntimeProject::new("rt-unload-deps");

    // Make the floor texture source depend on the stone texture source.
    let floor_record = SourceRecord::new(
        project.floor_guid,
        "textures/floor.png",
        importer_id(PNG_IMPORTER_NAME),
    )
    .with_setting(PNG_TEXTURE_ID_SETTING, FLOOR_TEXTURE_ID.to_string())
    .with_dependencies(&[project.stone_guid]);
    project
        .db
        .update(floor_record)
        .expect("update floor record with dependency");
    project.cook_and_save();

    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    let floor_info = runtime
        .assets()
        .asset_info(project.floor_guid)
        .expect("floor info");
    assert_eq!(floor_info.dependencies, vec![project.stone_guid]);

    // Acquiring A (floor) keeps A and its dependency B (stone); the others are
    // unloaded.
    assert_eq!(
        runtime.acquire(project.floor_guid).expect("acquire floor"),
        1
    );
    let report = runtime.unload_unreferenced().expect("unload closure");
    assert_eq!(
        report.kept_guids,
        vec![project.floor_guid, project.stone_guid]
    );
    assert_eq!(
        report.unloaded_guids,
        vec![
            project.crystal_guid,
            project.model_guid,
            project.material_manifest_guid,
        ]
    );
    assert_eq!(report.removed_textures, vec![3]);
    assert_eq!(report.removed_models, vec![1]);
    assert_eq!(report.removed_materials, FIXTURE_MATERIAL_IDS.to_vec());
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().texture_ids(), &[1, 2]);
    assert!(runtime.assets().model_ids().is_empty());
    assert!(runtime.assets().material_ids().is_empty());
    assert_eq!(
        runtime.assets().source_guids(),
        &[project.floor_guid, project.stone_guid]
    );
    assert_eq!(
        runtime.assets().texture_id_guid(1),
        Some(project.floor_guid)
    );
    assert_eq!(
        runtime.assets().texture_id_guid(2),
        Some(project.stone_guid)
    );
    assert_eq!(runtime.assets().texture_id_guid(3), None);
    assert!(runtime.assets().asset_info(project.crystal_guid).is_none());
    assert!(runtime.assets().asset_info(project.model_guid).is_none());
    assert!(
        runtime
            .assets()
            .asset_info(project.material_manifest_guid)
            .is_none()
    );
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.library().textures.get(TextureId(1)).is_some());
    assert!(runtime.library().textures.get(TextureId(2)).is_some());
    assert!(runtime.library().textures.get(TextureId(3)).is_none());
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.references(project.stone_guid), 0);
    assert_eq!(runtime.total_refs(), 1);

    // Releasing A leaves nothing referenced, so the next unload empties the
    // library completely.
    assert_eq!(
        runtime.release(project.floor_guid).expect("release floor"),
        0
    );
    let report = runtime.unload_unreferenced().expect("unload all");
    assert!(report.kept_guids.is_empty());
    assert_eq!(
        report.unloaded_guids,
        vec![project.floor_guid, project.stone_guid]
    );
    assert_eq!(report.removed_textures, vec![1, 2]);
    assert!(report.removed_models.is_empty());
    assert!(report.removed_materials.is_empty());
    assert!(runtime.assets().is_empty());
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.total_refs(), 0);

    // A fresh runtime referencing the material manifest keeps all five GUIDs
    // (manifest + its dependency closure), then unloads everything after the
    // release.
    let mut second =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(
        second
            .acquire(project.material_manifest_guid)
            .expect("acquire manifest"),
        1
    );
    let report = second
        .unload_unreferenced()
        .expect("unload with manifest ref");
    assert!(report.unloaded_guids.is_empty());
    assert_eq!(
        report.kept_guids,
        vec![
            project.floor_guid,
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
            project.material_manifest_guid,
        ]
    );
    assert!(report.removed_textures.is_empty());
    assert!(report.removed_models.is_empty());
    assert!(report.removed_materials.is_empty());
    assert_eq!(second.assets().texture_count(), 3);
    assert_eq!(second.assets().model_count(), 1);
    assert_eq!(second.assets().material_count(), 10);

    assert_eq!(
        second
            .release(project.material_manifest_guid)
            .expect("release manifest"),
        0
    );
    let report = second.unload_unreferenced().expect("unload all");
    assert!(report.kept_guids.is_empty());
    assert_eq!(report.unloaded_guids.len(), 5);
    assert_eq!(report.removed_textures, vec![1, 2, 3]);
    assert_eq!(report.removed_models, vec![1]);
    assert_eq!(report.removed_materials, FIXTURE_MATERIAL_IDS.to_vec());
    assert!(second.assets().is_empty());
    assert!(second.library().validate().is_ok());
}

#[test]
fn runtime_unload_rejects_pending_switch_and_missing_retained_artifacts() {
    // Pending switch: unload is rejected until the pending switch resolves.
    let mut project = RuntimeProject::new("rt-unload-pending");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    add_material_20(&mut project);
    let error = runtime
        .poll_and_apply(|_| Err("gpu reset".to_string()))
        .expect_err("backend failure");
    assert!(matches!(error, LssmjLoadError::Backend(_)), "{error:?}");
    assert!(runtime.has_pending_switch());
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);

    let error = runtime
        .unload_unreferenced()
        .expect_err("unload while pending fails");
    match &error {
        LssmjLoadError::HotReload(message) => {
            assert!(message.contains("pending"), "message: {message}");
        }
        other => panic!("expected HotReload, got {other:?}"),
    }
    assert_eq!(runtime.last_error(), Some(error.to_string().as_str()));
    assert!(runtime.has_pending_switch());
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().material_count(), 10);
    assert_eq!(runtime.references(project.floor_guid), 1);

    // Resolving the pending switch allows unloading again.
    let report = runtime
        .poll_and_apply(|library| {
            assert!(library.contains_material(20));
            Ok(())
        })
        .expect("pending retry")
        .expect("pending switch");
    assert_eq!(report.generation, 2);
    assert_eq!(report.materials, 11);
    let unload = runtime.unload_unreferenced().expect("unload after retry");
    assert_eq!(unload.kept_guids, vec![project.floor_guid]);
    assert_eq!(runtime.assets().texture_ids(), &[1]);
    assert!(runtime.library().validate().is_ok());
    assert!(runtime.last_error().is_none());
    assert_eq!(runtime.generation(), 2);
    assert_eq!(runtime.references(project.floor_guid), 1);

    // Missing cached artifact of a retained GUID: unload fails and keeps the
    // old assets intact.
    let project = RuntimeProject::new("rt-unload-missing-artifact");
    let mut runtime =
        CookedAssetRuntime::new(&project.cache_root, &project.manifest_path).expect("runtime");
    assert_eq!(runtime.acquire(project.floor_guid).expect("acquire"), 1);
    let entry = project
        .manifest
        .get(project.floor_guid)
        .expect("floor manifest entry");
    let artifact = entry
        .artifacts
        .iter()
        .find(|artifact| artifact.label == PNG_RGBA8_LABEL)
        .expect("floor rgba8 artifact");
    fs::remove_file(project.cache.artifact_path(&artifact.hash))
        .expect("remove cached floor rgba8 artifact");
    assert!(!project.cache.contains(&artifact.hash));

    let error = runtime
        .unload_unreferenced()
        .expect_err("missing retained artifact fails");
    assert!(
        matches!(error, LssmjLoadError::AssetLibrary(_)),
        "expected AssetLibrary error, got {error:?}"
    );
    assert_eq!(runtime.last_error(), Some(error.to_string().as_str()));
    assert_eq!(runtime.generation(), 1);
    assert_eq!(runtime.assets().texture_ids(), &[1, 2, 3]);
    assert_eq!(runtime.assets().model_ids(), &[1]);
    assert_eq!(runtime.assets().material_ids(), &FIXTURE_MATERIAL_IDS);
    assert_eq!(runtime.assets().source_guids().len(), 5);
    assert!(runtime.library().validate().is_ok());
    assert_eq!(runtime.references(project.floor_guid), 1);
    assert_eq!(runtime.total_refs(), 1);
}

#[test]
fn backend_apply_methods_have_expected_signatures() {
    type ApplyFn = fn(&mut CookedAssetRuntime, &mut SceneWgpuBackend) -> Result<(), LssmjLoadError>;
    type PollFn = fn(
        &mut CookedAssetRuntime,
        &mut SceneWgpuBackend,
    ) -> Result<Option<CookedApplyReport>, LssmjLoadError>;
    let apply: ApplyFn = CookedAssetRuntime::apply_to_backend;
    let poll: PollFn = CookedAssetRuntime::poll_and_apply_to_backend;
    let _ = (apply, poll);
}
