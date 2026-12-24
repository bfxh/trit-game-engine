//! Generic-scene demo: `trit_scene::Scene` drives rendering, UI and gameplay.
//!
//! The app-side render contract is a few ordinary components on generic
//! entities:
//!
//! - `render.asset` (`Int > 0`): asset id resolved by `lssmj-assets`; entities
//!   without it are logical/grouping nodes and are not drawn.
//! - `render.half_mm` (`Vec3i`, positive): local box half extents in
//!   millimetres (defaults to `[500, 500, 500]`). Parent scale is folded into
//!   the extents; the current LSSMJ instance batches draw translation-oriented
//!   boxes/model meshes, so a non-identity rotation is not yet visible.
//! - `collectible` (`Bool`): `true` marks a crystal-style pick-up entity.
//!
//! The demo scene is authored as ordinary generic scene text and is edited at
//! runtime through [`trit_editor::SceneDocument`] (collecting an entity is a
//! recorded `Despawn` command), so the same data path can be opened, undone,
//! replayed or saved by the engine crates.

use std::fmt;
use std::path::PathBuf;

use trit_editor::{
    SceneCommandOutcome, SceneDocument, SceneDocumentError, SceneDocumentSummary, SceneEditCommand,
};
use trit_kernel::prelude::{FrameId, Vec3Mm, WorldPos};
use trit_scene::{ComponentValue, EntityId, Q30_ONE, Scene, SceneError, Transform};
use trit_view_adapter::{InstanceSpec, ShapeSpec};

/// Component naming the render asset id.
pub const RENDER_ASSET_COMPONENT: &str = "render.asset";
/// Component naming local box half extents in millimetres.
pub const RENDER_HALF_MM_COMPONENT: &str = "render.half_mm";
/// Component marking a pick-up entity.
pub const COLLECTIBLE_COMPONENT: &str = "collectible";
/// Half extents used when an entity has `render.asset` but no `render.half_mm`.
pub const DEFAULT_RENDER_HALF_MM: [i64; 3] = [500, 500, 500];
/// Scene file authored by `author_scene` and loaded by the generic demo.
pub const DEMO_SCENE_RELATIVE: &str = "scenes/crystal_run.scene";
/// Crystal floor positions `[x, z]` shared with the World demo (mm).
pub const DEMO_CRYSTALS: [[i64; 2]; 8] = [
    [0, 4_500],
    [4_800, 7_500],
    [-5_200, 9_000],
    [9_500, 2_500],
    [-9_000, 1_000],
    [6_000, -4_000],
    [-6_500, -5_500],
    [0, -9_000],
];
/// Height of crystal centres and the parent group in the generic demo (mm).
pub const DEMO_CRYSTAL_Y_MM: i64 = 1_600;
/// 45-degree yaw quaternion around +Y in Q30 (`[0, sin22.5°, 0, cos22.5°]`),
/// used by the demo sculpture to exercise hierarchy orientation.
pub const DEMO_YAW45_Q30: [i32; 4] = [0, 410_903_207, 0, 992_008_094];

/// Which demo path the app runs. Both share the same window, renderer and UI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DemoMode {
    /// Generic `trit_scene::Scene` demo (default).
    Scene,
    /// Original `trit_world::World` Crystal Run path.
    World,
}

impl DemoMode {
    /// Parse `TRIT_WINDOW_MODE`: `world` selects the World path; anything else
    /// (including unset) selects the generic scene path.
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(str::trim) {
            Some(text) if text.eq_ignore_ascii_case("world") => Self::World,
            _ => Self::Scene,
        }
    }

    /// Mode from `TRIT_WINDOW_MODE`.
    pub fn from_env() -> Self {
        Self::parse(std::env::var("TRIT_WINDOW_MODE").ok().as_deref())
    }

    /// The other demo mode, used by the pause-menu switch.
    pub fn other(self) -> Self {
        match self {
            Self::Scene => Self::World,
            Self::World => Self::Scene,
        }
    }

    /// Lowercase name used in logs and validation output.
    pub fn label(self) -> &'static str {
        match self {
            Self::Scene => "scene",
            Self::World => "world",
        }
    }

    /// Human-readable title for the window and pause menu.
    pub fn title(self) -> &'static str {
        match self {
            Self::Scene => "GENERIC SCENE",
            Self::World => "WORLD DEMO",
        }
    }

    /// Label of the pause-menu button that switches to the other mode.
    pub fn switch_label(self) -> &'static str {
        match self {
            Self::Scene => "SWITCH TO WORLD DEMO",
            Self::World => "SWITCH TO GENERIC SCENE",
        }
    }
}

/// Path of the authored generic demo scene under `images/../assets`.
pub fn demo_scene_path() -> PathBuf {
    if let Some(p) = crate::assets::scene_override_path() {
        return p;
    }
    crate::assets::asset_root().join(DEMO_SCENE_RELATIVE)
}

/// Anything the generic scene demo loader or adapter can reject.
#[derive(Debug)]
pub enum SceneDemoError {
    /// File-system failure while opening the scene document.
    Io(std::io::Error),
    /// Generic scene document error (parse, history, transaction, ...).
    Document(SceneDocumentError),
    /// Raw `trit-scene` error from a query or component read.
    Scene(SceneError),
    /// A render-contract component has the wrong type or an invalid value.
    Component {
        /// Owning entity.
        entity: EntityId,
        /// Component name.
        component: &'static str,
        /// What was expected and found.
        message: String,
    },
    /// World transform could not be computed for a rendered entity.
    Transform {
        /// Owning entity.
        entity: EntityId,
        /// Underlying error text.
        message: String,
    },
}

impl fmt::Display for SceneDemoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "scene file I/O: {error}"),
            Self::Document(error) => write!(f, "scene document: {error}"),
            Self::Scene(error) => write!(f, "scene: {error}"),
            Self::Component {
                entity,
                component,
                message,
            } => write!(f, "entity {entity} component `{component}`: {message}"),
            Self::Transform { entity, message } => {
                write!(f, "entity {entity} transform: {message}")
            }
        }
    }
}

impl std::error::Error for SceneDemoError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Document(error) => Some(error),
            Self::Scene(error) => Some(error),
            Self::Component { .. } | Self::Transform { .. } => None,
        }
    }
}

impl From<SceneDocumentError> for SceneDemoError {
    fn from(error: SceneDocumentError) -> Self {
        match error {
            SceneDocumentError::Io(error) => Self::Io(error),
            other => Self::Document(other),
        }
    }
}

impl From<SceneError> for SceneDemoError {
    fn from(error: SceneError) -> Self {
        Self::Scene(error)
    }
}

/// A loaded generic scene driven through `SceneDocument`.
#[derive(Debug)]
pub struct SceneDemo {
    document: SceneDocument,
    path: PathBuf,
}

impl SceneDemo {
    /// Load a generic scene file as a clean `SceneDocument`.
    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self, SceneDemoError> {
        let path = path.as_ref().to_path_buf();
        let document = SceneDocument::open(&path)?;
        Ok(Self { document, path })
    }

    /// The underlying generic scene document (read-mostly app state).
    pub fn document(&self) -> &SceneDocument {
        &self.document
    }

    /// Source file path this demo was loaded from.
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// Document summary (entity/root/component counts, dirty flags, history).
    pub fn summary(&self) -> SceneDocumentSummary {
        self.document.summary()
    }

    /// Live collectible entities in ascending stable id order.
    pub fn collectibles(&self) -> Vec<EntityId> {
        let scene = self.document.scene();
        scene
            .entities()
            .into_iter()
            .filter(|entity| is_collectible(scene, *entity))
            .collect()
    }

    /// Number of collectible entities currently present.
    pub fn remaining_collectibles(&self) -> u32 {
        u32::try_from(self.collectibles().len()).unwrap_or(u32::MAX)
    }

    /// Number of collectible entities the scene started with (live ones).
    pub fn total_collectibles(&self) -> u32 {
        self.remaining_collectibles()
    }

    /// Despawn every collectible whose horizontal `(x, z)` distance from the
    /// camera is within `radius_mm` (inclusive, matching the World demo rule).
    /// Returns how many were collected.
    pub fn collect_nearby(
        &mut self,
        camera_mm: [i64; 3],
        radius_mm: i64,
    ) -> Result<u32, SceneDemoError> {
        let radius = i128::from(radius_mm.max(0));
        let radius_sq = radius * radius;
        let mut targets: Vec<EntityId> = Vec::new();
        for entity in self.collectibles() {
            let at = self.entity_world_position(entity)?;
            let dx = i128::from(at[0]) - i128::from(camera_mm[0]);
            let dz = i128::from(at[2]) - i128::from(camera_mm[2]);
            if dx * dx + dz * dz <= radius_sq {
                targets.push(entity);
            }
        }
        let mut collected = 0u32;
        for entity in targets {
            self.document
                .apply_labeled("collect", SceneEditCommand::Despawn { entity })?;
            collected = collected.saturating_add(1);
        }
        Ok(collected)
    }

    /// Remove the first `count` collectibles (ascending id order) to align a
    /// freshly loaded scene with a recovered score. Returns how many were
    /// actually removed.
    pub fn restore_progress(&mut self, count: u32) -> Result<u32, SceneDemoError> {
        let targets: Vec<EntityId> = self
            .collectibles()
            .into_iter()
            .take(count as usize)
            .collect();
        let mut removed = 0u32;
        for entity in targets {
            self.document
                .apply_labeled("restore-collected", SceneEditCommand::Despawn { entity })?;
            removed = removed.saturating_add(1);
        }
        Ok(removed)
    }

    /// One-line scene stats for the HUD and pause menu.
    pub fn hud_line(&self) -> String {
        let summary = self.summary();
        format!(
            "ENTITIES {}  ROOTS {}  COLLECTIBLES {}",
            summary.entities,
            summary.roots,
            self.remaining_collectibles()
        )
    }

    /// World translation in millimetres of `entity`.
    pub fn entity_world_position(&self, entity: EntityId) -> Result<[i64; 3], SceneDemoError> {
        let world = self
            .document
            .scene()
            .world_transform(entity)
            .map_err(|error| SceneDemoError::Transform {
                entity,
                message: error.to_string(),
            })?;
        Ok(world.translation)
    }

    /// Convert every visible rendered entity of the generic scene into a view
    /// adapter [`InstanceSpec`] in the camera's frame.
    ///
    /// Entities without `render.asset` (grouping/logical nodes) are skipped.
    /// `render.half_mm` is scaled by the magnitudes of the world transform's
    /// local-axis columns; translation comes from the composed world
    /// transform, so nested parent transforms are included. Orientation is the
    /// composition of local rotations from the root to the entity, emitted as
    /// `rotation_q30` when non-identity (identity leaves it `None`). A
    /// non-uniform parent scale combined with a rotated child produces shear
    /// that a pure quaternion cannot represent; the quaternion still carries
    /// the composed local orientation and the half extents carry axis scale.
    pub fn instances(&self, frame: FrameId) -> Result<Vec<InstanceSpec>, SceneDemoError> {
        build_scene_instances(
            self.document.scene(),
            frame,
            |entity, asset_value| match asset_value {
                ComponentValue::Int(value) if *value > 0 => {
                    u64::try_from(*value).map_err(|_| SceneDemoError::Component {
                        entity,
                        component: RENDER_ASSET_COMPONENT,
                        message: format!("asset {value} does not fit u64"),
                    })
                }
                other => Err(SceneDemoError::Component {
                    entity,
                    component: RENDER_ASSET_COMPONENT,
                    message: format!("expected positive Int, found {}", other.kind()),
                }),
            },
        )
    }
}

/// Converts every visible rendered entity of `scene` into a view adapter
/// [`InstanceSpec`]; `resolve_asset` maps each entity's `render.asset`
/// component to the LSSMJ material id. Translation, parent-scale folding and
/// hierarchical rotation follow [`SceneDemo::instances`].
pub(crate) fn build_scene_instances(
    scene: &Scene,
    frame: FrameId,
    mut resolve_asset: impl FnMut(EntityId, &ComponentValue) -> Result<u64, SceneDemoError>,
) -> Result<Vec<InstanceSpec>, SceneDemoError> {
    let mut instances = Vec::new();
    for entity in scene.iter_entities() {
        let id = entity.id();
        let visible = scene.visible(id)?;
        if !visible {
            continue;
        }
        let Some(asset_value) = entity.component(RENDER_ASSET_COMPONENT) else {
            continue;
        };
        let asset = resolve_asset(id, asset_value)?;
        let base_half = match entity.component(RENDER_HALF_MM_COMPONENT) {
            None => DEFAULT_RENDER_HALF_MM,
            Some(ComponentValue::Vec3i(half)) if half.iter().all(|axis| *axis > 0) => *half,
            Some(other) => {
                return Err(SceneDemoError::Component {
                    entity: id,
                    component: RENDER_HALF_MM_COMPONENT,
                    message: format!("expected positive Vec3i, found {}", other.kind()),
                });
            }
        };
        let world = scene
            .world_transform(id)
            .map_err(|error| SceneDemoError::Transform {
                entity: id,
                message: error.to_string(),
            })?;
        let mut scale = [1.0f64; 3];
        for (axis, out) in scale.iter_mut().enumerate() {
            let mut sum = 0.0f64;
            for row in &world.linear {
                let value = row[axis] as f64 / Q30_ONE as f64;
                sum += value * value;
            }
            *out = sum.sqrt();
        }
        let mut half_mm = [0i64; 3];
        for axis in 0..3 {
            let scaled = (base_half[axis] as f64 * scale[axis]).round();
            if !scaled.is_finite() || scaled < 1.0 || scaled > i64::MAX as f64 {
                return Err(SceneDemoError::Transform {
                    entity: id,
                    message: format!("scaled half extent on axis {axis} is out of range: {scaled}"),
                });
            }
            half_mm[axis] = scaled as i64;
        }
        let rotation = world_rotation_q30(scene, id)?;
        instances.push(InstanceSpec {
            id: id.get(),
            asset,
            position: WorldPos::new(
                frame,
                Vec3Mm::new(
                    world.translation[0],
                    world.translation[1],
                    world.translation[2],
                ),
            ),
            prev_position: None,
            rotation_q30: (rotation != IDENTITY_ROTATION_Q30).then_some(rotation),
            prev_rotation_q30: None,
            shape: Some(ShapeSpec::Box { half_mm }),
            flags: 0,
        });
    }
    Ok(instances)
}

const IDENTITY_ROTATION_Q30: [i32; 4] = [0, 0, 0, trit_scene::Q30_ONE];

/// Composes `parent * child` unit quaternions in Q30, normalising the result.
fn quat_mul_q30(parent: [i32; 4], child: [i32; 4]) -> [i32; 4] {
    let unit = trit_scene::Q30_ONE as f64;
    let (ax, ay, az, aw) = (
        parent[0] as f64 / unit,
        parent[1] as f64 / unit,
        parent[2] as f64 / unit,
        parent[3] as f64 / unit,
    );
    let (bx, by, bz, bw) = (
        child[0] as f64 / unit,
        child[1] as f64 / unit,
        child[2] as f64 / unit,
        child[3] as f64 / unit,
    );
    let x = aw * bx + ax * bw + ay * bz - az * by;
    let y = aw * by - ax * bz + ay * bw + az * bx;
    let z = aw * bz + ax * by - ay * bx + az * bw;
    let w = aw * bw - ax * bx - ay * by - az * bz;
    let length = (x * x + y * y + z * z + w * w).sqrt();
    if !length.is_finite() || length <= 1.0e-12 {
        return IDENTITY_ROTATION_Q30;
    }
    let scale = unit / length;
    [
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        (z * scale).round() as i32,
        (w * scale).round() as i32,
    ]
}

/// World orientation of `entity`: local quaternions composed root-to-leaf.
///
/// Scene transforms keep every local quaternion validated, and parents are
/// walked through the scene's own hierarchy, so cycle protection is already
/// guaranteed by `trit-scene`.
pub(crate) fn world_rotation_q30(
    scene: &Scene,
    entity: EntityId,
) -> Result<[i32; 4], SceneDemoError> {
    let mut chain = Vec::new();
    let mut cursor = Some(entity);
    while let Some(id) = cursor {
        let item = scene
            .entity(id)
            .ok_or(SceneDemoError::Scene(SceneError::EntityNotFound(id)))?;
        chain.push(item.transform()?.rotation_q30);
        cursor = item.parent();
    }
    let mut rotation = IDENTITY_ROTATION_Q30;
    for local in chain.iter().rev() {
        rotation = quat_mul_q30(rotation, *local);
    }
    Ok(rotation)
}

fn is_collectible(scene: &Scene, entity: EntityId) -> bool {
    scene
        .entity(entity)
        .and_then(|item| item.component(COLLECTIBLE_COMPONENT))
        .and_then(ComponentValue::as_bool)
        == Some(true)
}

fn set_component(
    document: &mut SceneDocument,
    entity: EntityId,
    name: &str,
    value: ComponentValue,
) -> Result<(), SceneDemoError> {
    document.apply(SceneEditCommand::SetComponent {
        entity,
        name: name.to_owned(),
        value,
    })?;
    Ok(())
}

fn spawn_entity(
    document: &mut SceneDocument,
    name: &str,
    parent: Option<EntityId>,
    transform: Transform,
) -> Result<EntityId, SceneDemoError> {
    let report = document.apply(SceneEditCommand::Spawn {
        name: Some(name.to_owned()),
        parent,
        transform: Some(transform),
    })?;
    match report.outcome {
        SceneCommandOutcome::Entity(entity) => Ok(entity),
        other => Err(SceneDemoError::Component {
            entity: EntityId(0),
            component: "spawn",
            message: format!("expected Entity outcome, got {other:?}"),
        }),
    }
}

/// Author the generic Crystal Run demo scene through `SceneDocument`.
///
/// The layout mirrors the World demo (floor, four towers, eight crystals) but
/// every item is a generic entity: the four towers and floor are root
/// entities, while crystals are children of a translated `crystal-cluster`
/// entity so their world positions exercise hierarchical transforms. A
/// `rotated-sculpture` parent yawed 45 degrees owns a beam and an offset post,
/// so parent orientation and rotated child translations are exercised too.
pub fn build_demo_scene() -> Result<SceneDocument, SceneDemoError> {
    let mut document = SceneDocument::new(Scene::new())?;

    let floor = spawn_entity(
        &mut document,
        "floor",
        None,
        Transform::from_translation([0, -200, 0]),
    )?;
    set_component(
        &mut document,
        floor,
        RENDER_ASSET_COMPONENT,
        ComponentValue::Int(1),
    )?;
    set_component(
        &mut document,
        floor,
        RENDER_HALF_MM_COMPONENT,
        ComponentValue::Vec3i([22_000, 200, 22_000]),
    )?;

    let towers: [(&str, [i64; 3], [i64; 3]); 4] = [
        ("tower-1", [-24_000, 2_000, -16_000], [900, 2_000, 900]),
        ("tower-2", [-18_000, 2_450, -6_000], [900, 2_450, 900]),
        ("tower-3", [18_000, 2_900, 4_000], [900, 2_900, 900]),
        ("tower-4", [24_000, 3_350, 14_000], [900, 3_350, 900]),
    ];
    for (name, center, half) in towers {
        let tower = spawn_entity(
            &mut document,
            name,
            None,
            Transform::from_translation(center),
        )?;
        set_component(
            &mut document,
            tower,
            RENDER_ASSET_COMPONENT,
            ComponentValue::Int(2),
        )?;
        set_component(
            &mut document,
            tower,
            RENDER_HALF_MM_COMPONENT,
            ComponentValue::Vec3i(half),
        )?;
    }

    let cluster = spawn_entity(
        &mut document,
        "crystal-cluster",
        None,
        Transform::from_translation([0, DEMO_CRYSTAL_Y_MM, 0]),
    )?;

    // Rotated hierarchy: the parent yaws 45 degrees, and its children inherit
    // that orientation (the post's local X offset is rotated in world space).
    let sculpture = spawn_entity(
        &mut document,
        "rotated-sculpture",
        None,
        Transform::from_trs(
            [3_400, 1_000, 2_200],
            DEMO_YAW45_Q30,
            [trit_scene::Q16_ONE; 3],
        ),
    )?;
    let beam = spawn_entity(
        &mut document,
        "rotated-beam",
        Some(sculpture),
        Transform::from_translation([0, 0, 0]),
    )?;
    set_component(
        &mut document,
        beam,
        RENDER_ASSET_COMPONENT,
        ComponentValue::Int(2),
    )?;
    set_component(
        &mut document,
        beam,
        RENDER_HALF_MM_COMPONENT,
        ComponentValue::Vec3i([1_200, 180, 280]),
    )?;
    let post = spawn_entity(
        &mut document,
        "rotated-post",
        Some(sculpture),
        Transform::from_translation([900, 0, 0]),
    )?;
    set_component(
        &mut document,
        post,
        RENDER_ASSET_COMPONENT,
        ComponentValue::Int(1),
    )?;
    set_component(
        &mut document,
        post,
        RENDER_HALF_MM_COMPONENT,
        ComponentValue::Vec3i([220, 1_000, 220]),
    )?;
    for (index, [x, z]) in DEMO_CRYSTALS.iter().enumerate() {
        let crystal = spawn_entity(
            &mut document,
            &format!("crystal-{}", index + 1),
            Some(cluster),
            Transform::from_translation([*x, 0, *z]),
        )?;
        set_component(
            &mut document,
            crystal,
            RENDER_ASSET_COMPONENT,
            ComponentValue::Int(10 + index as i64),
        )?;
        set_component(
            &mut document,
            crystal,
            RENDER_HALF_MM_COMPONENT,
            ComponentValue::Vec3i([180, 180, 180]),
        )?;
        set_component(
            &mut document,
            crystal,
            COLLECTIBLE_COMPONENT,
            ComponentValue::Bool(true),
        )?;
    }

    Ok(document)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trit_kernel::prelude::{FrameGraph, FrameKind, Vec3Mm};

    fn frame() -> FrameId {
        let mut graph = FrameGraph::new();
        graph.add_root("Universe", FrameKind::Universe).unwrap()
    }

    fn demo() -> SceneDemo {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "trit-scene-demo-test-{}-{}.scene",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let mut document = build_demo_scene().unwrap();
        document.save(&path).unwrap();
        let loaded = SceneDemo::load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        loaded
    }

    #[test]
    fn demo_mode_parsing_defaults_to_generic_scene() {
        assert_eq!(DemoMode::parse(None), DemoMode::Scene);
        assert_eq!(DemoMode::parse(Some("")), DemoMode::Scene);
        assert_eq!(DemoMode::parse(Some("scene")), DemoMode::Scene);
        assert_eq!(DemoMode::parse(Some("generic")), DemoMode::Scene);
        assert_eq!(DemoMode::parse(Some(" WORLD ")), DemoMode::World);
        assert_eq!(DemoMode::Scene.other(), DemoMode::World);
        assert_eq!(DemoMode::World.other(), DemoMode::Scene);
        assert_eq!(DemoMode::Scene.label(), "scene");
        assert_eq!(DemoMode::World.label(), "world");
    }

    #[test]
    fn authored_scene_matches_world_demo_layout_and_hierarchy() {
        let document = build_demo_scene().unwrap();
        let scene = document.scene();
        assert_eq!(scene.len(), 17);
        assert_eq!(scene.roots().len(), 7);
        assert_eq!(
            scene
                .entities_with_component(COLLECTIBLE_COMPONENT)
                .unwrap()
                .len(),
            8
        );

        let demo = demo();
        assert_eq!(demo.total_collectibles(), 8);
        assert_eq!(demo.remaining_collectibles(), 8);
        let summary = demo.summary();
        assert_eq!(summary.entities, 17);
        assert_eq!(summary.roots, 7);
        assert!(!summary.dirty);

        let crystals = demo.collectibles();
        for (index, entity) in crystals.iter().enumerate() {
            let [x, z] = DEMO_CRYSTALS[index];
            assert_eq!(
                demo.entity_world_position(*entity).unwrap(),
                [x, DEMO_CRYSTAL_Y_MM, z]
            );
            let item = scene.entity(*entity).unwrap();
            assert!(item.parent().is_some());
            assert_eq!(
                item.component(RENDER_ASSET_COMPONENT),
                Some(&ComponentValue::Int(10 + index as i64))
            );
        }
        let floor = demo
            .document()
            .scene()
            .entities()
            .into_iter()
            .find(|id| demo.document().scene().name(*id) == Some("floor"))
            .unwrap();
        assert_eq!(demo.entity_world_position(floor).unwrap(), [0, -200, 0]);

        // The sculpture parent yaws 45 degrees; its post is offset along the
        // parent's local X, which splits into world +X and -Z.
        let post = scene
            .entities()
            .into_iter()
            .find(|id| scene.name(*id) == Some("rotated-post"))
            .unwrap();
        let sculpture = scene.parent(post).unwrap();
        assert_eq!(scene.name(sculpture), Some("rotated-sculpture"));
        let post_world = scene.world_transform(post).unwrap().translation;
        assert_eq!(post_world, [4_036, 1_000, 1_564]);
    }

    #[test]
    fn instances_include_world_translation_and_skip_logical_entities() {
        let demo = demo();
        let frame = frame();
        let instances = demo.instances(frame).unwrap();
        // floor + 4 towers + 8 crystals + beam + post; groups have no asset.
        assert_eq!(instances.len(), 15);
        let crystal = instances
            .iter()
            .find(|instance| instance.asset == 10)
            .unwrap();
        assert_eq!(crystal.id, demo.collectibles()[0].get());
        assert_eq!(
            crystal.position,
            WorldPos::new(frame, Vec3Mm::new(0, DEMO_CRYSTAL_Y_MM, 4_500))
        );
        assert_eq!(
            crystal.shape,
            Some(ShapeSpec::Box {
                half_mm: [180, 180, 180]
            })
        );
        let floor = instances.iter().find(|instance| instance.id == 1).unwrap();
        assert_eq!(floor.asset, 1);
        assert_eq!(floor.position.local_mm, Vec3Mm::new(0, -200, 0));
        assert_eq!(
            floor.shape,
            Some(ShapeSpec::Box {
                half_mm: [22_000, 200, 22_000]
            })
        );
        assert_eq!(crystal.rotation_q30, None);
        assert_eq!(floor.rotation_q30, None);
        let rotated: Vec<_> = instances
            .iter()
            .filter(|instance| instance.rotation_q30.is_some())
            .collect();
        assert_eq!(rotated.len(), 2, "beam and post inherit the sculpture yaw");
        let beam_id = demo
            .document()
            .scene()
            .entities()
            .into_iter()
            .find(|id| demo.document().scene().name(*id) == Some("rotated-beam"))
            .expect("rotated-beam entity");
        let beam = instances
            .iter()
            .find(|instance| instance.id == beam_id.get())
            .expect("rotated-beam instance");
        let expected_rotation = quat_mul_q30(DEMO_YAW45_Q30, IDENTITY_ROTATION_Q30);
        for (actual, wanted) in beam
            .rotation_q30
            .expect("beam rotation")
            .iter()
            .zip(expected_rotation)
        {
            assert!((*actual - wanted).abs() <= 1);
        }
        assert_eq!(beam.position.local_mm, Vec3Mm::new(3_400, 1_000, 2_200));
    }

    #[test]
    fn scale_and_parent_hierarchy_shape_instances_and_visibility_hides() {
        let mut document = SceneDocument::new(Scene::new()).unwrap();
        let root = spawn_entity(
            &mut document,
            "root",
            None,
            Transform::from_trs(
                [1_000, 0, 0],
                [0, 0, 0, Q30_ONE],
                [
                    2 * trit_scene::Q16_ONE,
                    trit_scene::Q16_ONE,
                    4 * trit_scene::Q16_ONE,
                ],
            ),
        )
        .unwrap();
        let child = spawn_entity(
            &mut document,
            "child",
            Some(root),
            Transform::from_translation([100, 200, 300]),
        )
        .unwrap();
        set_component(
            &mut document,
            child,
            RENDER_ASSET_COMPONENT,
            ComponentValue::Int(10),
        )
        .unwrap();
        set_component(
            &mut document,
            child,
            RENDER_HALF_MM_COMPONENT,
            ComponentValue::Vec3i([100, 200, 300]),
        )
        .unwrap();
        let demo = SceneDemo {
            document,
            path: PathBuf::new(),
        };
        let instances = demo.instances(frame()).unwrap();
        assert_eq!(instances.len(), 1);
        assert_eq!(
            instances[0].position.local_mm,
            Vec3Mm::new(1_200, 200, 1_200)
        );
        assert_eq!(
            instances[0].shape,
            Some(ShapeSpec::Box {
                half_mm: [200, 200, 1_200]
            })
        );
        assert_eq!(instances[0].rotation_q30, None);

        let mut hidden = demo;
        hidden
            .document
            .apply(SceneEditCommand::SetVisible {
                entity: child,
                visible: false,
            })
            .unwrap();
        assert!(hidden.instances(frame()).unwrap().is_empty());
    }

    #[test]
    fn hierarchy_rotation_is_composed_into_instance_rotation() {
        const S45: i32 = 759_250_125;
        let mut document = SceneDocument::new(Scene::new()).unwrap();
        let root_rotation = [0, S45, 0, S45]; // 90 degrees around Y
        let child_rotation = [0, 0, S45, S45]; // 90 degrees around Z
        let root = spawn_entity(
            &mut document,
            "root",
            None,
            Transform::from_trs([1_000, 0, 0], root_rotation, [trit_scene::Q16_ONE; 3]),
        )
        .unwrap();
        let child = spawn_entity(
            &mut document,
            "child",
            Some(root),
            Transform::from_trs([100, 200, 300], child_rotation, [trit_scene::Q16_ONE; 3]),
        )
        .unwrap();
        set_component(
            &mut document,
            child,
            RENDER_ASSET_COMPONENT,
            ComponentValue::Int(10),
        )
        .unwrap();
        set_component(
            &mut document,
            child,
            RENDER_HALF_MM_COMPONENT,
            ComponentValue::Vec3i([100, 200, 300]),
        )
        .unwrap();
        let demo = SceneDemo {
            document,
            path: PathBuf::new(),
        };
        let frame = frame();
        let instances = demo.instances(frame).unwrap();
        assert_eq!(instances.len(), 1);
        let instance = &instances[0];

        let expected_position = demo
            .document()
            .scene()
            .world_transform(child)
            .unwrap()
            .translation;
        assert_eq!(
            instance.position.local_mm,
            Vec3Mm::new(
                expected_position[0],
                expected_position[1],
                expected_position[2]
            )
        );
        // The child local translation is rotated by the parent: [100, 200, 300]
        // around Y by 90 degrees lands away from the unrotated sum.
        assert_ne!(
            instance.position.local_mm,
            Vec3Mm::new(1_100, 200, 300),
            "parent rotation must rotate child position"
        );

        let rotation = instance
            .rotation_q30
            .expect("rotated entity carries orientation");
        assert_ne!(rotation, IDENTITY_ROTATION_Q30);
        let expected = quat_mul_q30(root_rotation, child_rotation);
        for (actual, wanted) in rotation.iter().zip(expected) {
            assert!(
                (*actual - wanted).abs() <= 2,
                "rotation {rotation:?} vs expected {expected:?}"
            );
        }
        let norm_sq: i128 = rotation
            .iter()
            .map(|value| i128::from(*value) * i128::from(*value))
            .sum();
        let norm = norm_sq.isqrt();
        assert!(
            (norm - i128::from(trit_scene::Q30_ONE)).abs() <= 8,
            "world rotation must stay unit: {rotation:?}"
        );

        // The view adapter accepts the rotated box and converts it to a unit
        // f32 quaternion.
        let mut graph = FrameGraph::new();
        let root_frame = graph.add_root("Universe", FrameKind::Universe).unwrap();
        let adapter = trit_view_adapter::ViewAdapter::new(graph);
        let snapshot = adapter
            .build_snapshot(
                trit_kernel::prelude::Tick(0),
                WorldPos::new(root_frame, Vec3Mm::ZERO),
                trit_view_adapter::CameraPose::new(0.0, 0.0),
                &instances,
            )
            .unwrap();
        assert_eq!(snapshot.instances.len(), 1);
        let view_rotation = snapshot.instances[0]
            .rotation
            .expect("view contract carries rotation");
        let expected_view = rotation.map(|value| value as f32 / Q30_ONE as f32);
        for (actual, wanted) in view_rotation.iter().zip(expected_view) {
            assert!(
                (*actual - wanted).abs() < 1.0e-5,
                "view rotation {view_rotation:?} vs {expected_view:?}"
            );
        }
        let view_norm: f32 = view_rotation.iter().map(|value| value * value).sum();
        assert!((view_norm - 1.0).abs() < 1.0e-4, "view norm {view_norm}");
    }

    #[test]
    fn malformed_render_components_are_rejected() {
        let mut document = SceneDocument::new(Scene::new()).unwrap();
        let entity = spawn_entity(&mut document, "bad", None, Transform::identity()).unwrap();
        let demo = SceneDemo {
            document,
            path: PathBuf::new(),
        };
        // No render.asset: logical node, nothing drawn.
        assert!(demo.instances(frame()).unwrap().is_empty());

        let mut wrong_type = demo;
        wrong_type
            .document
            .apply(SceneEditCommand::SetComponent {
                entity,
                name: RENDER_ASSET_COMPONENT.to_owned(),
                value: ComponentValue::Text("ten".to_owned()),
            })
            .unwrap();
        assert!(matches!(
            wrong_type.instances(frame()),
            Err(SceneDemoError::Component { .. })
        ));

        let mut zero = SceneDemo {
            document: SceneDocument::new(Scene::new()).unwrap(),
            path: PathBuf::new(),
        };
        let entity = spawn_entity(&mut zero.document, "zero", None, Transform::identity()).unwrap();
        set_component(
            &mut zero.document,
            entity,
            RENDER_ASSET_COMPONENT,
            ComponentValue::Int(10),
        )
        .unwrap();
        set_component(
            &mut zero.document,
            entity,
            RENDER_HALF_MM_COMPONENT,
            ComponentValue::Vec3i([10, 0, 10]),
        )
        .unwrap();
        assert!(matches!(
            zero.instances(frame()),
            Err(SceneDemoError::Component { .. })
        ));
    }

    #[test]
    fn collect_nearby_respects_radius_and_records_undoable_edits() {
        let mut demo = demo();
        let camera = [0, 1_600, 3_050]; // exactly 1450 mm from crystal 1 at z=4500
        assert_eq!(demo.collect_nearby(camera, 1_449).unwrap(), 0);
        assert_eq!(demo.remaining_collectibles(), 8);
        let collected = demo.collect_nearby(camera, 1_450).unwrap();
        assert_eq!(collected, 1);
        assert_eq!(demo.remaining_collectibles(), 7);
        // The removed entity id is gone; undo restores it with the same id.
        demo.document.undo().unwrap();
        assert_eq!(demo.remaining_collectibles(), 8);
        assert!(!demo.document.is_dirty());
    }

    #[test]
    fn restore_progress_removes_oldest_collectibles_only() {
        let mut demo = demo();
        assert_eq!(demo.restore_progress(0).unwrap(), 0);
        assert_eq!(demo.restore_progress(3).unwrap(), 3);
        assert_eq!(demo.remaining_collectibles(), 5);
        assert_eq!(demo.collectibles().len(), 5);
        assert_eq!(demo.restore_progress(99).unwrap(), 5);
        assert_eq!(demo.remaining_collectibles(), 0);
    }
}
