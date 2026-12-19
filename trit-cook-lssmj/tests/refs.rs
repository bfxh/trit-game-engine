//! Integration tests for scene asset reference resolution and validation
//! between `trit-scene` scenes and LSSMJ runtime asset GUID mappings.
//!
//! Every test writes only below a unique `D:/tmp/trit-cook-lssmj-*` directory
//! that is created by the shared fixture project and removed on drop.

mod common;

use trit_assets::RuntimeAssetLibrary;
use trit_cook::{AssetGuid, CookManifest};
use trit_cook_lssmj::{
    AssetRefRules, LssmjAssetLoader, LssmjRuntimeAssets, ResolvedSceneAsset, ResolvedSceneRef,
    SceneAssetIssue, SceneAssetProblem, SceneGuidRules, build_lssmj_assets,
    resolve_scene_asset_value, scene_refs_for_guid, validate_scene_asset_refs,
};
use trit_editor::AssetRefValue;
use trit_scene::{ComponentValue, Scene, SceneError};

use common::{FLOOR_GUID_HEX, MODEL_GUID_HEX, RuntimeProject, test_guid};

/// Loads the fixture project's runtime assets.
fn fixture_assets(project: &RuntimeProject) -> LssmjRuntimeAssets {
    LssmjAssetLoader::load_from_paths(&project.cache_root, &project.manifest_path)
        .expect("load fixture assets")
}

/// Builds runtime assets from a subset of the fixture manifest entries.
fn subset_assets(project: &RuntimeProject, keep: &[AssetGuid]) -> LssmjRuntimeAssets {
    let mut manifest = CookManifest::new();
    for guid in keep {
        let entry = project
            .manifest
            .get(*guid)
            .unwrap_or_else(|| panic!("manifest entry for {guid}"));
        manifest
            .insert(entry.clone())
            .expect("insert manifest entry");
    }
    let runtime =
        RuntimeAssetLibrary::new(&project.cache_root, manifest).expect("subset runtime library");
    build_lssmj_assets(&runtime).expect("subset assets")
}

/// Sets a component on `entity`, panicking on failure.
fn set(scene: &mut Scene, entity: trit_scene::EntityId, component: &str, value: ComponentValue) {
    scene
        .set_component(entity, component, value)
        .unwrap_or_else(|error| panic!("set {component}: {error}"));
}

/// Resolves a value known to resolve.
fn resolve(
    value: AssetRefValue,
    assets: &LssmjRuntimeAssets,
) -> trit_cook_lssmj::ResolvedSceneAsset {
    resolve_scene_asset_value(&value, assets)
        .expect("resolution does not fail")
        .unwrap_or_else(|| panic!("value {value:?} must resolve"))
}

/// Resolves a value expected to resolve to nothing.
fn resolve_none(value: AssetRefValue, assets: &LssmjRuntimeAssets) {
    assert_eq!(
        resolve_scene_asset_value(&value, assets).expect("resolution does not fail"),
        None,
        "value {value:?} must not resolve"
    );
}

#[test]
fn numeric_reference_prefers_material_then_texture_then_model() {
    let project = RuntimeProject::new("refs-numeric");
    let assets = fixture_assets(&project);

    // Materials win over textures and models for overlapping ids.
    assert_eq!(
        resolve(AssetRefValue::Int(1), &assets),
        ResolvedSceneAsset {
            guid: project.material_manifest_guid,
            material_id: Some(1),
            model_id: None,
            texture_id: Some(1),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Int(2), &assets),
        ResolvedSceneAsset {
            guid: project.material_manifest_guid,
            material_id: Some(2),
            model_id: None,
            texture_id: Some(2),
        }
    );
    for material_id in [10u64, 17] {
        assert_eq!(
            resolve(AssetRefValue::Int(material_id as i64), &assets),
            ResolvedSceneAsset {
                guid: project.material_manifest_guid,
                material_id: Some(material_id),
                model_id: Some(1),
                texture_id: Some(3),
            },
            "material {material_id}"
        );
    }

    // Without a material with that id, texture ids are tried next.
    assert_eq!(
        resolve(AssetRefValue::Int(3), &assets),
        ResolvedSceneAsset {
            guid: project.crystal_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(3),
        }
    );

    // Unknown, zero and negative ids resolve to nothing.
    resolve_none(AssetRefValue::Int(4), &assets);
    resolve_none(AssetRefValue::Int(999), &assets);
    resolve_none(AssetRefValue::Int(0), &assets);
    resolve_none(AssetRefValue::Int(-1), &assets);
    resolve_none(AssetRefValue::Int(i64::MIN), &assets);

    // Without any material manifest, Int(1) falls through to texture 1 (a
    // texture wins over a model with the same id).
    let no_manifest = subset_assets(
        &project,
        &[
            project.floor_guid,
            project.stone_guid,
            project.crystal_guid,
            project.model_guid,
        ],
    );
    assert_eq!(
        resolve(AssetRefValue::Int(1), &no_manifest),
        ResolvedSceneAsset {
            guid: project.floor_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(1),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Int(2), &no_manifest),
        ResolvedSceneAsset {
            guid: project.stone_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(2),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Int(3), &no_manifest),
        ResolvedSceneAsset {
            guid: project.crystal_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(3),
        }
    );
    resolve_none(AssetRefValue::Int(10), &no_manifest);

    // With only the model entry loaded, Int(1) resolves to the model.
    let model_only = subset_assets(&project, &[project.model_guid]);
    assert_eq!(
        resolve(AssetRefValue::Int(1), &model_only),
        ResolvedSceneAsset {
            guid: project.model_guid,
            material_id: None,
            model_id: Some(1),
            texture_id: None,
        }
    );
    resolve_none(AssetRefValue::Int(2), &model_only);
}

#[test]
fn text_reference_resolves_guids_and_canonical_decimals_only() {
    let project = RuntimeProject::new("refs-text");
    let assets = fixture_assets(&project);

    // GUID text in hyphenated and 32-hex forms, either case.
    assert_eq!(
        resolve(AssetRefValue::Text(project.floor_guid.to_string()), &assets),
        ResolvedSceneAsset {
            guid: project.floor_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(1),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Text(FLOOR_GUID_HEX.to_uppercase()), &assets),
        ResolvedSceneAsset {
            guid: project.floor_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(1),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Text(MODEL_GUID_HEX.to_string()), &assets),
        ResolvedSceneAsset {
            guid: project.model_guid,
            material_id: None,
            model_id: Some(1),
            texture_id: None,
        }
    );

    // A loaded material-manifest GUID reports the first sorted id of each
    // resource list of the manifest.
    assert_eq!(
        resolve(
            AssetRefValue::Text(project.material_manifest_guid.to_string()),
            &assets
        ),
        ResolvedSceneAsset {
            guid: project.material_manifest_guid,
            material_id: Some(1),
            model_id: Some(1),
            texture_id: Some(1),
        }
    );

    // Canonical decimal text resolves exactly like the integer value.
    assert_eq!(
        resolve(AssetRefValue::Text("10".to_string()), &assets),
        ResolvedSceneAsset {
            guid: project.material_manifest_guid,
            material_id: Some(10),
            model_id: Some(1),
            texture_id: Some(3),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Text("3".to_string()), &assets),
        ResolvedSceneAsset {
            guid: project.crystal_guid,
            material_id: None,
            model_id: None,
            texture_id: Some(3),
        }
    );
    assert_eq!(
        resolve(AssetRefValue::Text("1".to_string()), &assets),
        ResolvedSceneAsset {
            guid: project.material_manifest_guid,
            material_id: Some(1),
            model_id: None,
            texture_id: Some(1),
        }
    );

    // Non-canonical decimals, zero, overflow and unknown ids resolve to nothing.
    for text in [
        "",
        "0",
        "00",
        "01",
        "+1",
        "-1",
        "1.0",
        " 1",
        "1 ",
        "1e3",
        "abc",
        "999",
        "18446744073709551615",
        "18446744073709551616",
    ] {
        resolve_none(AssetRefValue::Text(text.to_string()), &assets);
    }

    // Unknown GUID-shaped text resolves to nothing.
    resolve_none(AssetRefValue::Text(test_guid(0xaa).to_string()), &assets);
    resolve_none(
        AssetRefValue::Text("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
        &assets,
    );
}

#[test]
fn validate_scene_resolves_references_in_entity_component_order() {
    let project = RuntimeProject::new("refs-validate-ok");
    let assets = fixture_assets(&project);
    let rules = AssetRefRules::new(["render.asset", "asset", "texture"]).expect("rules");

    let mut scene = Scene::new();
    let e1 = scene.spawn();
    set(&mut scene, e1, "render.asset", ComponentValue::Int(10));
    set(&mut scene, e1, "texture", ComponentValue::Int(3));
    set(
        &mut scene,
        e1,
        "asset",
        ComponentValue::Text(project.floor_guid.to_string()),
    );
    // Not in the rules or ignored value kinds.
    set(
        &mut scene,
        e1,
        "other",
        ComponentValue::Text("not-an-asset".to_string()),
    );
    set(&mut scene, e1, "model", ComponentValue::Int(1));

    let e2 = scene.spawn();
    set(
        &mut scene,
        e2,
        "asset",
        ComponentValue::Text("1".to_string()),
    );
    set(
        &mut scene,
        e2,
        "render.asset",
        ComponentValue::Text(project.model_guid.to_string()),
    );
    set(&mut scene, e2, "texture", ComponentValue::Int(0));
    set(&mut scene, e2, "model", ComponentValue::Int(1));

    let e3 = scene.spawn();
    set(&mut scene, e3, "asset", ComponentValue::Int(0));
    set(&mut scene, e3, "render.asset", ComponentValue::Float(1.0));
    set(&mut scene, e3, "texture", ComponentValue::Int(-7));
    set(&mut scene, e3, "model", ComponentValue::Bool(true));
    set(&mut scene, e3, "other", ComponentValue::Vec3i([1, 2, 3]));
    set(
        &mut scene,
        e3,
        "extra",
        ComponentValue::List(vec![ComponentValue::Int(1)]),
    );
    set(&mut scene, e3, "note", ComponentValue::Text(String::new()));

    let validation = validate_scene_asset_refs(&scene, &rules, &assets).expect("validation");
    assert!(validation.is_ok(), "issues: {:?}", validation.issues);
    assert!(validation.issues.is_empty());
    assert_eq!(
        validation.resolved,
        vec![
            ResolvedSceneRef {
                entity: e1,
                component: "asset".to_string(),
                value: AssetRefValue::Text(project.floor_guid.to_string()),
                resolved: ResolvedSceneAsset {
                    guid: project.floor_guid,
                    material_id: None,
                    model_id: None,
                    texture_id: Some(1),
                },
            },
            ResolvedSceneRef {
                entity: e1,
                component: "render.asset".to_string(),
                value: AssetRefValue::Int(10),
                resolved: ResolvedSceneAsset {
                    guid: project.material_manifest_guid,
                    material_id: Some(10),
                    model_id: Some(1),
                    texture_id: Some(3),
                },
            },
            ResolvedSceneRef {
                entity: e1,
                component: "texture".to_string(),
                value: AssetRefValue::Int(3),
                resolved: ResolvedSceneAsset {
                    guid: project.crystal_guid,
                    material_id: None,
                    model_id: None,
                    texture_id: Some(3),
                },
            },
            ResolvedSceneRef {
                entity: e2,
                component: "asset".to_string(),
                value: AssetRefValue::Text("1".to_string()),
                resolved: ResolvedSceneAsset {
                    guid: project.material_manifest_guid,
                    material_id: Some(1),
                    model_id: None,
                    texture_id: Some(1),
                },
            },
            ResolvedSceneRef {
                entity: e2,
                component: "render.asset".to_string(),
                value: AssetRefValue::Text(project.model_guid.to_string()),
                resolved: ResolvedSceneAsset {
                    guid: project.model_guid,
                    material_id: None,
                    model_id: Some(1),
                    texture_id: None,
                },
            },
        ]
    );
}

#[test]
fn validate_scene_reports_every_issue_kind_in_scan_order() {
    let project = RuntimeProject::new("refs-validate-issues");
    let assets = fixture_assets(&project);
    let rules = AssetRefRules::new(["render.asset", "asset", "texture"]).expect("rules");
    let unknown_guid = test_guid(0xaa);

    let mut scene = Scene::new();
    let e1 = scene.spawn();
    set(
        &mut scene,
        e1,
        "render.asset",
        ComponentValue::Text("missing".to_string()),
    );
    set(&mut scene, e1, "asset", ComponentValue::Int(999));
    set(
        &mut scene,
        e1,
        "texture",
        ComponentValue::Text("0".to_string()),
    );

    let e2 = scene.spawn();
    set(
        &mut scene,
        e2,
        "asset",
        ComponentValue::Text("01".to_string()),
    );
    set(
        &mut scene,
        e2,
        "render.asset",
        ComponentValue::Text(unknown_guid.to_string()),
    );
    // Ignored: zero/negative integers and components outside the rules.
    set(&mut scene, e2, "texture", ComponentValue::Int(-3));
    set(&mut scene, e2, "model", ComponentValue::Int(999));

    let e3 = scene.spawn();
    set(
        &mut scene,
        e3,
        "texture",
        ComponentValue::Text("+1".to_string()),
    );
    set(&mut scene, e3, "asset", ComponentValue::Text(String::new()));
    set(&mut scene, e3, "render.asset", ComponentValue::Int(0));
    set(
        &mut scene,
        e3,
        "other",
        ComponentValue::Map(std::collections::BTreeMap::new()),
    );

    let validation = validate_scene_asset_refs(&scene, &rules, &assets).expect("validation");
    assert!(!validation.is_ok());
    assert!(validation.resolved.is_empty());
    assert_eq!(
        validation.issues,
        vec![
            SceneAssetIssue {
                entity: e1,
                component: "asset".to_string(),
                value: AssetRefValue::Int(999),
                problem: SceneAssetProblem::UnknownAsset { id: 999 },
            },
            SceneAssetIssue {
                entity: e1,
                component: "render.asset".to_string(),
                value: AssetRefValue::Text("missing".to_string()),
                problem: SceneAssetProblem::InvalidText {
                    text: "missing".to_string(),
                },
            },
            SceneAssetIssue {
                entity: e1,
                component: "texture".to_string(),
                value: AssetRefValue::Text("0".to_string()),
                problem: SceneAssetProblem::NonPositive { value: 0 },
            },
            SceneAssetIssue {
                entity: e2,
                component: "asset".to_string(),
                value: AssetRefValue::Text("01".to_string()),
                problem: SceneAssetProblem::InvalidText {
                    text: "01".to_string(),
                },
            },
            SceneAssetIssue {
                entity: e2,
                component: "render.asset".to_string(),
                value: AssetRefValue::Text(unknown_guid.to_string()),
                problem: SceneAssetProblem::UnknownGuid { guid: unknown_guid },
            },
            SceneAssetIssue {
                entity: e3,
                component: "texture".to_string(),
                value: AssetRefValue::Text("+1".to_string()),
                problem: SceneAssetProblem::InvalidText {
                    text: "+1".to_string(),
                },
            },
        ]
    );

    // Issue display includes entity, component, value and problem text.
    let text = validation.issues[0].to_string();
    assert!(text.contains("entity="), "{text}");
    assert!(text.contains("component=asset"), "{text}");
    assert!(text.contains("unknown asset id 999"), "{text}");
    assert!(
        validation.issues[4]
            .to_string()
            .contains("unknown asset GUID")
    );
    assert!(
        validation.issues[1]
            .to_string()
            .contains("invalid asset reference")
    );
}

#[test]
fn scene_refs_for_guid_finds_all_reverse_references() {
    let project = RuntimeProject::new("refs-reverse");
    let assets = fixture_assets(&project);
    let rules = AssetRefRules::new(["render.asset"]).expect("rules");

    let mut scene = Scene::new();
    let e1 = scene.spawn();
    set(&mut scene, e1, "render.asset", ComponentValue::Int(10));
    let e2 = scene.spawn();
    set(
        &mut scene,
        e2,
        "render.asset",
        ComponentValue::Text("10".to_string()),
    );
    let e3 = scene.spawn();
    set(&mut scene, e3, "render.asset", ComponentValue::Int(3));
    let e4 = scene.spawn();
    set(
        &mut scene,
        e4,
        "render.asset",
        ComponentValue::Text(project.material_manifest_guid.to_string()),
    );
    let e5 = scene.spawn();
    set(
        &mut scene,
        e5,
        "render.asset",
        ComponentValue::Text("1".to_string()),
    );
    let e6 = scene.spawn();
    set(
        &mut scene,
        e6,
        "render.asset",
        ComponentValue::Text(project.floor_guid.to_string()),
    );
    let e7 = scene.spawn();
    set(&mut scene, e7, "render.asset", ComponentValue::Int(999));
    let e8 = scene.spawn();
    set(
        &mut scene,
        e8,
        "render.asset",
        ComponentValue::Text("garbage".to_string()),
    );

    let manifest_refs =
        scene_refs_for_guid(&scene, &rules, &assets, project.material_manifest_guid)
            .expect("reverse lookup");
    assert_eq!(
        manifest_refs,
        vec![
            ResolvedSceneRef {
                entity: e1,
                component: "render.asset".to_string(),
                value: AssetRefValue::Int(10),
                resolved: ResolvedSceneAsset {
                    guid: project.material_manifest_guid,
                    material_id: Some(10),
                    model_id: Some(1),
                    texture_id: Some(3),
                },
            },
            ResolvedSceneRef {
                entity: e2,
                component: "render.asset".to_string(),
                value: AssetRefValue::Text("10".to_string()),
                resolved: ResolvedSceneAsset {
                    guid: project.material_manifest_guid,
                    material_id: Some(10),
                    model_id: Some(1),
                    texture_id: Some(3),
                },
            },
            ResolvedSceneRef {
                entity: e4,
                component: "render.asset".to_string(),
                value: AssetRefValue::Text(project.material_manifest_guid.to_string()),
                resolved: ResolvedSceneAsset {
                    guid: project.material_manifest_guid,
                    material_id: Some(1),
                    model_id: Some(1),
                    texture_id: Some(1),
                },
            },
            ResolvedSceneRef {
                entity: e5,
                component: "render.asset".to_string(),
                value: AssetRefValue::Text("1".to_string()),
                resolved: ResolvedSceneAsset {
                    guid: project.material_manifest_guid,
                    material_id: Some(1),
                    model_id: None,
                    texture_id: Some(1),
                },
            },
        ]
    );

    let crystal_refs =
        scene_refs_for_guid(&scene, &rules, &assets, project.crystal_guid).expect("reverse lookup");
    assert_eq!(
        crystal_refs,
        vec![ResolvedSceneRef {
            entity: e3,
            component: "render.asset".to_string(),
            value: AssetRefValue::Int(3),
            resolved: ResolvedSceneAsset {
                guid: project.crystal_guid,
                material_id: None,
                model_id: None,
                texture_id: Some(3),
            },
        }]
    );

    let floor_refs =
        scene_refs_for_guid(&scene, &rules, &assets, project.floor_guid).expect("reverse lookup");
    assert_eq!(
        floor_refs,
        vec![ResolvedSceneRef {
            entity: e6,
            component: "render.asset".to_string(),
            value: AssetRefValue::Text(project.floor_guid.to_string()),
            resolved: ResolvedSceneAsset {
                guid: project.floor_guid,
                material_id: None,
                model_id: None,
                texture_id: Some(1),
            },
        }]
    );

    // Unresolved references never match; no reference resolves to the model
    // GUID directly (Int(1) is a material first).
    assert!(
        scene_refs_for_guid(&scene, &rules, &assets, project.model_guid)
            .expect("reverse lookup")
            .is_empty()
    );
    assert!(
        scene_refs_for_guid(&scene, &rules, &assets, project.stone_guid)
            .expect("reverse lookup")
            .is_empty()
    );
    assert!(
        scene_refs_for_guid(&scene, &rules, &assets, test_guid(0xaa))
            .expect("reverse lookup")
            .is_empty()
    );

    // A rule component missing on all entities yields no references.
    let only_texture = AssetRefRules::new(["texture"]).expect("rules");
    assert!(
        scene_refs_for_guid(
            &scene,
            &only_texture,
            &assets,
            project.material_manifest_guid
        )
        .expect("reverse lookup")
        .is_empty()
    );
    assert_eq!(
        validate_scene_asset_refs(&scene, &only_texture, &assets)
            .expect("validation")
            .resolved
            .len(),
        0
    );
}

#[test]
fn empty_scene_validation_and_invalid_rules_errors() {
    let project = RuntimeProject::new("refs-empty");
    let assets = fixture_assets(&project);
    let scene = Scene::new();
    let rules = AssetRefRules::default();
    let alias: SceneGuidRules = rules.clone();
    assert_eq!(alias.components().len(), 4);
    assert_eq!(alias.components()[0], "render.asset");

    let validation = validate_scene_asset_refs(&scene, &rules, &assets).expect("empty scene");
    assert!(validation.is_ok());
    assert!(validation.resolved.is_empty());
    assert!(validation.issues.is_empty());
    assert!(
        scene_refs_for_guid(&scene, &rules, &assets, project.floor_guid)
            .expect("reverse lookup")
            .is_empty()
    );

    let invalid = AssetRefRules {
        components: vec!["Bad Name".to_string()],
    };
    let error = validate_scene_asset_refs(&scene, &invalid, &assets).expect_err("invalid rules");
    assert!(
        matches!(error, SceneError::InvalidComponentName(_)),
        "{error:?}"
    );
    let error = scene_refs_for_guid(&scene, &invalid, &assets, project.floor_guid)
        .expect_err("invalid rules");
    assert!(
        matches!(error, SceneError::InvalidComponentName(_)),
        "{error:?}"
    );
}
