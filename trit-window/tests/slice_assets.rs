//! Headless integration tests for the 50-app vertical slice: cooked asset
//! project, GUID reference refcounts, cooked hot reload, slice instances and
//! pickup state flowing through the generic scene runtime.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use trit_cook_lssmj::CookedAssetRuntime;
use trit_kernel::prelude::{FrameGraph, FrameKind, Vec3Mm};
use trit_window::assets;
use trit_window::scene_mode::DEMO_CRYSTALS;
use trit_window::slice::{EVENT_COLLECT, SLICE_FIXED_STEP_NS, SliceSession, build_slice_scene};

fn temp_dir(label: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "trit-window-slice-it-{label}-{}-{nanos}-{}",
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
        let source = assets::asset_root().join(relative);
        let target = dest.join(relative);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).expect("create fixture parent");
        }
        fs::copy(&source, &target)
            .unwrap_or_else(|error| panic!("copy {}: {error}", source.display()));
    }
}

struct TempProject {
    temp: PathBuf,
    config: trit_assets::ProjectConfig,
    project_file: PathBuf,
    manifest_path: PathBuf,
    cache_path: PathBuf,
}

impl TempProject {
    fn new(label: &str) -> Self {
        let temp = temp_dir(label);
        copy_demo_sources(&temp);
        let config = assets::build_cook_project().expect("build cook project");
        let project_file = temp.join(assets::COOK_PROJECT_RELATIVE);
        assets::cook_project(&config, &project_file).expect("cook temp project");
        let paths = config.resolve_paths_for_file(&project_file);
        Self {
            temp,
            config,
            project_file,
            manifest_path: paths.manifest,
            cache_path: paths.cache,
        }
    }

    fn runtime(&self) -> CookedAssetRuntime {
        CookedAssetRuntime::new(&self.cache_path, &self.manifest_path).expect("load cooked runtime")
    }

    fn recook(&self) -> trit_cook::CookReport {
        assets::cook_project(&self.config, &self.project_file).expect("recook temp project")
    }

    fn edit_material_strength(&self, from: &str, to: &str) {
        let path = self.temp.join("assets.json");
        let text = fs::read_to_string(&path).expect("read assets.json");
        let edited = text.replacen(from, to, 1);
        assert_ne!(text, edited, "edit pattern {from:?} must match");
        fs::write(&path, edited).expect("write assets.json");
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.temp);
    }
}

fn frame() -> trit_kernel::prelude::FrameId {
    let mut graph = FrameGraph::new();
    graph.add_root("Universe", FrameKind::Universe).unwrap()
}

fn find_entity(scene: &trit_scene::Scene, name: &str) -> trit_scene::EntityId {
    scene
        .entities()
        .into_iter()
        .find(|id| scene.name(*id) == Some(name))
        .unwrap_or_else(|| panic!("entity {name} not found"))
}

#[test]
fn slice_scene_refcounts_instances_and_hot_reload_are_atomic() {
    let project = TempProject::new("refs");
    let mut cooked = project.runtime();
    let document = build_slice_scene().expect("build slice scene");
    assets::validate_slice_scene(document.scene(), cooked.assets()).expect("validate slice scene");
    let mut session = SliceSession::new(document.scene().clone()).expect("session");
    assert_eq!(session.total_collectibles(), 8);
    assert_eq!(session.remaining_collectibles(), 8);

    assert!(
        session
            .sync_asset_refs(&mut cooked)
            .expect("sync refs")
            .is_empty()
    );
    assert_eq!(session.asset_ref_count(), 42);
    assert_eq!(cooked.total_refs(), 42);
    assert_eq!(cooked.references(assets::manifest_guid()), 18);
    assert_eq!(cooked.references(assets::floor_guid()), 1);
    assert_eq!(cooked.references(assets::stone_guid()), 4);
    assert_eq!(cooked.references(assets::crystal_guid()), 8);
    assert_eq!(cooked.references(assets::model_guid()), 11);

    let frame = frame();
    let instances = session
        .instances(frame, cooked.assets())
        .expect("slice instances");
    assert_eq!(instances.len(), 18);
    let crystal1 = find_entity(session.scene(), "crystal-1");
    let crystal_instance = instances
        .iter()
        .find(|instance| instance.id == crystal1.get())
        .expect("crystal-1 instance");
    assert_eq!(crystal_instance.asset, 10);
    assert_eq!(
        crystal_instance.position.local_mm,
        Vec3Mm::new(0, 1_600, 4_500)
    );
    assert_eq!(
        crystal_instance.shape,
        Some(trit_view_adapter::ShapeSpec::Box {
            half_mm: [180, 180, 180]
        })
    );
    let sentinel_a = find_entity(session.scene(), "sentinel-a");
    let sentinel_instance = instances
        .iter()
        .find(|instance| instance.id == sentinel_a.get())
        .expect("sentinel-a instance");
    assert_eq!(sentinel_instance.asset, 10);
    assert_eq!(
        sentinel_instance.shape,
        Some(trit_view_adapter::ShapeSpec::Box {
            half_mm: [260, 620, 260]
        })
    );

    // Step once with the camera within pickup range of crystal 1.
    let camera = [0, 1_600, DEMO_CRYSTALS[0][1] - 1_450];
    let advance = session
        .advance(SLICE_FIXED_STEP_NS, 1, camera)
        .expect("pickup step");
    assert_eq!(advance.steps, 1);
    assert_eq!(advance.collected, 1);
    let events = session.take_new_events();
    assert!(events.iter().any(|event| event.name == EVENT_COLLECT));
    assert!(session.scene().entity(crystal1).is_none());

    // Pickup released the three references owned by crystal-1.
    assert!(
        session
            .sync_asset_refs(&mut cooked)
            .expect("resync refs")
            .is_empty()
    );
    assert_eq!(session.asset_ref_count(), 39);
    assert_eq!(cooked.total_refs(), 39);
    assert_eq!(cooked.references(assets::manifest_guid()), 17);
    assert_eq!(cooked.references(assets::crystal_guid()), 7);
    assert_eq!(cooked.references(assets::model_guid()), 10);
    assert_eq!(cooked.references(assets::floor_guid()), 1);
    assert_eq!(cooked.references(assets::stone_guid()), 4);

    // Advance one more tick so patrol yaw and crystal spin are non-zero.
    session
        .advance(SLICE_FIXED_STEP_NS, 1, camera)
        .expect("second slice step");
    session.take_new_events();

    // Instances after the step: crystal-1 gone, sentinel moved onto its orbit
    // with a yaw rotation, crystal-2 spins around +Y.
    let instances = session
        .instances(frame, cooked.assets())
        .expect("instances after pickup");
    assert_eq!(instances.len(), 17);
    assert!(
        instances
            .iter()
            .all(|instance| instance.id != crystal1.get())
    );
    let sentinel_instance = instances
        .iter()
        .find(|instance| instance.id == sentinel_a.get())
        .unwrap();
    assert!(sentinel_instance.rotation_q30.is_some());
    let sentinel_world = session
        .scene()
        .world_transform(sentinel_a)
        .unwrap()
        .translation;
    assert_eq!(
        sentinel_instance.position.local_mm,
        Vec3Mm::new(sentinel_world[0], sentinel_world[1], sentinel_world[2])
    );
    assert_ne!(sentinel_world, [0, 2_200, -1_800]);
    let crystal2 = find_entity(session.scene(), "crystal-2");
    let crystal2_instance = instances
        .iter()
        .find(|instance| instance.id == crystal2.get())
        .expect("crystal-2 instance");
    assert!(crystal2_instance.rotation_q30.is_some());
    assert_eq!(crystal2_instance.asset, 11);

    // Cooked hot reload: unchanged refcounts survive the switch and the backend
    // sees the updated material.
    project.edit_material_strength("\"emissive_strength\": 1.35", "\"emissive_strength\": 1.5");
    let report = project.recook();
    assert_eq!(report.cooked, vec![assets::manifest_guid()]);
    let switched = cooked
        .poll_and_apply(|library| {
            if library.materials.get(10).is_some() {
                Ok(())
            } else {
                Err("material 10 missing".to_owned())
            }
        })
        .expect("hot switch")
        .expect("manifest changed");
    assert_eq!(switched.generation, 2);
    assert_eq!(switched.changes.len(), 1);
    assert_eq!(cooked.total_refs(), 39, "refcounts survive a hot switch");
    assert!(
        (cooked
            .library()
            .materials
            .get(10)
            .unwrap()
            .emissive_strength
            - 1.5)
            .abs()
            < 1.0e-6
    );
    assert!(
        session
            .sync_asset_refs(&mut cooked)
            .expect("resync after hot switch")
            .is_empty()
    );
    assert_eq!(cooked.total_refs(), 39);

    // A rejected backend apply keeps the previous assets and reference counts;
    // the pending switch retries on the next poll.
    project.edit_material_strength("\"emissive_strength\": 1.5", "\"emissive_strength\": 1.6");
    let report = project.recook();
    assert_eq!(report.cooked, vec![assets::manifest_guid()]);
    let rejected = cooked.poll_and_apply(|_| Err("simulated backend rejection".to_owned()));
    assert!(rejected.is_err());
    assert_eq!(cooked.generation(), 2);
    assert!(cooked.has_pending_switch());
    assert_eq!(cooked.total_refs(), 39);
    assert!(
        (cooked
            .library()
            .materials
            .get(10)
            .unwrap()
            .emissive_strength
            - 1.5)
            .abs()
            < 1.0e-6
    );
    let retried = cooked
        .poll_and_apply(|_| Ok(()))
        .expect("retry pending switch")
        .expect("pending switch produced a report");
    assert_eq!(retried.generation, 3);
    assert!(!cooked.has_pending_switch());
    assert!(
        (cooked
            .library()
            .materials
            .get(10)
            .unwrap()
            .emissive_strength
            - 1.6)
            .abs()
            < 1.0e-6
    );
    assert_eq!(cooked.total_refs(), 39);
    assert!(
        session
            .sync_asset_refs(&mut cooked)
            .expect("resync after retry")
            .is_empty()
    );
    assert_eq!(session.asset_ref_count(), 39);

    // Discarding/replacing a session must release its refs (restart path).
    session.release_asset_refs(&mut cooked);
    assert_eq!(session.asset_ref_count(), 0);
    assert_eq!(cooked.total_refs(), 0);
    let mut fresh = SliceSession::new(build_slice_scene().unwrap().scene().clone()).unwrap();
    assert!(
        fresh
            .sync_asset_refs(&mut cooked)
            .expect("fresh refs")
            .is_empty()
    );
    assert_eq!(fresh.asset_ref_count(), 42);
    assert_eq!(cooked.total_refs(), 42);
    fresh.release_asset_refs(&mut cooked);
    assert_eq!(cooked.total_refs(), 0);
}

#[test]
fn slice_instances_resolve_guid_text_and_report_unresolved_refs() {
    let project = TempProject::new("guid");
    let mut cooked = project.runtime();
    let mut document = build_slice_scene().expect("build slice scene");
    let crystal1 = find_entity(document.scene(), "crystal-1");
    // Replace crystal-1's numeric render.asset with the GUID-decimal text form
    // ("10") and its model/texture refs with decimal text; all resolve.
    document
        .apply(trit_editor::SceneEditCommand::SetComponent {
            entity: crystal1,
            name: "render.asset".to_owned(),
            value: trit_scene::ComponentValue::Text("10".to_owned()),
        })
        .expect("set numeric text ref");
    let mut session = SliceSession::new(document.scene().clone()).expect("session");
    assert!(
        session
            .sync_asset_refs(&mut cooked)
            .expect("sync refs")
            .is_empty()
    );
    let frame = frame();
    let instances = session
        .instances(frame, cooked.assets())
        .expect("decimal text render.asset resolves");
    let crystal_instance = instances
        .iter()
        .find(|instance| instance.id == crystal1.get())
        .unwrap();
    assert_eq!(crystal_instance.asset, 10);

    // Break one reference: unknown GUID text in `render.asset` is reported by
    // both sync_asset_refs and validate_slice_scene, and instances rejects it.
    document
        .apply(trit_editor::SceneEditCommand::SetComponent {
            entity: crystal1,
            name: "render.asset".to_owned(),
            value: trit_scene::ComponentValue::Text("ffffffffffffffffffffffffffffffff".to_owned()),
        })
        .expect("set bad guid ref");
    let mut broken = SliceSession::new(document.scene().clone()).expect("broken session");
    let issues = broken
        .sync_asset_refs(&mut cooked)
        .expect("sync refs with issue")
        .to_vec();
    assert_eq!(issues.len(), 1);
    assert_eq!(issues[0].entity, crystal1);
    assert_eq!(issues[0].component, "render.asset");
    assert!(issues[0].to_string().contains("unknown asset GUID"));
    assert!(assets::validate_slice_scene(document.scene(), cooked.assets()).is_err());
    let error = broken.instances(frame, cooked.assets()).unwrap_err();
    assert!(
        error.to_string().contains("render.asset"),
        "unexpected: {error}"
    );
}
