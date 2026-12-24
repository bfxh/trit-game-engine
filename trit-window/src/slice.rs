//! Vertical slice on the generic scene runtime.
//!
//! The slice runs the Crystal Run demo world as a [`SceneRuntime`] with a fixed
//! 60 Hz step, staged systems, resources and timers:
//!
//! - [`PatrolSystem`] moves the three skinned sentinels on absolute orbits
//!   computed from the simulation clock (`patrol.*` components).
//! - [`SpinSystem`] yaws collectible crystals around +Y (`spin.rate_mdeg_s`).
//! - [`PickupSystem`] compares `input.camera_mm` against collectible world
//!   positions inside `collect.radius_mm`, despawns matches through deferred
//!   [`Commands`] and emits `slice.collect` / `game.won` events.
//! - [`PulseSystem`] persists its last seen pulse count through the system
//!   state hook (checkpoint v2) and emits `audio.pulse` on each timer period.
//! - [`MissionSystem`] emits `game.lost` when the one-shot `level` timer
//!   expires.
//!
//! [`SliceSession`] adds fixed-step accumulation with a spiral guard, save
//! slots through [`SceneRuntimeSaveLibrary`], deterministic replay recording
//! and verification (including the per-step camera script hook), and asset
//! reference validation/refcounting against [`CookedAssetRuntime`]. Nothing
//! here touches a window, GPU or audio device.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use trit_audio::{AudioError, SpatialError};
use trit_cook::AssetGuid;
use trit_cook_lssmj::{
    AssetRefRules, CookedAssetRuntime, LssmjLoadError, LssmjRuntimeAssets, SceneAssetIssue,
    resolve_scene_asset_value, validate_scene_asset_refs,
};
use trit_editor::{
    AssetRefValue, SceneCommandOutcome, SceneDocument, SceneDocumentError, SceneDocumentSummary,
    SceneEditCommand,
};
use trit_kernel::prelude::FrameId;
use trit_replay::{RuntimeReplayError, SceneRuntimeReplay, SceneRuntimeReplayRecorder};
use trit_save::{
    SceneRuntimeLoadReceipt, SceneRuntimeSaveError, SceneRuntimeSaveLibrary,
    SceneRuntimeSaveReceipt,
};
use trit_scene::{ComponentValue, EntityId, Q30_ONE, Scene, SceneError, Transform};
use trit_scene_runtime::{
    EventRecord, SceneQuery, SceneRuntime, SceneRuntimeError, SimTime, Stage, System,
    SystemContext, SystemError, Timer,
};
use trit_view_adapter::InstanceSpec;

use crate::assets::{CRYSTAL_GUID_HEX, FLOOR_GUID_HEX, MODEL_GUID_HEX, STONE_GUID_HEX};
use crate::scene_mode::{
    COLLECTIBLE_COMPONENT, RENDER_ASSET_COMPONENT, RENDER_HALF_MM_COMPONENT, SceneDemoError,
    build_demo_scene, build_scene_instances,
};

/// Fixed simulation step shared with the window frame loop (60 Hz).
pub const SLICE_FIXED_STEP_NS: u64 = 1_000_000_000 / 60;
/// Slice scene relative to the asset root.
pub const SLICE_SCENE_RELATIVE: &str = "scenes/crystal_slice.scene";
/// Horizontal pickup radius in millimetres (matches the World demo rule).
pub const SLICE_COLLECT_RADIUS_MM: i64 = 1_450;
/// Mission duration in nanoseconds.
pub const SLICE_DURATION_NS: u64 = 60_000_000_000;
/// Repeating ambient pulse period in nanoseconds.
pub const SLICE_PULSE_PERIOD_NS: u64 = 750_000_000;

/// Resource holding the camera position used by pickup checks.
pub const RESOURCE_CAMERA: &str = "input.camera_mm";
/// Resource holding the horizontal pickup radius.
pub const RESOURCE_COLLECT_RADIUS: &str = "collect.radius_mm";
/// Resource counting collected crystals.
pub const RESOURCE_COLLECTED: &str = "game.collected";
/// Resource holding the starting collectible total.
pub const RESOURCE_TOTAL: &str = "game.total";
/// Resource recording that `game.won` was emitted.
pub const RESOURCE_WON_EMITTED: &str = "game.won_emitted";
/// Resource recording that `game.lost` was emitted.
pub const RESOURCE_LOST_EMITTED: &str = "game.lost_emitted";

/// One-shot mission timer name.
pub const TIMER_LEVEL: &str = "level";
/// Repeating ambient pulse timer name.
pub const TIMER_PULSE: &str = "pulse";

/// Event emitted when a crystal is picked up (payload: world position `Vec3i`).
pub const EVENT_COLLECT: &str = "slice.collect";
/// Event emitted once when all crystals are collected (payload: count `Int`).
pub const EVENT_GAME_WON: &str = "game.won";
/// Event emitted once when the level timer expires (payload: interval count `Int`).
pub const EVENT_GAME_LOST: &str = "game.lost";
/// Event emitted on each timer pulse (payload: elapsed periods `Int`).
pub const EVENT_AUDIO_PULSE: &str = "audio.pulse";

/// Component: orbit centre `Vec3i` in millimetres.
pub const PATROL_CENTER_COMPONENT: &str = "patrol.center_mm";
/// Component: orbit radius `Int` in millimetres.
pub const PATROL_RADIUS_COMPONENT: &str = "patrol.radius_mm";
/// Component: orbit period `Int` in nanoseconds.
pub const PATROL_PERIOD_COMPONENT: &str = "patrol.period_ns";
/// Component: orbit phase offset `Int` in millidegrees.
pub const PATROL_PHASE_COMPONENT: &str = "patrol.phase_mdeg";
/// Component: yaw spin rate `Int` in millidegrees per second.
pub const SPIN_RATE_COMPONENT: &str = "spin.rate_mdeg_s";
/// Component: looping audio clip name `Text` played at the entity position.
pub const AUDIO_LOOP_COMPONENT: &str = "audio.loop";
/// Component marking a networked player entity; `Int` value is the server
/// client id that owns it.
pub const PLAYER_OWNER_COMPONENT: &str = "player.owner";
/// Component: optional model asset reference (`model` is one of the default
/// [`AssetRefRules`] components).
pub const MODEL_REF_COMPONENT: &str = "model";
/// Component: optional texture asset reference.
pub const TEXTURE_REF_COMPONENT: &str = "texture";

/// Sentinel layout used by [`build_slice_scene`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SentinelSpec {
    /// Entity name.
    pub name: &'static str,
    /// Numeric material asset id (binds the skinned model).
    pub asset: i64,
    /// Orbit centre in millimetres.
    pub center_mm: [i64; 3],
    /// Orbit radius in millimetres.
    pub radius_mm: i64,
    /// Orbit period in nanoseconds.
    pub period_ns: i64,
    /// Orbit phase in millidegrees.
    pub phase_mdeg: i64,
    /// Box half extents in millimetres.
    pub half_mm: [i64; 3],
}

/// The three patrolling sentinels added on top of the base Crystal Run scene.
pub const SLICE_SENTINELS: [SentinelSpec; 3] = [
    SentinelSpec {
        name: "sentinel-a",
        asset: 10,
        center_mm: [0, 2_200, -1_800],
        radius_mm: 4_200,
        period_ns: 12_000_000_000,
        phase_mdeg: 0,
        half_mm: [260, 620, 260],
    },
    SentinelSpec {
        name: "sentinel-b",
        asset: 11,
        center_mm: [-6_500, 2_500, 2_500],
        radius_mm: 3_000,
        period_ns: 9_000_000_000,
        phase_mdeg: 120_000,
        half_mm: [260, 620, 260],
    },
    SentinelSpec {
        name: "sentinel-c",
        asset: 12,
        center_mm: [6_500, 2_400, -2_000],
        radius_mm: 3_600,
        period_ns: 15_000_000_000,
        phase_mdeg: 240_000,
        half_mm: [260, 620, 260],
    },
];

/// Anything the slice session can fail with.
#[derive(Debug)]
pub enum SliceError {
    /// Generic scene error.
    Scene(SceneError),
    /// Scene demo/adapter error.
    SceneDemo(SceneDemoError),
    /// Scene document error.
    Document(SceneDocumentError),
    /// Scene runtime error.
    Runtime(SceneRuntimeError),
    /// Runtime save library error.
    Save(SceneRuntimeSaveError),
    /// Runtime replay error.
    Replay(RuntimeReplayError),
    /// Audio mixer error.
    Audio(AudioError),
    /// Spatial audio error.
    Spatial(SpatialError),
    /// Cooked asset runtime error.
    Asset(LssmjLoadError),
    /// Other slice error (invalid parameters, state parsing, ...).
    Other(String),
}

impl fmt::Display for SliceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Scene(error) => write!(f, "scene: {error}"),
            Self::SceneDemo(error) => write!(f, "scene demo: {error}"),
            Self::Document(error) => write!(f, "scene document: {error}"),
            Self::Runtime(error) => write!(f, "scene runtime: {error}"),
            Self::Save(error) => write!(f, "runtime save: {error}"),
            Self::Replay(error) => write!(f, "runtime replay: {error}"),
            Self::Audio(error) => write!(f, "audio: {error}"),
            Self::Spatial(error) => write!(f, "audio spatial: {error}"),
            Self::Asset(error) => write!(f, "assets: {error}"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for SliceError {}

impl From<SceneError> for SliceError {
    fn from(error: SceneError) -> Self {
        Self::Scene(error)
    }
}

impl From<SceneDemoError> for SliceError {
    fn from(error: SceneDemoError) -> Self {
        Self::SceneDemo(error)
    }
}

impl From<SceneDocumentError> for SliceError {
    fn from(error: SceneDocumentError) -> Self {
        Self::Document(error)
    }
}

impl From<SceneRuntimeError> for SliceError {
    fn from(error: SceneRuntimeError) -> Self {
        Self::Runtime(error)
    }
}

impl From<SceneRuntimeSaveError> for SliceError {
    fn from(error: SceneRuntimeSaveError) -> Self {
        Self::Save(error)
    }
}

impl From<RuntimeReplayError> for SliceError {
    fn from(error: RuntimeReplayError) -> Self {
        Self::Replay(error)
    }
}

impl From<AudioError> for SliceError {
    fn from(error: AudioError) -> Self {
        Self::Audio(error)
    }
}

impl From<SpatialError> for SliceError {
    fn from(error: SpatialError) -> Self {
        Self::Spatial(error)
    }
}

impl From<LssmjLoadError> for SliceError {
    fn from(error: LssmjLoadError) -> Self {
        Self::Asset(error)
    }
}

/// Path of the authored slice scene document.
pub fn slice_scene_path() -> std::path::PathBuf {
    if let Some(p) = crate::assets::scene_override_path() {
        return p;
    }
    crate::assets::asset_root().join(SLICE_SCENE_RELATIVE)
}

/// Loads the slice scene document from `path`.
pub fn load_slice_scene(path: impl AsRef<Path>) -> Result<SceneDocument, SceneDemoError> {
    Ok(SceneDocument::open(path)?)
}

/// Summary returned by [`SliceSession::advance`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SliceAdvance {
    /// Fixed steps executed in this call.
    pub steps: u32,
    /// Crystals collected during those steps.
    pub collected: u32,
    /// Completed ticks after the call.
    pub tick: u64,
    /// Simulated elapsed nanoseconds after the call.
    pub elapsed_ns: u64,
}

/// Result of [`SliceSession::verify_last_replay`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplayVerification {
    /// Number of frames that matched their recorded digest.
    pub frames: usize,
    /// Whether the playback matched every frame.
    pub clean: bool,
    /// First divergent frame index, if any.
    pub divergence_frame: Option<usize>,
    /// Final runtime digest as lowercase hexadecimal.
    pub final_digest: String,
}

/// A finished slice recording: fixed-step replay digests plus the camera
/// position applied after each step (the deterministic replay hook script).
#[derive(Clone, Debug)]
pub struct RecordedSliceReplay {
    replay: SceneRuntimeReplay,
    cameras: Vec<[i64; 3]>,
}

impl RecordedSliceReplay {
    /// Number of recorded fixed steps.
    pub fn frame_count(&self) -> usize {
        self.replay.len()
    }

    /// Underlying runtime replay.
    pub fn replay(&self) -> &SceneRuntimeReplay {
        &self.replay
    }

    /// Per-frame camera positions applied by the recording hook.
    pub fn cameras(&self) -> &[[i64; 3]] {
        &self.cameras
    }

    /// Encodes the replay with `trit-replay`'s versioned wire format.
    pub fn to_bytes(&self) -> Result<Vec<u8>, SliceError> {
        Ok(self.replay.to_bytes()?)
    }
}

struct Recording {
    recorder: SceneRuntimeReplayRecorder,
    cameras: Vec<[i64; 3]>,
}

fn count_collectibles(scene: &Scene) -> u32 {
    scene
        .iter_entities()
        .filter(|entity| is_collectible_entity(entity))
        .count()
        .try_into()
        .unwrap_or(u32::MAX)
}

fn is_collectible_entity(entity: &trit_scene::Entity) -> bool {
    entity
        .component(COLLECTIBLE_COMPONENT)
        .and_then(ComponentValue::as_bool)
        == Some(true)
}

pub(crate) fn yaw_q30(angle_radians: f64) -> [i32; 4] {
    let half = angle_radians * 0.5;
    let unit = f64::from(Q30_ONE);
    [
        0,
        (half.sin() * unit).round() as i32,
        0,
        (half.cos() * unit).round() as i32,
    ]
}

/// Moves every entity with `patrol.center_mm` along an absolute orbit around
/// the centre and faces it along the orbit tangent (yaw about +Y).
#[derive(Debug, Default)]
pub struct PatrolSystem;

impl System for PatrolSystem {
    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), SystemError> {
        let query = SceneQuery::new().with(PATROL_CENTER_COMPONENT)?;
        let entities = ctx.query(&query)?;
        for id in entities {
            let entity = ctx.scene.entity(id).ok_or(SceneError::EntityNotFound(id))?;
            let center = entity
                .component(PATROL_CENTER_COMPONENT)
                .and_then(ComponentValue::as_vec3i)
                .ok_or_else(|| {
                    SystemError::new(format!("entity {id}: expected Vec3i patrol centre"))
                })?;
            let radius = entity
                .component(PATROL_RADIUS_COMPONENT)
                .and_then(ComponentValue::as_i64)
                .unwrap_or(0)
                .max(0);
            let period_ns = entity
                .component(PATROL_PERIOD_COMPONENT)
                .and_then(ComponentValue::as_i64)
                .unwrap_or(1)
                .max(1) as f64;
            let phase_mdeg = entity
                .component(PATROL_PHASE_COMPONENT)
                .and_then(ComponentValue::as_i64)
                .unwrap_or(0);
            let elapsed_ns = ctx.time.elapsed_ns as f64;
            let turns = elapsed_ns / period_ns + phase_mdeg as f64 / 360_000.0;
            let angle = turns * std::f64::consts::TAU;
            let (sin, cos) = angle.sin_cos();
            let position = [
                center[0].saturating_add((cos * radius as f64).round() as i64),
                center[1],
                center[2].saturating_add((sin * radius as f64).round() as i64),
            ];
            let local = ctx.scene.transform(id)?;
            ctx.commands
                .set_transform(
                    id,
                    Transform::from_trs(position, yaw_q30(angle), local.scale_q16),
                )
                .map_err(|error| SystemError::new(error.to_string()))?;
        }
        Ok(())
    }
}

/// Rotates every entity with `spin.rate_mdeg_s` around +Y using the absolute
/// simulation clock.
#[derive(Debug, Default)]
pub struct SpinSystem;

impl System for SpinSystem {
    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), SystemError> {
        let query = SceneQuery::new().with(SPIN_RATE_COMPONENT)?;
        let entities = ctx.query(&query)?;
        for id in entities {
            let entity = ctx.scene.entity(id).ok_or(SceneError::EntityNotFound(id))?;
            let rate = match entity.component(SPIN_RATE_COMPONENT) {
                Some(ComponentValue::Int(rate)) => *rate,
                _ => {
                    return Err(SystemError::new(format!(
                        "entity {id}: {SPIN_RATE_COMPONENT} must be Int"
                    )));
                }
            };
            if rate == 0 {
                continue;
            }
            let degrees = ctx.time.elapsed_ns as f64 * rate as f64 / 1.0e12;
            let angle = degrees.to_radians();
            let local = ctx.scene.transform(id)?;
            ctx.commands
                .set_transform(
                    id,
                    Transform::from_trs(local.translation_mm, yaw_q30(angle), local.scale_q16),
                )
                .map_err(|error| SystemError::new(error.to_string()))?;
        }
        Ok(())
    }
}

/// Collects every collectible within `collect.radius_mm` (horizontal X/Z
/// distance) of `input.camera_mm`, despawns it through deferred commands and
/// emits `slice.collect` / `game.won` runtime events.
#[derive(Debug, Default)]
pub struct PickupSystem;

impl System for PickupSystem {
    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), SystemError> {
        if ctx
            .resources
            .get_bool(RESOURCE_WON_EMITTED)
            .unwrap_or(false)
            || ctx
                .resources
                .get_bool(RESOURCE_LOST_EMITTED)
                .unwrap_or(false)
        {
            return Ok(());
        }
        let player_query = SceneQuery::new().with(PLAYER_OWNER_COMPONENT)?;
        let mut centers: Vec<[i64; 3]> = Vec::new();
        for id in ctx.query(&player_query)? {
            let world = ctx.scene.world_transform(id)?;
            centers.push(world.translation);
        }
        if centers.is_empty()
            && let Some(camera) = ctx.resources.get_vec3i(RESOURCE_CAMERA)
        {
            centers.push(camera);
        }
        if centers.is_empty() {
            return Ok(());
        }
        let radius = ctx
            .resources
            .get_i64(RESOURCE_COLLECT_RADIUS)
            .unwrap_or(SLICE_COLLECT_RADIUS_MM)
            .max(0);
        let radius_sq = i128::from(radius) * i128::from(radius);
        let query = SceneQuery::new().with(COLLECTIBLE_COMPONENT)?;
        let entities = ctx.query(&query)?;
        let mut targets: Vec<(EntityId, [i64; 3])> = Vec::new();
        for id in entities {
            let entity = ctx.scene.entity(id).ok_or(SceneError::EntityNotFound(id))?;
            match entity.component(COLLECTIBLE_COMPONENT) {
                Some(ComponentValue::Bool(true)) => {}
                Some(ComponentValue::Bool(false)) | None => continue,
                Some(_) => {
                    return Err(SystemError::new(format!(
                        "entity {id}: {COLLECTIBLE_COMPONENT} must be Bool"
                    )));
                }
            }
            let world = ctx.scene.world_transform(id)?;
            let within = centers.iter().any(|camera| {
                let dx = i128::from(world.translation[0]) - i128::from(camera[0]);
                let dz = i128::from(world.translation[2]) - i128::from(camera[2]);
                dx * dx + dz * dz <= radius_sq
            });
            if within {
                targets.push((id, world.translation));
            }
        }
        if targets.is_empty() {
            return Ok(());
        }
        for (id, _) in &targets {
            ctx.commands
                .despawn(*id)
                .map_err(|error| SystemError::new(error.to_string()))?;
        }
        let previous = ctx
            .resources
            .get_i64(RESOURCE_COLLECTED)
            .unwrap_or(0)
            .max(0);
        let added = i64::try_from(targets.len()).unwrap_or(i64::MAX);
        let total = previous.saturating_add(added);
        ctx.resources
            .insert(RESOURCE_COLLECTED, ComponentValue::Int(total))?;
        for (_, position) in &targets {
            ctx.emit(EVENT_COLLECT, ComponentValue::Vec3i(*position))?;
        }
        let target_total = ctx.resources.get_i64(RESOURCE_TOTAL).unwrap_or(0);
        let already_won = ctx
            .resources
            .get_bool(RESOURCE_WON_EMITTED)
            .unwrap_or(false);
        if target_total > 0 && total >= target_total && !already_won {
            ctx.resources
                .insert(RESOURCE_WON_EMITTED, ComponentValue::Bool(true))?;
            ctx.emit(EVENT_GAME_WON, ComponentValue::Int(total))?;
        }
        Ok(())
    }
}

const PULSE_STATE_HEADER: &str = "trit-slice-pulse 1";

/// Tracks the repeating `pulse` timer through private system state (saved in
/// checkpoint v2 via `save_state` / `load_state`) and emits `audio.pulse` for
/// every newly completed period.
#[derive(Debug, Default)]
pub struct PulseSystem {
    last_finished: u64,
}

impl PulseSystem {
    /// Last `pulse` timer completion count observed by this system.
    pub fn last_finished(&self) -> u64 {
        self.last_finished
    }
}

impl System for PulseSystem {
    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), SystemError> {
        let Some(timer) = ctx.timers.get(TIMER_PULSE) else {
            return Ok(());
        };
        let finished = timer.times_finished();
        if finished < self.last_finished {
            self.last_finished = finished;
            return Ok(());
        }
        if finished == self.last_finished {
            return Ok(());
        }
        let periods = finished - self.last_finished;
        ctx.emit(
            EVENT_AUDIO_PULSE,
            ComponentValue::Int(i64::try_from(periods).unwrap_or(i64::MAX)),
        )?;
        self.last_finished = finished;
        Ok(())
    }

    fn save_state(&self) -> Option<String> {
        Some(format!(
            "{PULSE_STATE_HEADER}\nlast_finished {}\n",
            self.last_finished
        ))
    }

    fn load_state(&mut self, state: &str) -> Result<(), String> {
        let mut lines = state.lines();
        if lines.next() != Some(PULSE_STATE_HEADER) {
            return Err("unexpected pulse state header".to_owned());
        }
        let Some(line) = lines.next() else {
            return Err("missing last_finished".to_owned());
        };
        let Some(value) = line.strip_prefix("last_finished ") else {
            return Err("expected last_finished line".to_owned());
        };
        if lines.next().is_some() {
            return Err("unexpected trailing line in pulse state".to_owned());
        }
        let parsed: u64 = value
            .parse()
            .map_err(|_| format!("invalid last_finished {value:?}"))?;
        self.last_finished = parsed;
        Ok(())
    }
}

/// Emits `game.lost` once when the one-shot `level` timer has expired.
#[derive(Debug, Default)]
pub struct MissionSystem;

impl System for MissionSystem {
    fn run(&mut self, ctx: &mut SystemContext<'_>) -> Result<(), SystemError> {
        if ctx
            .resources
            .get_bool(RESOURCE_WON_EMITTED)
            .unwrap_or(false)
        {
            return Ok(());
        }
        let (is_over, times_finished) = match ctx.timers.get(TIMER_LEVEL) {
            Some(timer) => (
                timer.is_finished() || timer.remaining_ns() == 0,
                timer.times_finished(),
            ),
            None => return Ok(()),
        };
        if !is_over
            || ctx
                .resources
                .get_bool(RESOURCE_LOST_EMITTED)
                .unwrap_or(false)
        {
            return Ok(());
        }
        ctx.resources
            .insert(RESOURCE_LOST_EMITTED, ComponentValue::Bool(true))?;
        let intervals = i64::try_from(times_finished).unwrap_or(i64::MAX);
        ctx.emit(EVENT_GAME_LOST, ComponentValue::Int(intervals))?;
        Ok(())
    }
}

fn build_slice_runtime(scene: Scene, total: u32) -> Result<SceneRuntime, SliceError> {
    let mut runtime = SceneRuntime::new(scene, SLICE_FIXED_STEP_NS)?;
    {
        let resources = runtime.resources_mut();
        resources.insert(RESOURCE_CAMERA, ComponentValue::Vec3i([0, 1_600, -12_000]))?;
        resources.insert(
            RESOURCE_COLLECT_RADIUS,
            ComponentValue::Int(SLICE_COLLECT_RADIUS_MM),
        )?;
        resources.insert(RESOURCE_COLLECTED, ComponentValue::Int(0))?;
        resources.insert(RESOURCE_TOTAL, ComponentValue::Int(i64::from(total)))?;
        resources.insert(RESOURCE_WON_EMITTED, ComponentValue::Bool(false))?;
        resources.insert(RESOURCE_LOST_EMITTED, ComponentValue::Bool(false))?;
    }
    runtime.timers_mut().insert(
        TIMER_LEVEL,
        Timer::once(SLICE_DURATION_NS)
            .map_err(|error| SliceError::Other(format!("level timer: {error}")))?,
    )?;
    runtime.timers_mut().insert(
        TIMER_PULSE,
        Timer::repeating(SLICE_PULSE_PERIOD_NS)
            .map_err(|error| SliceError::Other(format!("pulse timer: {error}")))?,
    )?;
    let schedule = runtime.schedule_mut();
    schedule
        .add_system(Stage::First, "patrol", Box::new(PatrolSystem))
        .map_err(|error| SliceError::Other(format!("schedule patrol: {error}")))?;
    schedule
        .add_system(Stage::Update, "spin", Box::new(SpinSystem))
        .map_err(|error| SliceError::Other(format!("schedule spin: {error}")))?;
    schedule
        .add_system(Stage::PostUpdate, "pickup", Box::new(PickupSystem))
        .map_err(|error| SliceError::Other(format!("schedule pickup: {error}")))?;
    schedule
        .add_system(Stage::PostUpdate, "pulse", Box::new(PulseSystem::default()))
        .map_err(|error| SliceError::Other(format!("schedule pulse: {error}")))?;
    schedule
        .add_system(Stage::Last, "mission", Box::new(MissionSystem))
        .map_err(|error| SliceError::Other(format!("schedule mission: {error}")))?;
    runtime.validate()?;
    Ok(runtime)
}

/// Owns the fixed-step slice runtime plus application-facing state: external
/// asset reference counts, event cursor, recording/replay buffers and fallback
/// recovery helpers.
pub struct SliceSession {
    runtime: SceneRuntime,
    total: u32,
    asset_refs: BTreeMap<AssetGuid, u32>,
    asset_issues: Vec<SceneAssetIssue>,
    seen_events_total: u64,
    accumulator_ns: u64,
    dropped_steps: u64,
    recorder: Option<Recording>,
    last_replay: Option<RecordedSliceReplay>,
    last_replay_verification: Option<ReplayVerification>,
}

impl SliceSession {
    /// Builds a slice session from a scene, registering the fixed-step
    /// systems, timers and initial resources.
    pub fn new(scene: Scene) -> Result<Self, SliceError> {
        let total = count_collectibles(&scene);
        let runtime = build_slice_runtime(scene, total)?;
        let seen_events_total = runtime.events().emitted_total();
        Ok(Self {
            runtime,
            total,
            asset_refs: BTreeMap::new(),
            asset_issues: Vec::new(),
            seen_events_total,
            accumulator_ns: 0,
            dropped_steps: 0,
            recorder: None,
            last_replay: None,
            last_replay_verification: None,
        })
    }

    /// The underlying scene runtime.
    pub fn runtime(&self) -> &SceneRuntime {
        &self.runtime
    }

    /// Mutable access to the runtime for hosting/extending the slice (for
    /// example the authoritative multiplayer server).
    pub fn runtime_mut(&mut self) -> &mut SceneRuntime {
        &mut self.runtime
    }

    /// Consumes the session and returns the owned runtime.
    pub fn into_runtime(self) -> SceneRuntime {
        self.runtime
    }

    /// Live scene (entity state after all completed steps).
    pub fn scene(&self) -> &Scene {
        self.runtime.scene()
    }

    /// Starting collectible total.
    pub fn total_collectibles(&self) -> u32 {
        self.total
    }

    /// Collectibles still present in the scene.
    pub fn remaining_collectibles(&self) -> u32 {
        count_collectibles(self.runtime.scene())
    }

    /// Collectibles collected so far (clamped to the starting total).
    pub fn collected(&self) -> u32 {
        let raw = self
            .runtime
            .resources()
            .get_i64(RESOURCE_COLLECTED)
            .unwrap_or(0);
        raw.clamp(0, i64::from(self.total)) as u32
    }

    /// Completed fixed steps.
    pub fn tick_count(&self) -> u64 {
        self.runtime.tick_count()
    }

    /// Simulated elapsed nanoseconds.
    pub fn elapsed_ns(&self) -> u64 {
        self.runtime.time().elapsed_ns
    }

    /// Remaining level-timer nanoseconds (`0` once expired).
    pub fn remaining_ns(&self) -> u64 {
        self.runtime
            .timers()
            .get(TIMER_LEVEL)
            .map_or(0, Timer::remaining_ns)
    }

    /// Whether the level timer has expired.
    pub fn is_level_over(&self) -> bool {
        self.runtime
            .timers()
            .get(TIMER_LEVEL)
            .is_some_and(|timer| timer.is_finished() || timer.remaining_ns() == 0)
    }

    /// Whether every crystal has been collected.
    pub fn won(&self) -> bool {
        self.total > 0 && self.collected() >= self.total
    }

    /// Steps dropped by the accumulator spiral guard since construction/load.
    pub fn dropped_steps(&self) -> u64 {
        self.dropped_steps
    }

    /// Unflushed accumulator nanoseconds.
    pub fn accumulator_ns(&self) -> u64 {
        self.accumulator_ns
    }

    /// Unresolved scene asset references found by the latest
    /// [`SliceSession::sync_asset_refs`].
    pub fn asset_issues(&self) -> &[SceneAssetIssue] {
        &self.asset_issues
    }

    /// Total scene asset references currently held by the session.
    pub fn asset_ref_count(&self) -> u32 {
        self.asset_refs
            .values()
            .copied()
            .fold(0u32, u32::saturating_add)
    }

    /// Per-GUID scene reference counts currently held by the session.
    pub fn asset_refs(&self) -> &BTreeMap<AssetGuid, u32> {
        &self.asset_refs
    }

    /// Whether a replay is currently being recorded.
    pub fn is_recording(&self) -> bool {
        self.recorder.is_some()
    }

    /// Number of fixed steps captured by the active recording.
    pub fn recording_frames(&self) -> usize {
        self.recorder
            .as_ref()
            .map_or(0, |recording| recording.cameras.len())
    }

    /// Last finished recording, if any.
    pub fn last_replay(&self) -> Option<&RecordedSliceReplay> {
        self.last_replay.as_ref()
    }

    /// Latest replay verification result, if any.
    pub fn last_replay_verification(&self) -> Option<&ReplayVerification> {
        self.last_replay_verification.as_ref()
    }

    /// One-line simulation stats for the HUD and pause menu.
    pub fn hud_line(&self) -> String {
        format!(
            "TICK {}  ENT {}  REFS {}",
            self.tick_count(),
            self.runtime.scene().len(),
            self.asset_ref_count()
        )
    }

    /// Sets `input.camera_mm` directly (used before stepping or by tests).
    pub fn set_camera_mm(&mut self, camera_mm: [i64; 3]) -> Result<(), SliceError> {
        self.runtime
            .resources_mut()
            .insert(RESOURCE_CAMERA, ComponentValue::Vec3i(camera_mm))?;
        Ok(())
    }

    /// Advances the fixed-step runtime by up to `max_steps` steps accumulated
    /// from `frame_dt_ns`.
    ///
    /// When recording, each step runs through
    /// [`SceneRuntimeReplayRecorder::step_with`] and the camera is applied in
    /// the after-step hook (so it lands in the frame digest and is appended to
    /// the replay's camera script). Without a recorder the camera resource is
    /// updated before every step.
    pub fn advance(
        &mut self,
        frame_dt_ns: u64,
        max_steps: u32,
        camera_mm: [i64; 3],
    ) -> Result<SliceAdvance, SliceError> {
        if max_steps == 0 {
            return Err(SliceError::Other("max_steps must be positive".to_owned()));
        }
        let dt = self.runtime.fixed_dt_ns();
        let total = u128::from(self.accumulator_ns) + u128::from(frame_dt_ns);
        let available = u64::try_from(total / u128::from(dt)).unwrap_or(u64::MAX);
        let steps = available.min(u64::from(max_steps)) as u32;
        let dropped = available.saturating_sub(u64::from(steps));
        self.accumulator_ns = (total % u128::from(dt)) as u64;
        self.dropped_steps = self.dropped_steps.saturating_add(dropped);
        if steps == 0 {
            return Ok(SliceAdvance {
                steps: 0,
                collected: 0,
                tick: self.runtime.tick_count(),
                elapsed_ns: self.runtime.time().elapsed_ns,
            });
        }
        let before = self.collected();
        for _ in 0..steps {
            if let Some(recording) = self.recorder.as_mut() {
                let camera = camera_mm;
                recording.recorder.step_with(&mut self.runtime, |runtime| {
                    let _ = runtime
                        .resources_mut()
                        .insert(RESOURCE_CAMERA, ComponentValue::Vec3i(camera));
                })?;
                recording.cameras.push(camera);
            } else {
                self.runtime
                    .resources_mut()
                    .insert(RESOURCE_CAMERA, ComponentValue::Vec3i(camera_mm))?;
                self.runtime.step()?;
            }
        }
        let after = self.collected();
        Ok(SliceAdvance {
            steps,
            collected: after.saturating_sub(before),
            tick: self.runtime.tick_count(),
            elapsed_ns: self.runtime.time().elapsed_ns,
        })
    }

    /// Returns runtime events emitted since the previous call, advancing an
    /// internal cursor that does not modify the runtime event queue (so it
    /// never affects checkpoint or replay digests).
    pub fn take_new_events(&mut self) -> Vec<EventRecord> {
        let events = self.runtime.events();
        let emitted = events.emitted_total();
        if emitted <= self.seen_events_total {
            self.seen_events_total = emitted;
            return Vec::new();
        }
        let queue_start = emitted.saturating_sub(events.len() as u64);
        let start = self.seen_events_total.max(queue_start);
        let skip = start.saturating_sub(queue_start) as usize;
        let new_events: Vec<EventRecord> = events.iter().skip(skip).cloned().collect();
        self.seen_events_total = emitted;
        new_events
    }

    /// Re-scans scene asset references, acquires/releases GUID refcounts on
    /// `cooked` so its counts match the live scene, and records unresolved
    /// references in [`SliceSession::asset_issues`].
    pub fn sync_asset_refs(
        &mut self,
        cooked: &mut CookedAssetRuntime,
    ) -> Result<&[SceneAssetIssue], SliceError> {
        let validation = validate_scene_asset_refs(
            self.runtime.scene(),
            &AssetRefRules::default(),
            cooked.assets(),
        )?;
        let mut new_counts: BTreeMap<AssetGuid, u32> = BTreeMap::new();
        for reference in &validation.resolved {
            let count = new_counts.entry(reference.resolved.guid).or_insert(0);
            *count = count.saturating_add(1);
        }
        let mut acquired: Vec<AssetGuid> = Vec::new();
        for (guid, &new_count) in &new_counts {
            let old = self.asset_refs.get(guid).copied().unwrap_or(0);
            for _ in old..new_count {
                if let Err(error) = cooked.acquire(*guid) {
                    for undo in acquired {
                        let _ = cooked.release(undo);
                    }
                    return Err(SliceError::Asset(error));
                }
                acquired.push(*guid);
            }
        }
        for (guid, &old_count) in &self.asset_refs {
            let new_count = new_counts.get(guid).copied().unwrap_or(0);
            if new_count < old_count && cooked.assets().asset_info(*guid).is_some() {
                for _ in new_count..old_count {
                    let _ = cooked.release(*guid);
                }
            }
        }
        self.asset_refs = new_counts;
        self.asset_issues = validation.issues;
        Ok(&self.asset_issues)
    }

    /// Releases every asset reference currently held by this session on
    /// `cooked` and clears the local table. Call before discarding or
    /// replacing a session so a restart does not leak reference counts.
    pub fn release_asset_refs(&mut self, cooked: &mut CookedAssetRuntime) {
        for (guid, count) in &self.asset_refs {
            if cooked.assets().asset_info(*guid).is_some() {
                for _ in 0..*count {
                    if cooked.release(*guid).is_err() {
                        break;
                    }
                }
            }
        }
        self.asset_refs.clear();
    }

    /// Converts the live scene into LSSMJ instances, resolving `render.asset`
    /// values (positive integer ids or GUID/decimal text) through the loaded
    /// cooked assets.
    pub fn instances(
        &self,
        frame: FrameId,
        assets: &LssmjRuntimeAssets,
    ) -> Result<Vec<InstanceSpec>, SliceError> {
        build_scene_instances(self.runtime.scene(), frame, |entity, value| {
            let reference = match value {
                ComponentValue::Int(value) => AssetRefValue::Int(*value),
                ComponentValue::Text(text) => AssetRefValue::Text(text.clone()),
                other => {
                    return Err(SceneDemoError::Component {
                        entity,
                        component: RENDER_ASSET_COMPONENT,
                        message: format!(
                            "expected Int or GUID/decimal text, found {}",
                            other.kind()
                        ),
                    });
                }
            };
            let resolved = resolve_scene_asset_value(&reference, assets)
                .map_err(|error| SceneDemoError::Component {
                    entity,
                    component: RENDER_ASSET_COMPONENT,
                    message: error.to_string(),
                })?
                .ok_or_else(|| SceneDemoError::Component {
                    entity,
                    component: RENDER_ASSET_COMPONENT,
                    message: format!("unresolved asset reference {reference}"),
                })?;
            resolved
                .material_id
                .ok_or_else(|| SceneDemoError::Component {
                    entity,
                    component: RENDER_ASSET_COMPONENT,
                    message: format!("asset reference {reference} does not resolve to a material"),
                })
        })
        .map_err(SliceError::SceneDemo)
    }

    /// Saves the runtime checkpoint into `root/slot` with three retained
    /// generations.
    pub fn save_to_library(
        &self,
        root: impl AsRef<Path>,
        slot: &str,
        label: &str,
    ) -> Result<SceneRuntimeSaveReceipt, SliceError> {
        let library = SceneRuntimeSaveLibrary::new(root.as_ref().to_path_buf(), 3)?;
        Ok(library.save(slot, label, &self.runtime)?)
    }

    /// Restores `root/slot` into this session, resets the accumulator and
    /// replay recorder, and advances the event cursor past restored events.
    pub fn load_from_library(
        &mut self,
        root: impl AsRef<Path>,
        slot: &str,
    ) -> Result<SceneRuntimeLoadReceipt, SliceError> {
        let library = SceneRuntimeSaveLibrary::new(root.as_ref().to_path_buf(), 3)?;
        let receipt = library.load_into(slot, &mut self.runtime)?;
        self.accumulator_ns = 0;
        self.dropped_steps = 0;
        self.recorder = None;
        self.last_replay_verification = None;
        self.seen_events_total = self.runtime.events().emitted_total();
        Ok(receipt)
    }

    /// Restores playable progress directly from a legacy text autosave:
    /// removes the first `score` collectibles, resets the level timer to
    /// `remaining_ns`, and moves the clock to the matching elapsed time.
    pub fn restore_fallback_progress(
        &mut self,
        score: u32,
        remaining_ns: u64,
    ) -> Result<u32, SliceError> {
        let target = score
            .min(self.total.saturating_sub(1))
            .min(self.remaining_collectibles());
        let targets: Vec<EntityId> = self
            .runtime
            .scene()
            .iter_entities()
            .filter(|entity| is_collectible_entity(entity))
            .map(trit_scene::Entity::id)
            .take(target as usize)
            .collect();
        let mut removed = 0u32;
        for id in targets {
            if self.runtime.scene_mut().despawn(id) {
                removed = removed.saturating_add(1);
            }
        }
        {
            let resources = self.runtime.resources_mut();
            resources.insert(RESOURCE_COLLECTED, ComponentValue::Int(i64::from(removed)))?;
            resources.insert(RESOURCE_WON_EMITTED, ComponentValue::Bool(false))?;
            resources.insert(RESOURCE_LOST_EMITTED, ComponentValue::Bool(false))?;
        }
        let remaining = remaining_ns.clamp(1, SLICE_DURATION_NS);
        self.runtime.timers_mut().insert(
            TIMER_LEVEL,
            Timer::once(remaining)
                .map_err(|error| SliceError::Other(format!("level timer: {error}")))?,
        )?;
        let dt = self.runtime.fixed_dt_ns();
        let elapsed = SLICE_DURATION_NS.saturating_sub(remaining);
        let tick = elapsed / dt;
        self.runtime.set_time(SimTime {
            tick,
            elapsed_ns: tick.saturating_mul(dt),
            delta_ns: dt,
            fixed_dt_ns: dt,
        })?;
        self.accumulator_ns = 0;
        self.dropped_steps = 0;
        self.recorder = None;
        self.last_replay_verification = None;
        self.seen_events_total = self.runtime.events().emitted_total();
        Ok(removed)
    }

    /// Starts recording fixed steps from the current runtime state.
    pub fn start_recording(&mut self) -> Result<(), SliceError> {
        let recorder = SceneRuntimeReplayRecorder::new(&self.runtime)?;
        self.recorder = Some(Recording {
            recorder,
            cameras: Vec::new(),
        });
        self.last_replay_verification = None;
        Ok(())
    }

    /// Stops recording and stores the finished replay as the last replay.
    /// Returns `None` when no recording was active.
    pub fn stop_recording(&mut self) -> Option<RecordedSliceReplay> {
        let recording = self.recorder.take()?;
        let recorded = RecordedSliceReplay {
            replay: recording.recorder.finish(),
            cameras: recording.cameras,
        };
        self.last_replay = Some(recorded.clone());
        self.last_replay_verification = None;
        Some(recorded)
    }

    /// Replays the last recording into a fresh runtime mounted with the same
    /// schedule and systems, applying the recorded per-frame camera script in
    /// the after-step hook, and checks every frame digest.
    pub fn verify_last_replay(&mut self) -> Result<ReplayVerification, SliceError> {
        let Some(recorded) = self.last_replay.as_ref() else {
            return Err(SliceError::Other("no recorded replay".to_owned()));
        };
        let mut verify_runtime = build_slice_runtime(Scene::new(), 0)?;
        let cameras = recorded.cameras.clone();
        let report = recorded
            .replay
            .play_with(&mut verify_runtime, |frame, runtime| {
                let camera = cameras.get(frame).copied().unwrap_or([0, 1_600, -12_000]);
                let _ = runtime
                    .resources_mut()
                    .insert(RESOURCE_CAMERA, ComponentValue::Vec3i(camera));
            })?;
        let verification = ReplayVerification {
            frames: report.frames_played,
            clean: report.is_clean(),
            divergence_frame: report
                .divergence
                .as_ref()
                .map(|divergence| divergence.frame),
            final_digest: report.final_digest.to_hex(),
        };
        self.last_replay_verification = Some(verification.clone());
        Ok(verification)
    }
}

fn find_entity(scene: &Scene, name: &str) -> Option<EntityId> {
    scene
        .entities()
        .into_iter()
        .find(|id| scene.name(*id) == Some(name))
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

fn spawn_sentinel(
    document: &mut SceneDocument,
    spec: &SentinelSpec,
) -> Result<EntityId, SceneDemoError> {
    let report = document.apply(SceneEditCommand::Spawn {
        name: Some(spec.name.to_owned()),
        parent: None,
        transform: Some(Transform::from_translation(spec.center_mm)),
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

/// Authors the vertical-slice scene: the base 17-entity Crystal Run generic
/// scene plus GUID/decimal asset references, crystal spin components and three
/// patrolling, skinned sentinels with spatial looping audio markers.
pub fn build_slice_scene() -> Result<SceneDocument, SceneDemoError> {
    let mut document = build_demo_scene()?;
    let (floor, towers, crystals) = {
        let scene = document.scene();
        let floor = find_entity(scene, "floor").ok_or_else(|| SceneDemoError::Component {
            entity: EntityId(0),
            component: "scene",
            message: "base demo is missing floor".to_owned(),
        })?;
        let mut towers = Vec::new();
        let mut crystals = Vec::new();
        for index in 1..=4 {
            let name = format!("tower-{index}");
            towers.push(
                find_entity(scene, &name).ok_or_else(|| SceneDemoError::Component {
                    entity: EntityId(0),
                    component: "scene",
                    message: format!("base demo is missing {name}"),
                })?,
            );
        }
        for index in 1..=8 {
            let name = format!("crystal-{index}");
            crystals.push(
                find_entity(scene, &name).ok_or_else(|| SceneDemoError::Component {
                    entity: EntityId(0),
                    component: "scene",
                    message: format!("base demo is missing {name}"),
                })?,
            );
        }
        (floor, towers, crystals)
    };
    set_component(
        &mut document,
        floor,
        TEXTURE_REF_COMPONENT,
        ComponentValue::Text(FLOOR_GUID_HEX.to_owned()),
    )?;
    for tower in towers {
        set_component(
            &mut document,
            tower,
            TEXTURE_REF_COMPONENT,
            ComponentValue::Text(STONE_GUID_HEX.to_owned()),
        )?;
    }
    for (index, crystal) in crystals.into_iter().enumerate() {
        let rate = if index.is_multiple_of(2) { 60 } else { -45 };
        set_component(
            &mut document,
            crystal,
            MODEL_REF_COMPONENT,
            ComponentValue::Text(MODEL_GUID_HEX.to_owned()),
        )?;
        set_component(
            &mut document,
            crystal,
            TEXTURE_REF_COMPONENT,
            ComponentValue::Text(CRYSTAL_GUID_HEX.to_owned()),
        )?;
        set_component(
            &mut document,
            crystal,
            SPIN_RATE_COMPONENT,
            ComponentValue::Int(rate),
        )?;
    }
    for spec in &SLICE_SENTINELS {
        let sentinel = spawn_sentinel(&mut document, spec)?;
        set_component(
            &mut document,
            sentinel,
            RENDER_ASSET_COMPONENT,
            ComponentValue::Int(spec.asset),
        )?;
        set_component(
            &mut document,
            sentinel,
            RENDER_HALF_MM_COMPONENT,
            ComponentValue::Vec3i(spec.half_mm),
        )?;
        set_component(
            &mut document,
            sentinel,
            PATROL_CENTER_COMPONENT,
            ComponentValue::Vec3i(spec.center_mm),
        )?;
        set_component(
            &mut document,
            sentinel,
            PATROL_RADIUS_COMPONENT,
            ComponentValue::Int(spec.radius_mm),
        )?;
        set_component(
            &mut document,
            sentinel,
            PATROL_PERIOD_COMPONENT,
            ComponentValue::Int(spec.period_ns),
        )?;
        set_component(
            &mut document,
            sentinel,
            PATROL_PHASE_COMPONENT,
            ComponentValue::Int(spec.phase_mdeg),
        )?;
        set_component(
            &mut document,
            sentinel,
            AUDIO_LOOP_COMPONENT,
            ComponentValue::Text("sentinel_hum".to_owned()),
        )?;
        set_component(
            &mut document,
            sentinel,
            MODEL_REF_COMPONENT,
            ComponentValue::Text(MODEL_GUID_HEX.to_owned()),
        )?;
    }
    Ok(document)
}

/// Convenience summary of the slice scene document for authoring tools.
pub fn slice_scene_summary(document: &SceneDocument) -> SceneDocumentSummary {
    document.summary()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene_mode::{DEMO_CRYSTAL_Y_MM, DEMO_CRYSTALS};
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "trit-window-slice-{label}-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn scene() -> Scene {
        build_slice_scene()
            .expect("build slice scene")
            .scene()
            .clone()
    }

    fn far_camera() -> [i64; 3] {
        [19_000, 1_600, 19_000]
    }

    fn step_n(session: &mut SliceSession, steps: u64, camera: [i64; 3]) {
        let dt = SLICE_FIXED_STEP_NS;
        for _ in 0..steps {
            session.advance(dt, 1, camera).expect("step");
        }
    }

    #[test]
    fn slice_scene_structure_matches_base_plus_sentinels() {
        let document = build_slice_scene().expect("build slice scene");
        let scene = document.scene();
        assert_eq!(scene.len(), 20);
        assert_eq!(count_collectibles(scene), 8);
        assert_eq!(
            scene
                .entities()
                .into_iter()
                .filter(|id| scene
                    .entity(*id)
                    .unwrap()
                    .component(PATROL_CENTER_COMPONENT)
                    .is_some())
                .count(),
            3
        );
        for spec in &SLICE_SENTINELS {
            let id = find_entity(scene, spec.name).expect("sentinel exists");
            assert_eq!(
                scene.entity(id).unwrap().component(RENDER_ASSET_COMPONENT),
                Some(&ComponentValue::Int(spec.asset))
            );
            assert_eq!(
                scene.entity(id).unwrap().component(AUDIO_LOOP_COMPONENT),
                Some(&ComponentValue::Text("sentinel_hum".to_owned()))
            );
        }
        let crystal = find_entity(scene, "crystal-1").expect("crystal-1");
        assert_eq!(
            scene
                .entity(crystal)
                .unwrap()
                .component(SPIN_RATE_COMPONENT),
            Some(&ComponentValue::Int(60))
        );
        assert_eq!(
            scene
                .entity(crystal)
                .unwrap()
                .component(MODEL_REF_COMPONENT),
            Some(&ComponentValue::Text(MODEL_GUID_HEX.to_owned()))
        );
        let summary = slice_scene_summary(&document);
        assert_eq!(summary.entities, 20);
        assert_eq!(summary.roots, 10);
    }

    #[test]
    fn systems_patrol_spin_pickup_and_pulse_deterministically() {
        let mut session = SliceSession::new(scene()).expect("session");
        assert_eq!(session.total_collectibles(), 8);
        assert_eq!(session.remaining_collectibles(), 8);
        let sentinel_id = find_entity(session.scene(), "sentinel-a").unwrap();
        let crystal_id = find_entity(session.scene(), "crystal-1").unwrap();
        let crystal_position_before = session
            .scene()
            .world_transform(crystal_id)
            .unwrap()
            .translation;
        assert_eq!(
            crystal_position_before,
            [0, DEMO_CRYSTAL_Y_MM, DEMO_CRYSTALS[0][1]]
        );

        // Camera exactly 1450 mm from crystal 1 on the horizontal plane.
        let camera = [
            0,
            DEMO_CRYSTAL_Y_MM,
            DEMO_CRYSTALS[0][1] - SLICE_COLLECT_RADIUS_MM,
        ];
        let advance = session
            .advance(SLICE_FIXED_STEP_NS, 1, camera)
            .expect("step");
        assert_eq!(advance.steps, 1);
        assert_eq!(advance.collected, 1);
        assert_eq!(session.collected(), 1);
        assert_eq!(session.remaining_collectibles(), 7);
        assert!(find_entity(session.scene(), "crystal-1").is_none());
        let events = session.take_new_events();
        assert!(events.iter().any(|event| {
            event.name == EVENT_COLLECT
                && event.payload == ComponentValue::Vec3i(crystal_position_before)
        }));
        assert!(events.iter().all(|event| event.name != EVENT_GAME_WON));
        // Patrol moved sentinel-a onto its orbit; yaw is still zero on tick 0.
        let sentinel = session.scene().entity(sentinel_id).unwrap();
        let sentinel_transform = sentinel.transform().unwrap();
        assert_eq!(sentinel_transform.translation_mm, [4_200, 2_200, -1_800]);
        assert_eq!(sentinel_transform.rotation_q30, [0, 0, 0, Q30_ONE]);
        // Spin uses the absolute step clock: tick 0 is angle zero.
        let crystal2 = find_entity(session.scene(), "crystal-2").unwrap();
        let crystal2_transform = session
            .scene()
            .entity(crystal2)
            .unwrap()
            .transform()
            .unwrap();
        assert_eq!(
            crystal2_transform.translation_mm,
            [DEMO_CRYSTALS[1][0], 0, DEMO_CRYSTALS[1][1]]
        );
        assert_eq!(crystal2_transform.rotation_q30, [0, 0, 0, Q30_ONE]);
        // Exactly on the radius is collected; just outside is not (crystal 2).
        let far = session
            .advance(SLICE_FIXED_STEP_NS, 1, far_camera())
            .unwrap();
        assert_eq!(far.collected, 0);
        assert_eq!(session.remaining_collectibles(), 7);
        session.take_new_events();
        // Tick 1: elapsed == fixed step, so patrol yaw and crystal spin are non-zero.
        let sentinel_transform = session
            .scene()
            .entity(sentinel_id)
            .unwrap()
            .transform()
            .unwrap();
        assert_ne!(sentinel_transform.rotation_q30, [0, 0, 0, Q30_ONE]);
        assert_ne!(sentinel_transform.translation_mm, [4_200, 2_200, -1_800]);
        let crystal2_transform = session
            .scene()
            .entity(crystal2)
            .unwrap()
            .transform()
            .unwrap();
        assert_ne!(crystal2_transform.rotation_q30, [0, 0, 0, Q30_ONE]);

        // Pulse timer fires at ctx tick 45 (46th tick: 46*dt >= 750 ms, while
        // 45*dt = 749_999_970 ns is still below). Two ticks already elapsed.
        let mut fired = 0u32;
        for _ in 0..43 {
            session
                .advance(SLICE_FIXED_STEP_NS, 1, far_camera())
                .unwrap();
            let events = session.take_new_events();
            fired += events
                .iter()
                .filter(|event| event.name == EVENT_AUDIO_PULSE)
                .count() as u32;
        }
        assert_eq!(fired, 0, "pulse must not fire before 750 ms");
        session
            .advance(SLICE_FIXED_STEP_NS, 1, far_camera())
            .unwrap();
        let events = session.take_new_events();
        let pulse: Vec<_> = events
            .iter()
            .filter(|event| event.name == EVENT_AUDIO_PULSE)
            .collect();
        assert_eq!(pulse.len(), 1);
        assert_eq!(pulse[0].payload, ComponentValue::Int(1));
        assert_eq!(pulse[0].tick, 45);
    }

    #[test]
    fn checkpoint_v2_save_load_restores_stateful_system_and_matches_uninterrupted_run() {
        let temp = temp_dir("save");
        let mut uninterrupted = SliceSession::new(scene()).expect("session");
        step_n(&mut uninterrupted, 20, far_camera());
        let mut restored = SliceSession::new(scene()).expect("session");
        step_n(&mut restored, 20, far_camera());
        let receipt = restored
            .save_to_library(&temp, "quick", "test slot")
            .expect("save runtime");
        assert_eq!(receipt.generation, 1);
        assert!(receipt.path.exists());

        let mut loaded = SliceSession::new(scene()).expect("session");
        let load_receipt = loaded
            .load_from_library(&temp, "quick")
            .expect("load runtime");
        assert_eq!(load_receipt.generation, 1);
        assert_eq!(loaded.tick_count(), 20);
        assert_eq!(
            loaded
                .runtime()
                .checkpoint()
                .unwrap()
                .try_to_text()
                .unwrap()
                .lines()
                .next(),
            Some(trit_scene_runtime::CHECKPOINT_HEADER_V2)
        );

        // System state matched: uninterrupted and loaded both advance identically.
        let camera = [
            0,
            DEMO_CRYSTAL_Y_MM,
            DEMO_CRYSTALS[0][1] - SLICE_COLLECT_RADIUS_MM,
        ];
        for _ in 0..50 {
            uninterrupted
                .advance(SLICE_FIXED_STEP_NS, 1, camera)
                .unwrap();
            loaded.advance(SLICE_FIXED_STEP_NS, 1, camera).unwrap();
        }
        assert_eq!(uninterrupted.collected(), loaded.collected());
        let digest_a = uninterrupted
            .runtime()
            .checkpoint()
            .unwrap()
            .try_to_text()
            .unwrap();
        let digest_b = loaded
            .runtime()
            .checkpoint()
            .unwrap()
            .try_to_text()
            .unwrap();
        assert_eq!(digest_a, digest_b, "restored state must replay identically");

        // Pulse event scheduling continues from the restored system state.
        let mut period_session = SliceSession::new(scene()).expect("session");
        step_n(&mut period_session, 46, far_camera());
        let events = period_session.take_new_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.name == EVENT_AUDIO_PULSE)
                .count(),
            1
        );
        period_session
            .save_to_library(&temp, "pulse", "pulse slot")
            .expect("save pulse checkpoint");
        let mut reloaded = SliceSession::new(scene()).expect("session");
        reloaded
            .load_from_library(&temp, "pulse")
            .expect("load pulse");
        assert!(
            reloaded.take_new_events().is_empty(),
            "restored events are not replayed"
        );
        step_n(&mut reloaded, 46, far_camera());
        let events = reloaded.take_new_events();
        let pulse_events: Vec<_> = events
            .iter()
            .filter(|event| event.name == EVENT_AUDIO_PULSE)
            .collect();
        assert_eq!(pulse_events.len(), 1, "second pulse fires once after load");
        assert_eq!(pulse_events[0].tick, 90);

        // Missing slot is an error and leaves the session untouched.
        let before = reloaded
            .runtime()
            .checkpoint()
            .unwrap()
            .try_to_text()
            .unwrap();
        assert!(reloaded.load_from_library(&temp, "missing").is_err());
        assert_eq!(
            reloaded
                .runtime()
                .checkpoint()
                .unwrap()
                .try_to_text()
                .unwrap(),
            before
        );
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn replay_records_camera_hook_and_verifies_cleanly() {
        let mut session = SliceSession::new(scene()).expect("session");
        assert!(
            session.verify_last_replay().is_err(),
            "nothing recorded yet"
        );
        session.start_recording().expect("start recording");
        let camera_a = [
            0,
            DEMO_CRYSTAL_Y_MM,
            DEMO_CRYSTALS[0][1] - SLICE_COLLECT_RADIUS_MM,
        ];
        let mut total_steps = 0usize;
        // Step 0 uses the initial camera resource; hooks then move the camera
        // onto crystal 1 so step 1 collects it.
        for index in 0..30 {
            let camera = if index < 4 { camera_a } else { far_camera() };
            session
                .advance(SLICE_FIXED_STEP_NS, 1, camera)
                .expect("recorded step");
            total_steps += 1;
        }
        assert!(session.is_recording());
        assert_eq!(session.recording_frames(), total_steps);
        let recorded = session.stop_recording().expect("stop recording");
        assert_eq!(recorded.frame_count(), total_steps);
        assert_eq!(recorded.cameras().len(), total_steps);
        assert_eq!(recorded.cameras()[0], camera_a);
        assert_eq!(recorded.cameras()[29], far_camera());
        assert_eq!(session.collected(), 1);
        let bytes = recorded.to_bytes().expect("encode replay");
        let decoded = SceneRuntimeReplay::from_bytes(&bytes).expect("decode replay");
        assert_eq!(decoded.len(), total_steps);
        assert_eq!(
            decoded.frames().last().unwrap().digest(),
            recorded.replay().frames().last().unwrap().digest()
        );

        let verification = session.verify_last_replay().expect("verify replay");
        assert!(verification.clean, "verification: {verification:?}");
        assert_eq!(verification.frames, total_steps);
        assert_eq!(verification.divergence_frame, None);
        assert_eq!(verification.final_digest.len(), 32);
        assert_eq!(session.last_replay_verification(), Some(&verification));

        // Two fixed steps in one frame also record the same camera twice.
        session.start_recording().expect("start second recording");
        session
            .advance(SLICE_FIXED_STEP_NS * 2 + 1, 8, far_camera())
            .expect("two steps");
        let recorded = session.stop_recording().expect("stop");
        assert_eq!(recorded.frame_count(), 2);
        assert_eq!(recorded.cameras(), &[far_camera(), far_camera()]);
        let verification = session
            .verify_last_replay()
            .expect("verify two-step replay");
        assert!(verification.clean);
        assert_eq!(verification.frames, 2);
    }

    #[test]
    fn level_timer_emits_lost_and_won_emits_once() {
        let mut session = SliceSession::new(scene()).expect("session");
        let steps_to_finish = (SLICE_DURATION_NS / SLICE_FIXED_STEP_NS) as u32 + 1;
        let advance = session
            .advance(
                SLICE_DURATION_NS + SLICE_FIXED_STEP_NS,
                steps_to_finish,
                far_camera(),
            )
            .expect("run full level");
        assert_eq!(advance.steps, steps_to_finish);
        assert!(session.is_level_over());
        assert_eq!(session.remaining_ns(), 0);
        let events = session.take_new_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.name == EVENT_GAME_LOST)
                .count(),
            1
        );
        assert!(events.iter().all(|event| event.name != EVENT_GAME_WON));
        // Extra time cannot emit a second loss event.
        session
            .advance(SLICE_FIXED_STEP_NS, 1, far_camera())
            .unwrap();
        let events = session.take_new_events();
        assert!(events.iter().all(|event| event.name != EVENT_GAME_LOST));

        // Collecting all 8 crystals emits game.won exactly once.
        let mut winner = SliceSession::new(scene()).expect("session");
        for [x, z] in DEMO_CRYSTALS {
            let camera = [x, DEMO_CRYSTAL_Y_MM, z - SLICE_COLLECT_RADIUS_MM];
            let advance = winner.advance(SLICE_FIXED_STEP_NS, 1, camera).unwrap();
            assert_eq!(advance.collected, 1);
        }
        assert!(winner.won());
        assert_eq!(winner.collected(), 8);
        assert_eq!(winner.remaining_collectibles(), 0);
        let events = winner.take_new_events();
        assert_eq!(
            events
                .iter()
                .filter(|event| event.name == EVENT_GAME_WON)
                .count(),
            1
        );
        winner
            .advance(SLICE_FIXED_STEP_NS, 1, far_camera())
            .unwrap();
        assert!(
            winner
                .take_new_events()
                .iter()
                .all(|event| event.name != EVENT_GAME_WON)
        );
    }

    #[test]
    fn fallback_progress_restores_score_timer_and_collectibles() {
        let mut session = SliceSession::new(scene()).expect("session");
        let removed = session
            .restore_fallback_progress(3, 42_000_000_000)
            .expect("restore");
        assert_eq!(removed, 3);
        assert_eq!(session.collected(), 3);
        assert_eq!(session.remaining_collectibles(), 5);
        assert_eq!(session.remaining_ns(), 42_000_000_000);
        let elapsed = SLICE_DURATION_NS - 42_000_000_000;
        assert_eq!(
            session.elapsed_ns(),
            (elapsed / SLICE_FIXED_STEP_NS) * SLICE_FIXED_STEP_NS
        );
        assert!(session.take_new_events().is_empty());
        // A clamped score never removes every playable crystal.
        let mut clamped = SliceSession::new(scene()).expect("session");
        let removed = clamped
            .restore_fallback_progress(99, 1_000_000_000)
            .unwrap();
        assert_eq!(removed, 7);
        assert_eq!(clamped.remaining_collectibles(), 1);
    }

    #[test]
    fn advance_accumulates_and_caps_with_spiral_guard() {
        let mut session = SliceSession::new(scene()).expect("session");
        let dt = SLICE_FIXED_STEP_NS;
        assert_eq!(session.advance(dt - 1, 8, far_camera()).unwrap().steps, 0);
        assert_eq!(session.accumulator_ns(), dt - 1);
        let advance = session.advance(1, 8, far_camera()).unwrap();
        assert_eq!(advance.steps, 1);
        assert_eq!(session.accumulator_ns(), 0);
        assert_eq!(session.tick_count(), 1);
        // 5 steps worth of time but only 3 allowed: two dropped.
        let advance = session.advance(dt * 5, 3, far_camera()).unwrap();
        assert_eq!(advance.steps, 3);
        assert_eq!(session.dropped_steps(), 2);
        assert_eq!(session.tick_count(), 4);
        assert!(session.advance(dt, 0, far_camera()).is_err());
    }
}
