//! Authoritative multiplayer slice for the 50-app window.
//!
//! The server side wraps the engine's [`trit_netsvc::SceneServerService`]
//! around the real slice [`SceneRuntime`] built from `crystal_slice.scene`
//! (flattened to world-space transforms so replicated snapshots are directly
//! renderable):
//!
//! - Patrol/spin/pickup/pulse/mission systems from [`crate::slice`] run at
//!   60 Hz; pickup checks every player entity (`player.owner`), freezes after
//!   `game.won` / `game.lost`, and a `net_state` system mirrors the timer,
//!   score, win/loss flags, player count and pulse counter onto a replicated
//!   `session-state` entity.
//! - [`SliceInputHandler`] accepts `{ "op": "join", ... }` inputs (spawns the
//!   client's player entity at the requested camera pose), generic
//!   `SceneComponentCommand::SetComponent` commands for `"transform"` on the
//!   caller's own player entity (authoritative validation: ownership, arena
//!   bounds, height, max step, unit scale) and `"player.callsign"` text.
//! - [`BoundSliceServer`] / [`EmbeddedServer`] own a bound TLS listener and
//!   the service; dedicated server binary and the window host both pump it.
//!
//! The client side ([`NetClient`]) runs [`SceneClientService`] on a
//! background thread with component-command prediction, joins as a player,
//! follows the window camera with a bounded-step predicted `transform`
//! command stream, and publishes a cheap [`NetClientSnapshot`] (shared
//! `Arc<ReplicationSnapshot>`, session state, prediction/network stats) for
//! the render thread. [`SnapshotTracker`] derives audio/visual events from
//! snapshot changes (collected crystals, win/lost, pulse, looping sentinels)
//! and [`snapshot_instances`] turns replicated entities into LSSMJ
//! `InstanceSpec`s.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use trit_kernel::prelude::{FrameId, Vec3Mm, WorldPos};
use trit_link::ServerConfig as LinkServerConfig;
use trit_netcode::ReplicationSnapshot;
use trit_netsvc::{
    AutoReconnectConfig, ClientAuth, ClientState, SceneClientConfig, SceneClientService,
    SceneCommandAck, SceneComponentCommand, SceneComponentPredictionConfig, SceneInputHandler,
    SceneNetError, SceneServerConfig, SceneServerService, SceneServiceReport, SceneServiceStats,
    SceneUdpClientConfig, SceneUdpServerConfig,
};
use trit_scene::{ComponentValue, EntityId, Q16_ONE, Q30_ONE, Scene, SceneError, Transform};
use trit_scene_runtime::{SceneQuery, SceneRuntime, Stage, SystemContext, SystemError};
use trit_secure::{
    AuthCredentials, AuthStore, MAX_AUTH_FRAME_BYTES, PasswordStore, RateLimitConfig, SecureConfig,
    SecureConnector, SecureError, SecureServer, ServerAuth, ServerIdentity, validate_username,
};
use trit_view_adapter::{InstanceSpec, ShapeSpec};

use crate::assets;
use crate::scene_mode::{
    COLLECTIBLE_COMPONENT, DEFAULT_RENDER_HALF_MM, RENDER_ASSET_COMPONENT, RENDER_HALF_MM_COMPONENT,
};
pub use crate::slice::PLAYER_OWNER_COMPONENT;
use crate::slice::{
    AUDIO_LOOP_COMPONENT, RESOURCE_COLLECTED, RESOURCE_LOST_EMITTED, RESOURCE_WON_EMITTED,
    SLICE_FIXED_STEP_NS, SliceSession, TIMER_LEVEL, TIMER_PULSE, build_slice_scene, yaw_q30,
};

/// Environment variable selecting the network role: `host`, `client` or
/// unset/`off` for the offline single-player slice.
pub const NET_MODE_ENV: &str = "TRIT_WINDOW_NET";
/// Client target address (`host:port`), default [`DEFAULT_NET_ADDR`].
pub const NET_ADDR_ENV: &str = "TRIT_WINDOW_NET_ADDR";
/// Host listen address, default [`DEFAULT_NET_BIND`].
pub const NET_BIND_ENV: &str = "TRIT_WINDOW_NET_BIND";
/// Authenticated username (`pilot` by default; host accepts `pilot`, `alice`
/// and `bob` unless [`NET_USERS_ENV`] overrides the list).
pub const NET_USER_ENV: &str = "TRIT_WINDOW_NET_USER";
/// Display name sent in the join payload (defaults to the sanitized callsign).
pub const NET_NAME_ENV: &str = "TRIT_WINDOW_NET_NAME";
/// 64-hex-character PSK secret (defaults to [`DEV_PSK_HEX`]).
pub const NET_PSK_ENV: &str = "TRIT_WINDOW_NET_PSK";
/// Comma-separated PSK usernames the embedded host accepts.
pub const NET_USERS_ENV: &str = "TRIT_WINDOW_NET_USERS";
/// Optional server certificate PEM path (defaults to `assets/net/dev-cert.pem`).
pub const NET_CERT_ENV: &str = "TRIT_WINDOW_NET_CERT";
/// Optional server private key PEM path (defaults to `assets/net/dev-key.pem`).
pub const NET_KEY_ENV: &str = "TRIT_WINDOW_NET_KEY";
/// Set to `1` / `true` to enable/disable the reliable UDP data plane (host
/// defaults on for loopback; plain clients default off).
pub const NET_UDP_ENV: &str = "TRIT_WINDOW_NET_UDP";

/// Default loopback bind address for the embedded host and dedicated server.
pub const DEFAULT_NET_BIND: &str = "127.0.0.1:7700";
/// Default client target address.
pub const DEFAULT_NET_ADDR: &str = "127.0.0.1:7700";
/// Development PSK secret (32 bytes of `0xA1`, dev/demo only).
pub const DEV_PSK_HEX: &str = "a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1a1";
/// Default PSK usernames accepted by the embedded host.
pub const DEFAULT_NET_USERS: &str = "pilot,alice,bob";
/// Relative path of the development server certificate (self-signed, SAN
/// `localhost` + `127.0.0.1`).
pub const DEV_CERT_RELATIVE: &str = "net/dev-cert.pem";
/// Relative path of the development server private key.
pub const DEV_KEY_RELATIVE: &str = "net/dev-key.pem";

/// Component marking the replicated session-state entity (`Bool(true)`).
pub const SESSION_STATE_COMPONENT: &str = "session.state";
/// `Int` server tick on the session-state entity.
pub const SESSION_TICK_COMPONENT: &str = "session.tick";
/// `Int` collected crystals.
pub const SESSION_COLLECTED_COMPONENT: &str = "session.collected";
/// `Int` starting crystal total.
pub const SESSION_TOTAL_COMPONENT: &str = "session.total";
/// `Int` remaining level-timer nanoseconds.
pub const SESSION_REMAINING_NS_COMPONENT: &str = "session.remaining_ns";
/// `Bool` mission won.
pub const SESSION_WON_COMPONENT: &str = "session.won";
/// `Bool` mission lost (timer expired).
pub const SESSION_LOST_COMPONENT: &str = "session.lost";
/// `Int` number of player entities.
pub const SESSION_PLAYERS_COMPONENT: &str = "session.players";
/// `Int` pulse timer completion count.
pub const SESSION_PULSE_COMPONENT: &str = "session.pulse";
/// `Text` player display name component on player entities.
pub const PLAYER_CALLSIGN_COMPONENT: &str = "player.callsign";
/// `Int` reserved player-slot number (equals the server client id) on the
/// pre-spawned player-slot entities.
pub const PLAYER_SLOT_COMPONENT: &str = "player.slot";
/// `Bool` marker set by the activation sequence after the initial spawn
/// transform; once present, player transforms are step-limited.
pub const PLAYER_SPAWNED_COMPONENT: &str = "player.spawned";
/// Name of the replicated session-state entity.
pub const SESSION_STATE_NAME: &str = "session-state";

/// Maximum player entities the authoritative input handler spawns.
pub const NET_MAX_PLAYERS: usize = 8;
/// Number of pre-spawned player slots (`player.slot` 1..=16), matching the
/// client ids the server assigns over its lifetime.
pub const NET_PLAYER_SLOTS: u64 = 16;
/// Maximum per-command player translation step accepted by the server.
pub const NET_MAX_STEP_MM: i64 = 500;
/// Per-command translation step used by the client to subdivide large camera
/// deltas (kept below [`NET_MAX_STEP_MM`] for rounding margin).
pub const NET_CLIENT_STEP_MM: i64 = 350;
/// Allowed vertical range for player transforms in millimetres.
pub const NET_MIN_Y_MM: i64 = 0;
/// Upper vertical bound for player transforms in millimetres.
pub const NET_MAX_Y_MM: i64 = 5_000;
/// Arena horizontal bound shared with the window movement clamp.
pub const NET_ARENA_MM: i64 = 19_000;
/// Minimum wall-clock interval between predicted `transform` commands.
pub const NET_COMMAND_INTERVAL: Duration = Duration::from_millis(14);

/// Anything the multiplayer slice can fail with.
#[derive(Debug)]
pub enum NetError {
    /// Invalid configuration or environment value.
    Config(String),
    /// TLS/auth transport error.
    Secure(String),
    /// Scene service/protocol error.
    Service(String),
    /// Scene/runtime data error.
    Data(String),
    /// Thread/IO error.
    Io(String),
    /// Generic error.
    Other(String),
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Config(message) => write!(f, "net config: {message}"),
            Self::Secure(message) => write!(f, "net secure: {message}"),
            Self::Service(message) => write!(f, "net service: {message}"),
            Self::Data(message) => write!(f, "net data: {message}"),
            Self::Io(message) => write!(f, "net io: {message}"),
            Self::Other(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for NetError {}

impl From<SceneNetError> for NetError {
    fn from(error: SceneNetError) -> Self {
        Self::Service(error.to_string())
    }
}

impl From<SecureError> for NetError {
    fn from(error: SecureError) -> Self {
        Self::Secure(error.to_string())
    }
}

impl From<SceneError> for NetError {
    fn from(error: SceneError) -> Self {
        Self::Data(error.to_string())
    }
}

impl From<std::io::Error> for NetError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error.to_string())
    }
}

/// Network role selected by `TRIT_WINDOW_NET`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetMode {
    /// Offline single-player slice.
    #[default]
    Off,
    /// Embedded authoritative server + local client window (also accepts
    /// remote clients).
    Host,
    /// Client window connecting to a server.
    Client,
}

impl NetMode {
    /// Parses `TRIT_WINDOW_NET`.
    pub fn parse(value: Option<&str>) -> Self {
        match value.map(|text| text.trim().to_ascii_lowercase()) {
            Some(text) if text == "host" || text == "server" => Self::Host,
            Some(text) if text == "client" || text == "join" => Self::Client,
            _ => Self::Off,
        }
    }

    /// Reads the role from the environment.
    pub fn from_env() -> Self {
        Self::parse(std::env::var(NET_MODE_ENV).ok().as_deref())
    }

    /// Whether a network role is selected.
    pub fn is_enabled(self) -> bool {
        self != Self::Off
    }

    /// Lowercase label for logs/UI.
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "offline",
            Self::Host => "host",
            Self::Client => "client",
        }
    }
}

/// Returns the development 32-byte PSK secret.
pub fn dev_psk_secret() -> [u8; 32] {
    [0xA1; 32]
}

/// Parses a 64-hex-character PSK secret.
pub fn parse_psk_hex(hex: &str) -> Result<[u8; 32], NetError> {
    let hex = hex.trim();
    if hex.len() != 64 || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(NetError::Config(format!(
            "PSK secret must be 64 hexadecimal characters (got {} chars)",
            hex.len()
        )));
    }
    let mut secret = [0u8; 32];
    for (index, byte) in secret.iter_mut().enumerate() {
        let pair = &hex[index * 2..index * 2 + 2];
        *byte = u8::from_str_radix(pair, 16)
            .map_err(|_| NetError::Config(format!("invalid PSK hex pair {pair:?}")))?;
    }
    Ok(secret)
}

/// Loads the development certificate and private key PEM files from
/// `assets/net`.
pub fn load_dev_pems() -> Result<(String, String), NetError> {
    let root = assets::asset_root().join("net");
    let cert = std::fs::read_to_string(root.join("dev-cert.pem"))
        .map_err(|error| NetError::Config(format!("read dev-cert.pem: {error}")))?;
    let key = std::fs::read_to_string(root.join("dev-key.pem"))
        .map_err(|error| NetError::Config(format!("read dev-key.pem: {error}")))?;
    Ok((cert, key))
}

/// Server-side secure listener settings: 5 s handshake timeout, 25 ms IO
/// timeout, link-default snapshot limits, default auth rate limiter.
pub fn default_server_secure_config() -> SecureConfig {
    SecureConfig {
        handshake_timeout: Duration::from_secs(5),
        io_timeout: Duration::from_millis(25),
        max_auth_frame_bytes: MAX_AUTH_FRAME_BYTES,
        limits: LinkServerConfig::default().outbound_limits(),
        rate_limit: RateLimitConfig::default(),
    }
}

/// Client-side connector settings: 5 s handshake timeout, short 6 ms IO
/// timeout so the background worker polls and sends commands responsively.
pub fn default_client_secure_config() -> SecureConfig {
    SecureConfig {
        handshake_timeout: Duration::from_secs(5),
        io_timeout: Duration::from_millis(6),
        max_auth_frame_bytes: MAX_AUTH_FRAME_BYTES,
        limits: LinkServerConfig::default().outbound_limits(),
        rate_limit: RateLimitConfig::default(),
    }
}

/// Builds `ServerAuth` from PSK and/or password entries.
pub fn build_server_auth(
    psk: &[(String, [u8; 32])],
    passwords: &[(String, String)],
) -> Result<ServerAuth, NetError> {
    if psk.is_empty() && passwords.is_empty() {
        return Err(NetError::Config(
            "at least one PSK or password user is required".to_owned(),
        ));
    }
    let psk_store = if psk.is_empty() {
        None
    } else {
        let mut store = AuthStore::new();
        for (user, secret) in psk {
            store
                .insert(user, *secret)
                .map_err(|error| NetError::Config(format!("PSK user {user:?}: {error}")))?;
        }
        Some(store)
    };
    let password_store = if passwords.is_empty() {
        None
    } else {
        let mut store =
            PasswordStore::new().map_err(|error| NetError::Secure(error.to_string()))?;
        for (user, password) in passwords {
            store
                .set_password(user, password)
                .map_err(|error| NetError::Config(format!("password user {user:?}: {error}")))?;
        }
        Some(store)
    };
    Ok(match (psk_store, password_store) {
        (Some(store), None) => ServerAuth::psk(store),
        (None, Some(store)) => ServerAuth::password(store),
        (Some(psk), Some(password)) => ServerAuth::psk_or_password(psk, password),
        (None, None) => unreachable!("checked at least one auth source"),
    })
}

/// Configuration of a bound authoritative slice server.
#[derive(Clone, Debug)]
pub struct SliceServerOptions {
    /// TLS listen address (`host:port`).
    pub bind: String,
    /// Optional reliable UDP direct bind address (`host:port`).
    pub udp_bind: Option<String>,
    /// Server certificate chain PEM.
    pub cert_pem: String,
    /// Server private key PEM.
    pub key_pem: String,
    /// PSK users.
    pub psk: Vec<(String, [u8; 32])>,
    /// Password users.
    pub passwords: Vec<(String, String)>,
    /// Session lease length in ticks.
    pub lease_ticks: u64,
    /// Authoritative tick interval in nanoseconds.
    pub tick_interval_ns: u64,
    /// Maximum joined sessions.
    pub max_clients: usize,
}

impl SliceServerOptions {
    /// Options for the local demo host: dev certificate/key, `pilot`/`alice`/
    /// `bob` with the development PSK, default loopback bind and 60 Hz ticks.
    pub fn dev_host(bind: impl Into<String>, udp_bind: Option<String>) -> Result<Self, NetError> {
        let (cert_pem, key_pem) = load_dev_pems()?;
        let secret = dev_psk_secret();
        let psk = DEFAULT_NET_USERS
            .split(',')
            .map(|user| (user.trim().to_owned(), secret))
            .collect();
        Ok(Self {
            bind: bind.into(),
            udp_bind,
            cert_pem,
            key_pem,
            psk,
            passwords: Vec::new(),
            lease_ticks: 300,
            tick_interval_ns: SLICE_FIXED_STEP_NS,
            max_clients: NET_MAX_PLAYERS,
        })
    }
}

/// Encodes a player transform component value for a pose.
pub fn player_transform_value(
    position_mm: [i64; 3],
    rotation_q30: [i32; 4],
) -> Result<ComponentValue, NetError> {
    Transform::from_trs(position_mm, rotation_q30, [Q16_ONE; 3])
        .to_component_value()
        .map_err(NetError::from)
}

/// Builds the yaw-only rotation quaternion (`[0, sin(yaw/2), 0, cos(yaw/2)]`)
/// for `yaw_deg` degrees.
pub fn yaw_rotation_q30(yaw_deg: f32) -> [i32; 4] {
    yaw_q30(f64::from(yaw_deg).to_radians())
}

/// Sanitizes a player display name (trim, drop control characters, max 24
/// chars, fallback `PLAYER`).
pub fn sanitize_player_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|ch| !ch.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(24)
        .collect();
    if cleaned.is_empty() {
        "PLAYER".to_owned()
    } else {
        cleaned
    }
}

/// Material asset id used for a player's skinned crystal avatar.
pub fn expected_player_asset(client_id: u64) -> i64 {
    13 + (client_id.saturating_sub(1) % 5) as i64
}

/// Builds the ordered predicted commands that claim and configure the
/// player's reserved slot: `player.owner`, `player.callsign`, `render.asset`,
/// `render.half_mm` and the initial `transform` at `pose`.
pub fn activation_commands(
    slot: EntityId,
    client_id: u64,
    display_name: &str,
    pose: NetPose,
) -> Result<Vec<SceneComponentCommand>, NetError> {
    let callsign = sanitize_player_name(display_name);
    let transform = player_transform_value(pose.position_mm, pose.rotation_q30)?;
    Ok(vec![
        SceneComponentCommand::SetComponent {
            entity: slot,
            name: PLAYER_OWNER_COMPONENT.to_owned(),
            value: ComponentValue::Int(client_id.min(i64::MAX as u64) as i64),
        },
        SceneComponentCommand::SetComponent {
            entity: slot,
            name: PLAYER_CALLSIGN_COMPONENT.to_owned(),
            value: ComponentValue::Text(callsign),
        },
        SceneComponentCommand::SetComponent {
            entity: slot,
            name: RENDER_ASSET_COMPONENT.to_owned(),
            value: ComponentValue::Int(expected_player_asset(client_id)),
        },
        SceneComponentCommand::SetComponent {
            entity: slot,
            name: RENDER_HALF_MM_COMPONENT.to_owned(),
            value: ComponentValue::Vec3i([300, 450, 300]),
        },
        SceneComponentCommand::SetComponent {
            entity: slot,
            name: "transform".to_owned(),
            value: transform,
        },
        SceneComponentCommand::SetComponent {
            entity: slot,
            name: PLAYER_SPAWNED_COMPONENT.to_owned(),
            value: ComponentValue::Bool(true),
        },
    ])
}

fn flatten_scene_to_world(scene: &Scene) -> Result<Scene, NetError> {
    let ids = scene.entities();
    let mut baked = Vec::with_capacity(ids.len());
    for id in &ids {
        let world = scene.world_transform(*id)?;
        let rotation = crate::scene_mode::world_rotation_q30(scene, *id)
            .map_err(|error| NetError::Data(format!("world rotation for {id}: {error}")))?;
        baked.push((*id, world.translation, rotation));
    }
    let mut flat = scene.clone();
    for id in &ids {
        flat.detach(*id)?;
    }
    for (id, translation, rotation) in baked {
        flat.set_transform(id, Transform::from_trs(translation, rotation, [Q16_ONE; 3]))?;
    }
    Ok(flat)
}

fn apply_state_components(
    scene: &mut Scene,
    state: EntityId,
    total: u32,
) -> Result<(), SceneError> {
    scene.set_component(state, SESSION_STATE_COMPONENT, ComponentValue::Bool(true))?;
    scene.set_component(state, SESSION_TICK_COMPONENT, ComponentValue::Int(0))?;
    scene.set_component(state, SESSION_COLLECTED_COMPONENT, ComponentValue::Int(0))?;
    scene.set_component(
        state,
        SESSION_TOTAL_COMPONENT,
        ComponentValue::Int(i64::from(total)),
    )?;
    scene.set_component(
        state,
        SESSION_REMAINING_NS_COMPONENT,
        ComponentValue::Int(crate::slice::SLICE_DURATION_NS.min(i64::MAX as u64) as i64),
    )?;
    scene.set_component(state, SESSION_WON_COMPONENT, ComponentValue::Bool(false))?;
    scene.set_component(state, SESSION_LOST_COMPONENT, ComponentValue::Bool(false))?;
    scene.set_component(state, SESSION_PLAYERS_COMPONENT, ComponentValue::Int(0))?;
    scene.set_component(state, SESSION_PULSE_COMPONENT, ComponentValue::Int(0))?;
    Ok(())
}

/// Builds the authoritative multiplayer runtime: slice scene flattened to
/// world-space transforms, slice systems, replicated `session-state` entity
/// and the `net_state` system that mirrors score/timer/win/loss/players/pulse
/// onto that entity every tick.
pub fn build_multiplayer_runtime() -> Result<(SceneRuntime, EntityId), NetError> {
    let document = build_slice_scene().map_err(|error| NetError::Data(error.to_string()))?;
    let scene = flatten_scene_to_world(document.scene())?;
    let mut session =
        SliceSession::new(scene).map_err(|error| NetError::Data(error.to_string()))?;
    let total = session.total_collectibles();
    let state = {
        let runtime = session.runtime_mut();
        let state = runtime.scene_mut().spawn_named(SESSION_STATE_NAME)?;
        runtime
            .scene_mut()
            .set_transform(state, Transform::identity())?;
        apply_state_components(runtime.scene_mut(), state, total)?;
        runtime
            .schedule_mut()
            .add_system(
                Stage::Last,
                "net_state",
                Box::new(
                    move |ctx: &mut SystemContext<'_>| -> Result<(), SystemError> {
                        let collected = ctx
                            .resources
                            .get_i64(RESOURCE_COLLECTED)
                            .unwrap_or(0)
                            .max(0);
                        let remaining = ctx
                            .timers
                            .get(TIMER_LEVEL)
                            .map_or(0, |timer| timer.remaining_ns());
                        let won_flag = ctx
                            .resources
                            .get_bool(RESOURCE_WON_EMITTED)
                            .unwrap_or(false);
                        let won = won_flag || (total > 0 && collected >= i64::from(total));
                        let lost = ctx
                            .resources
                            .get_bool(RESOURCE_LOST_EMITTED)
                            .unwrap_or(false);
                        let players = ctx
                            .query(&SceneQuery::new().with(PLAYER_OWNER_COMPONENT)?)?
                            .len() as i64;
                        let pulse = ctx.timers.get(TIMER_PULSE).map_or(0, |timer| {
                            timer.times_finished().min(i64::MAX as u64) as i64
                        });
                        let tick = ctx.time.tick.saturating_add(1).min(i64::MAX as u64) as i64;
                        let scene = &mut *ctx.scene;
                        scene.set_component(
                            state,
                            SESSION_TICK_COMPONENT,
                            ComponentValue::Int(tick),
                        )?;
                        scene.set_component(
                            state,
                            SESSION_COLLECTED_COMPONENT,
                            ComponentValue::Int(collected),
                        )?;
                        scene.set_component(
                            state,
                            SESSION_REMAINING_NS_COMPONENT,
                            ComponentValue::Int(remaining.min(i64::MAX as u64) as i64),
                        )?;
                        scene.set_component(
                            state,
                            SESSION_WON_COMPONENT,
                            ComponentValue::Bool(won),
                        )?;
                        scene.set_component(
                            state,
                            SESSION_LOST_COMPONENT,
                            ComponentValue::Bool(lost),
                        )?;
                        scene.set_component(
                            state,
                            SESSION_PLAYERS_COMPONENT,
                            ComponentValue::Int(players),
                        )?;
                        scene.set_component(
                            state,
                            SESSION_PULSE_COMPONENT,
                            ComponentValue::Int(pulse),
                        )?;
                        Ok(())
                    },
                ),
            )
            .map_err(|error| NetError::Data(format!("schedule net_state: {error}")))?;
        for slot in 1..=NET_PLAYER_SLOTS {
            let entity = runtime
                .scene_mut()
                .spawn_named(&format!("player-slot-{slot}"))?;
            runtime
                .scene_mut()
                .set_transform(entity, Transform::from_translation([0, 1_600, -12_000]))?;
            runtime.scene_mut().set_component(
                entity,
                PLAYER_SLOT_COMPONENT,
                ComponentValue::Int(slot.min(i64::MAX as u64) as i64),
            )?;
        }
        runtime
            .validate()
            .map_err(|error| NetError::Data(format!("runtime validate: {error}")))?;
        state
    };
    Ok((session.into_runtime(), state))
}

/// Authoritative input handler for the multiplayer slice.
///
/// Each authenticated client id owns the pre-spawned player slot entity whose
/// `player.slot` equals that id. Clients claim and configure their slot with
/// predicted `SceneComponentCommand::SetComponent` commands:
/// - `player.owner` must equal the caller's authenticated client id (claims
///   the slot; only claimed slots participate in pickup and replication as
///   players);
/// - `player.callsign` (canonical sanitized text, <= 24 chars),
///   `render.asset` (the deterministic avatar asset), `render.half_mm`
///   (`[300, 450, 300]`) and `transform` (unit scale, arena bounds, height,
///   per-command step <= [`NET_MAX_STEP_MM`]) are only accepted on the
///   caller's own claimed slot.
///
/// Commands for other entities, `RemoveComponent`, `UpsertEntity` and unknown
/// components are rejected.
#[derive(Debug, Default)]
pub struct SliceInputHandler {
    _private: (),
}

impl SliceInputHandler {
    /// Creates an empty handler.
    pub fn new() -> Self {
        Self::default()
    }

    fn slot_entity(scene: &Scene, client: u64) -> Option<EntityId> {
        if client == 0 || client > NET_PLAYER_SLOTS {
            return None;
        }
        let wanted = client as i64;
        scene.entities().into_iter().find(|id| {
            scene
                .entity(*id)
                .and_then(|entity| entity.component(PLAYER_SLOT_COMPONENT))
                .and_then(ComponentValue::as_i64)
                == Some(wanted)
        })
    }

    fn claimed_by(scene: &Scene, slot: EntityId, client: u64) -> bool {
        scene
            .entity(slot)
            .and_then(|entity| entity.component(PLAYER_OWNER_COMPONENT))
            .and_then(ComponentValue::as_i64)
            == Some(client as i64)
    }

    fn apply_command(
        &mut self,
        runtime: &mut SceneRuntime,
        client: u64,
        payload: &ComponentValue,
    ) -> Result<(), String> {
        let command = trit_netsvc::decode_component_command(payload)
            .map_err(|error| format!("invalid command: {error}"))?;
        let SceneComponentCommand::SetComponent {
            entity,
            name,
            value,
        } = command
        else {
            return Err("only set commands are accepted from players".to_owned());
        };
        let slot = Self::slot_entity(runtime.scene(), client).ok_or_else(|| {
            format!("no player slot reserved for client {client} (slots 1..={NET_PLAYER_SLOTS})")
        })?;
        if entity != slot {
            return Err(format!(
                "client {client} may only modify its own player slot"
            ));
        }
        match name.as_str() {
            PLAYER_OWNER_COMPONENT => {
                let ComponentValue::Int(owner) = value else {
                    return Err("player.owner must be Int".to_owned());
                };
                if owner != client.min(i64::MAX as u64) as i64 {
                    return Err("player.owner must equal the authenticated client id".to_owned());
                }
                runtime
                    .scene_mut()
                    .set_component(slot, PLAYER_OWNER_COMPONENT, ComponentValue::Int(owner))
                    .map_err(|error| format!("claim player slot: {error}"))?;
                Ok(())
            }
            PLAYER_CALLSIGN_COMPONENT => {
                if !Self::claimed_by(runtime.scene(), slot, client) {
                    return Err("claim player.owner before configuring the player".to_owned());
                }
                let ComponentValue::Text(text) = &value else {
                    return Err("player.callsign must be Text".to_owned());
                };
                if text.is_empty()
                    || text.chars().count() > 24
                    || text.chars().any(char::is_control)
                    || sanitize_player_name(text) != *text
                {
                    return Err("player.callsign must be canonical sanitized text".to_owned());
                }
                runtime
                    .scene_mut()
                    .set_component(slot, PLAYER_CALLSIGN_COMPONENT, value.clone())
                    .map_err(|error| format!("set callsign: {error}"))?;
                Ok(())
            }
            RENDER_ASSET_COMPONENT => {
                if !Self::claimed_by(runtime.scene(), slot, client) {
                    return Err("claim player.owner before configuring the player".to_owned());
                }
                let ComponentValue::Int(asset) = value else {
                    return Err("render.asset must be Int".to_owned());
                };
                if asset != expected_player_asset(client) {
                    return Err(format!(
                        "player render.asset must be {}",
                        expected_player_asset(client)
                    ));
                }
                runtime
                    .scene_mut()
                    .set_component(slot, RENDER_ASSET_COMPONENT, ComponentValue::Int(asset))
                    .map_err(|error| format!("set player render asset: {error}"))?;
                Ok(())
            }
            RENDER_HALF_MM_COMPONENT => {
                if !Self::claimed_by(runtime.scene(), slot, client) {
                    return Err("claim player.owner before configuring the player".to_owned());
                }
                let ComponentValue::Vec3i(half) = value else {
                    return Err("render.half_mm must be Vec3i".to_owned());
                };
                if half != [300, 450, 300] {
                    return Err("player render.half_mm must be [300, 450, 300]".to_owned());
                }
                runtime
                    .scene_mut()
                    .set_component(slot, RENDER_HALF_MM_COMPONENT, ComponentValue::Vec3i(half))
                    .map_err(|error| format!("set player shape: {error}"))?;
                Ok(())
            }
            "transform" => {
                if !Self::claimed_by(runtime.scene(), slot, client) {
                    return Err("claim player.owner before configuring the player".to_owned());
                }
                let transform = Transform::from_component_value(&value)
                    .map_err(|error| format!("invalid player transform: {error}"))?;
                if transform.scale_q16 != [Q16_ONE; 3] {
                    return Err("player transform scale must be 1".to_owned());
                }
                let position = transform.translation_mm;
                if position[0].abs() > NET_ARENA_MM || position[2].abs() > NET_ARENA_MM {
                    return Err("player position is outside the arena".to_owned());
                }
                if !(NET_MIN_Y_MM..=NET_MAX_Y_MM).contains(&position[1]) {
                    return Err("player height is outside the allowed range".to_owned());
                }
                let spawned = runtime
                    .scene()
                    .entity(slot)
                    .and_then(|entity| entity.component(PLAYER_SPAWNED_COMPONENT))
                    .and_then(ComponentValue::as_bool)
                    == Some(true);
                if spawned {
                    let current = runtime
                        .scene()
                        .transform(slot)
                        .map_err(|error| format!("player transform: {error}"))?;
                    let dx = i128::from(position[0]) - i128::from(current.translation_mm[0]);
                    let dy = i128::from(position[1]) - i128::from(current.translation_mm[1]);
                    let dz = i128::from(position[2]) - i128::from(current.translation_mm[2]);
                    let limit = i128::from(NET_MAX_STEP_MM);
                    if dx * dx + dy * dy + dz * dz > limit * limit {
                        return Err(format!("player movement step exceeds {NET_MAX_STEP_MM} mm"));
                    }
                }
                runtime
                    .scene_mut()
                    .set_transform(slot, transform)
                    .map_err(|error| format!("set player transform: {error}"))?;
                Ok(())
            }
            PLAYER_SPAWNED_COMPONENT => {
                if !Self::claimed_by(runtime.scene(), slot, client) {
                    return Err("claim player.owner before configuring the player".to_owned());
                }
                if value != ComponentValue::Bool(true) {
                    return Err("player.spawned must be true".to_owned());
                }
                runtime
                    .scene_mut()
                    .set_component(slot, PLAYER_SPAWNED_COMPONENT, ComponentValue::Bool(true))
                    .map_err(|error| format!("set player spawned: {error}"))?;
                Ok(())
            }
            other => Err(format!("component {other:?} is not client-writable")),
        }
    }
}

impl SceneInputHandler for SliceInputHandler {
    fn apply(
        &mut self,
        runtime: &mut SceneRuntime,
        client: trit_netsvc::SceneClientId,
        _seq: u64,
        payload: &ComponentValue,
    ) -> Result<(), String> {
        let map = payload
            .as_map()
            .ok_or_else(|| "input payload must be a Map".to_owned())?;
        let op = map
            .get("op")
            .and_then(ComponentValue::as_str)
            .ok_or_else(|| "input payload is missing text field \"op\"".to_owned())?;
        match op {
            "set" | "remove" | "upsert" => self.apply_command(runtime, client.get(), payload),
            other => Err(format!("unknown input op {other:?}")),
        }
    }
}

/// Removes player entities whose session (including lease) no longer exists.
pub fn reap_disconnected_players(service: &mut SceneServerService) -> usize {
    let live: BTreeSet<u64> = service
        .clients()
        .into_iter()
        .map(|info| info.client.get())
        .collect();
    let mut remove = Vec::new();
    for id in service.runtime().scene().entities() {
        let Some(entity) = service.runtime().scene().entity(id) else {
            continue;
        };
        if let Some(ComponentValue::Int(owner)) = entity.component(PLAYER_OWNER_COMPONENT)
            && *owner > 0
            && !live.contains(&(*owner as u64))
        {
            remove.push(id);
        }
    }
    let scene = service.runtime_mut().scene_mut();
    let mut removed = 0;
    for id in remove {
        if scene.despawn(id) {
            removed += 1;
        }
    }
    removed
}

/// A bound authoritative slice server service (listener already accepting,
/// runtime built, input handler installed).
pub struct BoundSliceServer {
    /// Underlying scene service.
    pub service: SceneServerService,
    /// TLS listen address.
    pub addr: SocketAddr,
    /// Reliable UDP address when configured.
    pub udp_addr: Option<SocketAddr>,
    last_reap: Instant,
}

impl BoundSliceServer {
    /// Pumps queued network events and due ticks with `timeout`, and reaps
    /// players whose leases expired (checked every 200 ms).
    pub fn pump(&mut self, timeout: Duration) -> Result<SceneServiceReport, NetError> {
        let report = self.service.poll(timeout)?;
        if self.last_reap.elapsed() >= Duration::from_millis(200) {
            self.last_reap = Instant::now();
            let _ = reap_disconnected_players(&mut self.service);
        }
        Ok(report)
    }

    /// Gracefully shuts the service down.
    pub fn shutdown(&mut self) -> Result<SceneServiceStats, NetError> {
        Ok(self.service.shutdown()?)
    }

    /// Cumulative service stats.
    pub fn stats(&self) -> SceneServiceStats {
        self.service.stats()
    }
}

/// Binds a TLS listener, builds the multiplayer slice runtime and returns the
/// ready-to-pump server handle.
pub fn bind_slice_server(options: &SliceServerOptions) -> Result<BoundSliceServer, NetError> {
    let identity = ServerIdentity::from_pem(&options.cert_pem, &options.key_pem)
        .map_err(|error| NetError::Config(format!("server certificate/key: {error}")))?;
    let auth = build_server_auth(&options.psk, &options.passwords)?;
    let secure = SecureServer::bind_with_auth(
        options.bind.as_str(),
        identity,
        auth,
        default_server_secure_config(),
    )?;
    let addr = secure
        .local_addr()
        .map_err(|error| NetError::Secure(format!("local addr: {error}")))?;
    let (runtime, _state) = build_multiplayer_runtime()?;
    let mut config = SceneServerConfig {
        tick_interval_ns: options.tick_interval_ns,
        lease_ticks: options.lease_ticks,
        max_clients: options.max_clients,
        ..SceneServerConfig::default()
    };
    if let Some(udp_bind) = &options.udp_bind {
        let udp_addr: SocketAddr = udp_bind
            .parse()
            .map_err(|error| NetError::Config(format!("invalid udp bind {udp_bind:?}: {error}")))?;
        config.udp = Some(SceneUdpServerConfig::direct(udp_addr));
    }
    config.validate()?;
    let service =
        SceneServerService::new(secure, runtime, config, Box::new(SliceInputHandler::new()))?;
    let udp_addr = service.udp_local_addr();
    Ok(BoundSliceServer {
        service,
        addr,
        udp_addr,
        last_reap: Instant::now(),
    })
}

/// Replicated session state parsed from a snapshot's `session-state` entity.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SessionState {
    /// Snapshot tick.
    pub tick: u64,
    /// Collected crystals.
    pub collected: u32,
    /// Starting crystal total.
    pub total: u32,
    /// Remaining level-timer nanoseconds.
    pub remaining_ns: u64,
    /// Mission won.
    pub won: bool,
    /// Mission lost.
    pub lost: bool,
    /// Player entity count.
    pub players: u32,
    /// Pulse timer completion count.
    pub pulse: u64,
}

impl SessionState {
    /// Parses the session-state entity from `snapshot`.
    pub fn from_snapshot(snapshot: &ReplicationSnapshot) -> Option<Self> {
        for components in snapshot.entities.values() {
            if components
                .get(SESSION_STATE_COMPONENT)
                .and_then(ComponentValue::as_bool)
                != Some(true)
            {
                continue;
            }
            let number = |name: &str| -> u64 {
                components
                    .get(name)
                    .and_then(ComponentValue::as_i64)
                    .unwrap_or(0)
                    .max(0) as u64
            };
            let flag = |name: &str| -> bool {
                components
                    .get(name)
                    .and_then(ComponentValue::as_bool)
                    .unwrap_or(false)
            };
            return Some(Self {
                tick: snapshot.tick,
                collected: number(SESSION_COLLECTED_COMPONENT).min(u64::from(u32::MAX)) as u32,
                total: number(SESSION_TOTAL_COMPONENT).min(u64::from(u32::MAX)) as u32,
                remaining_ns: number(SESSION_REMAINING_NS_COMPONENT),
                won: flag(SESSION_WON_COMPONENT),
                lost: flag(SESSION_LOST_COMPONENT),
                players: number(SESSION_PLAYERS_COMPONENT).min(u64::from(u32::MAX)) as u32,
                pulse: number(SESSION_PULSE_COMPONENT),
            });
        }
        None
    }
}

/// Finds the player entity owned by `client_id` in a snapshot.
pub fn find_player_entity(snapshot: &ReplicationSnapshot, client_id: u64) -> Option<EntityId> {
    let owner = client_id.min(i64::MAX as u64) as i64;
    snapshot.entities.iter().find_map(|(entity, components)| {
        match components.get(PLAYER_OWNER_COMPONENT) {
            Some(ComponentValue::Int(value)) if *value == owner => Some(*entity),
            _ => None,
        }
    })
}

/// Finds the pre-spawned player slot entity reserved for `client_id` (present
/// even before the slot is claimed).
pub fn find_player_slot(snapshot: &ReplicationSnapshot, client_id: u64) -> Option<EntityId> {
    if client_id == 0 || client_id > NET_PLAYER_SLOTS {
        return None;
    }
    let wanted = client_id as i64;
    snapshot.entities.iter().find_map(|(entity, components)| {
        match components.get(PLAYER_SLOT_COMPONENT) {
            Some(ComponentValue::Int(value)) if *value == wanted => Some(*entity),
            _ => None,
        }
    })
}

fn transform_from_state(
    state: &trit_netsvc::SceneComponentState,
    entity: EntityId,
) -> Option<([i64; 3], [i32; 4])> {
    let components = state.entity_components(entity)?;
    parse_transform(components).map(|transform| (transform.translation_mm, transform.rotation_q30))
}

fn parse_transform(components: &BTreeMap<String, ComponentValue>) -> Option<Transform> {
    match components.get("transform") {
        Some(value) => Transform::from_component_value(value).ok(),
        None => Some(Transform::identity()),
    }
}

/// Builds renderable LSSMJ instances from a replicated snapshot (flattened
/// world-space transforms); the local player's own entity is skipped.
pub fn snapshot_instances(
    snapshot: &ReplicationSnapshot,
    frame: FrameId,
    local_client_id: Option<u64>,
) -> Result<Vec<InstanceSpec>, NetError> {
    let mut instances = Vec::new();
    for (entity, components) in &snapshot.entities {
        if let Some(ComponentValue::Bool(false)) = components.get("visible") {
            continue;
        }
        if let Some(local) = local_client_id
            && let Some(ComponentValue::Int(owner)) = components.get(PLAYER_OWNER_COMPONENT)
            && *owner > 0
            && *owner as u64 == local
        {
            continue;
        }
        let Some(ComponentValue::Int(asset_raw)) = components.get(RENDER_ASSET_COMPONENT) else {
            continue;
        };
        if *asset_raw <= 0 {
            continue;
        }
        let half_mm = match components.get(RENDER_HALF_MM_COMPONENT) {
            Some(ComponentValue::Vec3i(half)) if half.iter().all(|axis| *axis > 0) => *half,
            _ => DEFAULT_RENDER_HALF_MM,
        };
        let transform = parse_transform(components).ok_or_else(|| {
            NetError::Data(format!(
                "entity {entity} has an invalid transform component"
            ))
        })?;
        let rotation = transform.rotation_q30;
        instances.push(InstanceSpec {
            id: entity.get(),
            asset: *asset_raw as u64,
            position: WorldPos::new(
                frame,
                Vec3Mm::new(
                    transform.translation_mm[0],
                    transform.translation_mm[1],
                    transform.translation_mm[2],
                ),
            ),
            prev_position: None,
            rotation_q30: (rotation != [0, 0, 0, Q30_ONE]).then_some(rotation),
            prev_rotation_q30: None,
            shape: Some(ShapeSpec::Box { half_mm }),
            flags: 0,
        });
    }
    Ok(instances)
}

/// Extracts `(clip, world position)` pairs for `audio.loop` entities in
/// ascending entity order.
pub fn snapshot_loop_entries(snapshot: &ReplicationSnapshot) -> Vec<(String, [i64; 3])> {
    let mut out = Vec::new();
    for components in snapshot.entities.values() {
        let Some(ComponentValue::Text(clip)) = components.get(AUDIO_LOOP_COMPONENT) else {
            continue;
        };
        let position = parse_transform(components)
            .map(|transform| transform.translation_mm)
            .unwrap_or([0; 3]);
        out.push((clip.clone(), position));
    }
    out
}

/// Events derived from a newly applied snapshot.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SnapshotEvents {
    /// A newer snapshot tick was observed.
    pub tick_changed: bool,
    /// World positions of crystals that disappeared since the last snapshot.
    pub collected_positions: Vec<[i64; 3]>,
    /// `game.won` transitioned to true.
    pub won_fired: bool,
    /// `game.lost` transitioned to true.
    pub lost_fired: bool,
    /// Newly completed pulse periods.
    pub pulses_fired: u64,
    /// Loop entity set changed (including the first snapshot).
    pub loops_changed: bool,
    /// Current looping entries (only meaningful when `loops_changed`).
    pub loop_entries: Vec<(String, [i64; 3])>,
}

/// Tracks snapshots across frames to derive audio/UI events and per-frame
/// loop positions without re-firing on repeated reads of the same tick.
#[derive(Debug, Default)]
pub struct SnapshotTracker {
    last_tick: Option<u64>,
    collectibles: BTreeMap<u64, [i64; 3]>,
    loop_keys: Vec<(u64, String)>,
    loop_entries: Vec<(String, [i64; 3])>,
    loop_positions: Vec<[i64; 3]>,
    prev_won: bool,
    prev_lost: bool,
    prev_pulse: u64,
}

impl SnapshotTracker {
    /// Creates an empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Last processed snapshot tick.
    pub fn last_tick(&self) -> Option<u64> {
        self.last_tick
    }

    /// Current looping voice positions by slot index.
    pub fn loop_positions(&self) -> &[[i64; 3]] {
        &self.loop_positions
    }

    /// Current looping entries `(clip, position)`.
    pub fn loop_entries(&self) -> &[(String, [i64; 3])] {
        &self.loop_entries
    }

    /// Processes `snapshot` and returns events. Repeated calls for the same
    /// tick return default (no) events; a tick regression (server restart)
    /// re-baselines without firing collection events.
    pub fn update(
        &mut self,
        snapshot: &ReplicationSnapshot,
        session: Option<&SessionState>,
    ) -> SnapshotEvents {
        if self.last_tick == Some(snapshot.tick) {
            return SnapshotEvents::default();
        }
        let regressed = self
            .last_tick
            .is_some_and(|previous| snapshot.tick < previous);
        let first = self.last_tick.is_none();

        let mut collectibles: BTreeMap<u64, [i64; 3]> = BTreeMap::new();
        for (entity, components) in &snapshot.entities {
            if components
                .get(COLLECTIBLE_COMPONENT)
                .and_then(ComponentValue::as_bool)
                == Some(true)
            {
                let position = parse_transform(components)
                    .map(|transform| transform.translation_mm)
                    .unwrap_or([0; 3]);
                collectibles.insert(entity.get(), position);
            }
        }
        let mut collected_positions = Vec::new();
        if !first && !regressed {
            for (id, position) in &self.collectibles {
                if !collectibles.contains_key(id) {
                    collected_positions.push(*position);
                }
            }
        }

        let loop_entries = snapshot_loop_entries(snapshot);
        let loop_keys: Vec<(u64, String)> = snapshot
            .entities
            .iter()
            .filter_map(
                |(entity, components)| match components.get(AUDIO_LOOP_COMPONENT) {
                    Some(ComponentValue::Text(clip)) => Some((entity.get(), clip.clone())),
                    _ => None,
                },
            )
            .collect();
        let loops_changed = first || regressed || loop_keys != self.loop_keys;
        let loop_positions: Vec<[i64; 3]> = loop_entries.iter().map(|(_, pos)| *pos).collect();

        let mut won_fired = false;
        let mut lost_fired = false;
        let mut pulses_fired = 0;
        if let Some(session) = session {
            if first || regressed {
                self.prev_won = session.won;
                self.prev_lost = session.lost;
                self.prev_pulse = session.pulse;
            } else {
                won_fired = session.won && !self.prev_won;
                lost_fired = session.lost && !self.prev_lost;
                pulses_fired = session.pulse.saturating_sub(self.prev_pulse);
                self.prev_won = session.won;
                self.prev_lost = session.lost;
                self.prev_pulse = session.pulse;
            }
        }

        self.last_tick = Some(snapshot.tick);
        self.collectibles = collectibles;
        self.loop_keys = loop_keys;
        if loops_changed {
            self.loop_entries = loop_entries.clone();
            self.loop_positions = loop_positions;
        } else {
            self.loop_positions = loop_entries.iter().map(|(_, pos)| *pos).collect();
            for (entry, (_, pos)) in self.loop_entries.iter_mut().zip(&loop_entries) {
                entry.1 = *pos;
            }
        }
        SnapshotEvents {
            tick_changed: true,
            collected_positions,
            won_fired,
            lost_fired,
            pulses_fired,
            loops_changed,
            loop_entries,
        }
    }
}

/// Client connection status shown in the HUD.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetClientStatus {
    /// TLS/join handshake in progress (or initial connect retries).
    #[default]
    Connecting,
    /// Joined and receiving snapshots.
    Joined,
    /// Transport lost; automatic/explicit reconnect in progress.
    Disconnected,
    /// Fatal setup/connection error; the worker stopped.
    Failed,
}

impl NetClientStatus {
    /// Uppercase label for the HUD.
    pub fn label(self) -> &'static str {
        match self {
            Self::Connecting => "CONNECTING",
            Self::Joined => "JOINED",
            Self::Disconnected => "DISCONNECTED",
            Self::Failed => "FAILED",
        }
    }
}

/// Throttled client state published by the background network worker.
#[derive(Clone, Debug)]
pub struct NetClientSnapshot {
    /// Connection lifecycle status.
    pub status: NetClientStatus,
    /// Short human-readable detail ("online", "online+udp", error text, ...).
    pub detail: String,
    /// Server-assigned client id.
    pub client_id: Option<u64>,
    /// Server-assigned session token.
    pub session: Option<u64>,
    /// Last replicated snapshot tick.
    pub tick: u64,
    /// Latest replicated snapshot (shared, cheap to clone).
    pub replicated: Arc<ReplicationSnapshot>,
    /// Parsed `session-state` entity, when present.
    pub session_state: Option<SessionState>,
    /// Local player entity id, once spawned by the server.
    pub local_entity: Option<u64>,
    /// Authoritative local player translation from the latest snapshot.
    pub local_authoritative_mm: Option<[i64; 3]>,
    /// Predicted local player translation from the command predictor.
    pub local_predicted_mm: Option<[i64; 3]>,
    /// Whether the current welcome resumed a leased session.
    pub welcome_resumed: bool,
    /// Cumulative successful reconnects.
    pub reconnect_count: u64,
    /// Highest input sequence acknowledged in a snapshot.
    pub acked_input_seq: u64,
    /// Predicted transform commands sent.
    pub commands_sent: u64,
    /// CommandAck messages received.
    pub command_acks: u64,
    /// Reject messages received.
    pub rejects: u64,
    /// Snapshots applied.
    pub snapshots_applied: u64,
    /// Full snapshots applied.
    pub snapshots_full: u64,
    /// Delta snapshots applied.
    pub snapshots_delta: u64,
    /// Cumulative misprediction reconciliations.
    pub mispredicts: u64,
    /// Replayed pending commands in the latest reconciliation.
    pub last_replayed_inputs: usize,
    /// Whether the latest reconciliation was mispredicted.
    pub last_mispredicted: bool,
    /// Whether the reliable UDP data plane is active.
    pub udp_active: bool,
    /// Last rejected command error, if any.
    pub last_command_error: Option<String>,
    /// Last server rejection message, if any.
    pub last_reject: Option<String>,
    /// Last transport/protocol error, if any.
    pub last_error: Option<String>,
}

impl Default for NetClientSnapshot {
    fn default() -> Self {
        Self {
            status: NetClientStatus::Connecting,
            detail: "starting".to_owned(),
            client_id: None,
            session: None,
            tick: 0,
            replicated: Arc::new(ReplicationSnapshot::new(0)),
            session_state: None,
            local_entity: None,
            local_authoritative_mm: None,
            local_predicted_mm: None,
            welcome_resumed: false,
            reconnect_count: 0,
            acked_input_seq: 0,
            commands_sent: 0,
            command_acks: 0,
            rejects: 0,
            snapshots_applied: 0,
            snapshots_full: 0,
            snapshots_delta: 0,
            mispredicts: 0,
            last_replayed_inputs: 0,
            last_mispredicted: false,
            udp_active: false,
            last_command_error: None,
            last_reject: None,
            last_error: None,
        }
    }
}

/// Configuration for [`NetClient`].
#[derive(Clone, Debug)]
pub struct NetClientConfig {
    /// Server TLS address.
    pub server_addr: SocketAddr,
    /// Server name verified against the certificate (default `localhost`).
    pub server_name: String,
    /// Authenticated PSK username.
    pub user: String,
    /// Player display name sent in the join payload.
    pub display_name: String,
    /// 32-byte PSK secret.
    pub psk: [u8; 32],
    /// Trusted server certificate PEM (self-signed dev cert by default).
    pub cert_pem: String,
    /// Enable the reliable UDP data plane.
    pub udp: bool,
    /// Budget for initial connection retries before reporting failure.
    pub connect_retry: Duration,
}

impl NetClientConfig {
    /// Local demo defaults: `server_name = "localhost"`, 20 s connect retry.
    pub fn new(
        server_addr: SocketAddr,
        user: impl Into<String>,
        display_name: impl Into<String>,
        psk: [u8; 32],
        cert_pem: String,
        udp: bool,
    ) -> Self {
        Self {
            server_addr,
            server_name: "localhost".to_owned(),
            user: user.into(),
            display_name: display_name.into(),
            psk,
            cert_pem,
            udp,
            connect_retry: Duration::from_secs(20),
        }
    }
}

/// Camera pose mirrored to the server as the local player's transform.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NetPose {
    /// Position in millimetres (camera/eye position).
    pub position_mm: [i64; 3],
    /// Rotation quaternion in Q30 (yaw about +Y).
    pub rotation_q30: [i32; 4],
    /// Yaw in millidegrees used in the join payload.
    pub yaw_mdeg: i64,
}

impl Default for NetPose {
    fn default() -> Self {
        Self {
            position_mm: [0, 1_600, -12_000],
            rotation_q30: [0, 0, 0, Q30_ONE],
            yaw_mdeg: 0,
        }
    }
}

struct NetShared {
    view: NetClientSnapshot,
    desired_pose: NetPose,
    desired_version: u64,
    drop_transport_requested: bool,
}

/// Background-threaded scene client with component-command prediction.
pub struct NetClient {
    shared: Arc<Mutex<NetShared>>,
    stop: Arc<AtomicBool>,
    join: Option<JoinHandle<()>>,
}

impl fmt::Debug for NetClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NetClient")
            .field(
                "finished",
                &self.join.as_ref().is_none_or(|join| join.is_finished()),
            )
            .finish_non_exhaustive()
    }
}

impl NetClient {
    /// Starts the background client worker. Connection/retry happens on the
    /// worker thread; read [`NetClient::snapshot`] for status.
    pub fn connect(config: NetClientConfig) -> Result<Self, NetError> {
        validate_username(&config.user)?;
        if config.server_name.is_empty() {
            return Err(NetError::Config("server_name must not be empty".to_owned()));
        }
        if config.cert_pem.is_empty() {
            return Err(NetError::Config(
                "certificate PEM must not be empty".to_owned(),
            ));
        }
        // Validate TLS material eagerly so obvious configuration errors are
        // synchronous.
        let _ = SecureConnector::new_with_config(&config.cert_pem, default_client_secure_config())?;
        let shared = Arc::new(Mutex::new(NetShared {
            view: NetClientSnapshot::default(),
            desired_pose: NetPose::default(),
            desired_version: 0,
            drop_transport_requested: false,
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let worker_shared = Arc::clone(&shared);
        let worker_stop = Arc::clone(&stop);
        let join = thread::Builder::new()
            .name("trit-slice-net-client".to_owned())
            .spawn(move || client_worker(config, worker_shared, worker_stop))?;
        Ok(Self {
            shared,
            stop,
            join: Some(join),
        })
    }

    /// Cheap snapshot of the latest client state (shared snapshot `Arc`).
    pub fn snapshot(&self) -> NetClientSnapshot {
        lock_shared(&self.shared).view.clone()
    }

    /// Updates the desired camera pose; the worker sends a bounded-step
    /// predicted `transform` command when it changes and the local player
    /// entity is known.
    pub fn set_desired_pose(&self, position_mm: [i64; 3], rotation_q30: [i32; 4], yaw_mdeg: i64) {
        let mut shared = lock_shared(&self.shared);
        let pose = NetPose {
            position_mm,
            rotation_q30,
            yaw_mdeg,
        };
        if shared.desired_pose != pose {
            shared.desired_pose = pose;
            shared.desired_version = shared.desired_version.wrapping_add(1);
        }
    }

    /// Asks the worker to drop its transport once so `auto_reconnect` / lease
    /// resume can be exercised without stopping the server.
    pub fn request_reconnect(&self) {
        lock_shared(&self.shared).drop_transport_requested = true;
    }

    /// Whether the worker thread has exited.
    pub fn is_finished(&self) -> bool {
        self.join.as_ref().is_none_or(JoinHandle::is_finished)
    }

    /// Stops the worker, disconnects cleanly if joined, and joins the thread.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for NetClient {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn lock_shared(shared: &Arc<Mutex<NetShared>>) -> std::sync::MutexGuard<'_, NetShared> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn publish(shared: &Arc<Mutex<NetShared>>, view: NetClientSnapshot) {
    lock_shared(shared).view = view;
}

fn sleep_interruptible(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(20)));
    }
}

fn direct_udp_local_bind(server_addr: SocketAddr) -> SocketAddr {
    if let SocketAddr::V4(_) = server_addr {
        if server_addr.ip().is_loopback() {
            return SocketAddr::new(server_addr.ip(), 0);
        }
        if let Ok(probe) = std::net::UdpSocket::bind("0.0.0.0:0") {
            let _ = probe.connect(server_addr);
            if let Ok(local) = probe.local_addr()
                && !local.ip().is_unspecified()
            {
                return SocketAddr::new(local.ip(), 0);
            }
        }
        return SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), 0);
    }
    SocketAddr::from(([0, 0, 0, 0], 0))
}

fn connect_client(config: &NetClientConfig) -> Result<SceneClientService, NetError> {
    let connector =
        SecureConnector::new_with_config(&config.cert_pem, default_client_secure_config())?;
    let credentials = AuthCredentials::new(&config.user, config.psk)?;
    let client_config = SceneClientConfig {
        server_name: config.server_name.clone(),
        connect_timeout: Duration::from_secs(3),
        auto_reconnect: Some(AutoReconnectConfig {
            max_attempts: 12,
            backoff: Duration::from_millis(120),
            max_total: Duration::from_secs(6),
        }),
        prediction: None,
        command_prediction: Some(SceneComponentPredictionConfig::default()),
        udp: config
            .udp
            .then(|| SceneUdpClientConfig::direct(direct_udp_local_bind(config.server_addr))),
    };
    SceneClientService::connect(
        connector,
        config.server_addr,
        &config.display_name,
        ClientAuth::Psk(credentials),
        client_config,
    )
    .map_err(NetError::from)
}

fn client_worker(config: NetClientConfig, shared: Arc<Mutex<NetShared>>, stop: Arc<AtomicBool>) {
    let mut view = NetClientSnapshot::default();
    let connect_deadline = Instant::now() + config.connect_retry;
    let mut client = loop {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match connect_client(&config) {
            Ok(client) => break client,
            Err(error) => {
                view.status = NetClientStatus::Connecting;
                view.detail = format!("connect failed: {error}");
                view.last_error = Some(error.to_string());
                publish(&shared, view.clone());
                if Instant::now() >= connect_deadline {
                    view.status = NetClientStatus::Failed;
                    view.detail = format!("connect failed: {error}");
                    publish(&shared, view);
                    return;
                }
                sleep_interruptible(&stop, Duration::from_millis(200));
            }
        }
    };
    view.status = NetClientStatus::Joined;
    view.detail = "connected".to_owned();
    view.last_error = None;
    publish(&shared, view.clone());

    let mut session: Option<u64> = None;
    let mut joined_client_id: Option<u64> = None;
    let mut activated: Option<(u64, Option<u64>)> = None;
    let mut replicated_arc: Arc<ReplicationSnapshot> = Arc::new(ReplicationSnapshot::new(0));
    let mut last_tick_seen = u64::MAX;
    let mut local_entity: Option<EntityId> = None;
    let mut last_pose_base: Option<[i64; 3]> = None;
    let mut last_sent_rotation: Option<[i32; 4]> = None;
    let mut last_predicted_local: Option<([i64; 3], [i32; 4])> = None;
    let mut last_command_at = Instant::now() - Duration::from_secs(1);
    let mut last_reconnect_try = Instant::now() - Duration::from_secs(2);
    let mut last_reconcile_marker: Option<(u64, usize, bool)> = None;
    let mut last_ack_marker: Option<(u64, bool)> = None;
    let mut last_reject_text: Option<String> = None;
    let mut commands_sent = 0u64;
    let mut command_acks = 0u64;
    let mut rejects = 0u64;
    let mut snapshots_applied = 0u64;
    let mut snapshots_full = 0u64;
    let mut snapshots_delta = 0u64;
    let mut mispredicts = 0u64;

    loop {
        if stop.load(Ordering::Relaxed) {
            break;
        }
        let drop_requested = {
            let mut guard = lock_shared(&shared);
            std::mem::take(&mut guard.drop_transport_requested)
        };
        if drop_requested {
            client.drop_transport();
        }

        let report = match client.poll(Duration::from_millis(6)) {
            Ok(report) => report,
            Err(error) => {
                view.last_error = Some(error.to_string());
                view.detail = format!("poll error: {error}");
                publish(&shared, view.clone());
                if client.state() == ClientState::Closed {
                    view.status = NetClientStatus::Failed;
                    publish(&shared, view.clone());
                    break;
                }
                sleep_interruptible(&stop, Duration::from_millis(30));
                continue;
            }
        };
        if report.reconnected && !client.welcome().is_some_and(|welcome| welcome.resumed) {
            activated = None;
        }
        snapshots_applied = snapshots_applied.saturating_add(report.snapshots);
        snapshots_full = snapshots_full.saturating_add(report.snapshots_full);
        snapshots_delta = snapshots_delta.saturating_add(report.snapshots_delta);
        command_acks = command_acks.saturating_add(report.command_acks);
        rejects = rejects.saturating_add(report.rejects);

        if client.state() == ClientState::Disconnected {
            view.status = NetClientStatus::Disconnected;
            view.detail = client
                .disconnect_info()
                .map_or_else(|| "transport lost".to_owned(), |info| info.reason.clone());
            view.reconnect_count = client.reconnect_count();
            view.udp_active = client.udp_active();
            publish(&shared, view.clone());
            if !stop.load(Ordering::Relaxed)
                && last_reconnect_try.elapsed() >= Duration::from_millis(500)
            {
                last_reconnect_try = Instant::now();
                match client.reconnect() {
                    Ok(reconnect) => {
                        if !reconnect.welcome.resumed {
                            joined_client_id = None;
                            session = None;
                            activated = None;
                            local_entity = None;
                            last_pose_base = None;
                            last_sent_rotation = None;
                            last_predicted_local = None;
                        }
                        view.last_error = None;
                    }
                    Err(error) => {
                        view.detail = format!("reconnect failed: {error}");
                        view.last_error = Some(error.to_string());
                    }
                }
            } else {
                sleep_interruptible(&stop, Duration::from_millis(30));
            }
            continue;
        }
        if client.state() != ClientState::Joined {
            continue;
        }

        let current_client_id = client.client_id().map(|id| id.get());
        let current_session = client.session().map(|token| token.get());
        if current_client_id != joined_client_id || current_session != session {
            joined_client_id = current_client_id;
            session = current_session;
            local_entity = None;
            last_pose_base = None;
            last_sent_rotation = None;
            last_predicted_local = None;
            activated = None;
        }

        // Refresh the replicated snapshot when the server tick advanced.
        if client.tick() != last_tick_seen {
            last_tick_seen = client.tick();
            replicated_arc = Arc::new(client.replicated().clone());
            local_entity = current_client_id.and_then(|id| find_player_slot(&replicated_arc, id));
            let predicted_now = local_entity.and_then(|entity| {
                client
                    .command_predictor()
                    .and_then(|predictor| transform_from_state(predictor.state(), entity))
            });
            if let (Some(previous), Some(current)) = (last_predicted_local, predicted_now) {
                let mispredicted = previous != current;
                view.last_mispredicted = mispredicted;
                if mispredicted {
                    mispredicts = mispredicts.saturating_add(1);
                }
            }
            last_predicted_local = predicted_now;
        }
        let authoritative_transform =
            local_entity.and_then(|entity| replicated_arc.get(entity).and_then(parse_transform));
        let authoritative_position = authoritative_transform.map(|t| t.translation_mm);
        let authoritative_rotation = authoritative_transform.map(|t| t.rotation_q30);
        if last_pose_base.is_none()
            && let Some(position) = authoritative_position
        {
            last_pose_base = Some(position);
            last_sent_rotation = authoritative_rotation;
        }

        let desired_pose = lock_shared(&shared).desired_pose;
        // Claim/configure the reserved player slot with predicted commands.
        if let Some(entity) = local_entity
            && let Some(client_id) = current_client_id
            && activated != Some((client_id, session))
        {
            match activation_commands(entity, client_id, &config.display_name, desired_pose) {
                Ok(commands) => {
                    let mut ok = true;
                    for command in commands {
                        match client.predict_command(command) {
                            Ok(_seq) => commands_sent = commands_sent.saturating_add(1),
                            Err(SceneNetError::PredictionNotReady(detail)) => {
                                view.last_command_error =
                                    Some(format!("activation not ready: {detail}"));
                                ok = false;
                                break;
                            }
                            Err(error) => {
                                view.last_command_error =
                                    Some(format!("activation failed: {error}"));
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok {
                        activated = Some((client_id, session));
                        last_pose_base = Some(desired_pose.position_mm);
                        last_sent_rotation = Some(desired_pose.rotation_q30);
                        last_predicted_local = client
                            .command_predictor()
                            .and_then(|predictor| transform_from_state(predictor.state(), entity));
                        last_command_at = Instant::now();
                        view.last_command_error = None;
                    }
                }
                Err(error) => view.last_command_error = Some(error.to_string()),
            }
        }

        // Follow the camera with bounded-step predicted transform commands.
        if let Some(entity) = local_entity
            && current_client_id.is_some_and(|client_id| activated == Some((client_id, session)))
            && let Some(base) = last_pose_base
            && last_command_at.elapsed() >= NET_COMMAND_INTERVAL
        {
            let dx = i128::from(desired_pose.position_mm[0]) - i128::from(base[0]);
            let dy = i128::from(desired_pose.position_mm[1]) - i128::from(base[1]);
            let dz = i128::from(desired_pose.position_mm[2]) - i128::from(base[2]);
            let distance_sq = dx * dx + dy * dy + dz * dz;
            let max_step = i128::from(NET_CLIENT_STEP_MM);
            let target_position = if distance_sq > max_step * max_step {
                let distance = (distance_sq as f64).sqrt();
                let scale = f64::from(NET_CLIENT_STEP_MM as i32) / distance;
                [
                    base[0] + (dx as f64 * scale).round() as i64,
                    base[1] + (dy as f64 * scale).round() as i64,
                    base[2] + (dz as f64 * scale).round() as i64,
                ]
            } else {
                desired_pose.position_mm
            };
            let base_rotation = last_sent_rotation.unwrap_or([0, 0, 0, Q30_ONE]);
            let rotation = desired_pose.rotation_q30;
            if target_position != base || rotation != base_rotation {
                match player_transform_value(target_position, rotation) {
                    Ok(value) => {
                        let command = SceneComponentCommand::SetComponent {
                            entity,
                            name: "transform".to_owned(),
                            value,
                        };
                        last_command_at = Instant::now();
                        match client.predict_command(command) {
                            Ok(_seq) => {
                                commands_sent = commands_sent.saturating_add(1);
                                last_pose_base = Some(target_position);
                                last_sent_rotation = Some(rotation);
                                last_predicted_local =
                                    client.command_predictor().and_then(|predictor| {
                                        transform_from_state(predictor.state(), entity)
                                    });
                                view.last_command_error = None;
                            }
                            Err(SceneNetError::PredictionNotReady(detail)) => {
                                view.last_command_error =
                                    Some(format!("prediction not ready: {detail}"));
                            }
                            Err(error) => {
                                view.last_command_error =
                                    Some(format!("predict command failed: {error}"));
                            }
                        }
                    }
                    Err(error) => {
                        view.last_command_error = Some(error.to_string());
                    }
                }
            }
        }

        // Reconciliation bookkeeping (replayed count only; local misprediction
        // is measured on the local player's predicted transform above because
        // the whole replicated world changes every tick).
        if let Some(reconcile) = client.last_command_reconcile() {
            let marker = (reconcile.acked_seq, reconcile.replayed_inputs, false);
            if last_reconcile_marker != Some(marker) {
                last_reconcile_marker = Some(marker);
                view.last_replayed_inputs = reconcile.replayed_inputs;
            }
        }
        let last_ack: Option<SceneCommandAck> = client.last_command_ack().cloned();
        if let Some(ack) = &last_ack {
            let marker = (ack.seq, ack.accepted);
            if last_ack_marker != Some(marker) {
                last_ack_marker = Some(marker);
                if !ack.accepted {
                    view.last_command_error = Some(
                        ack.error
                            .clone()
                            .unwrap_or_else(|| format!("command {} rejected", ack.seq)),
                    );
                    last_pose_base = authoritative_position;
                    last_sent_rotation = authoritative_rotation;
                }
            }
        }
        if let Some(reject) = client.last_reject() {
            let text = reject.to_string();
            if last_reject_text.as_deref() != Some(text.as_str()) {
                last_reject_text = Some(text.clone());
                view.last_reject = Some(text);
            }
        }

        let local_predicted_mm = local_entity
            .and_then(|entity| {
                client
                    .command_predictor()
                    .and_then(|predictor| predictor.state().entity_components(entity))
                    .and_then(parse_transform)
            })
            .map(|transform| transform.translation_mm);

        view.status = NetClientStatus::Joined;
        view.detail = if client.udp_active() {
            "online+udp".to_owned()
        } else {
            "online".to_owned()
        };
        view.client_id = current_client_id;
        view.session = current_session;
        view.tick = client.tick();
        view.session_state = SessionState::from_snapshot(&replicated_arc);
        view.replicated = Arc::clone(&replicated_arc);
        view.local_entity = local_entity.map(EntityId::get);
        view.local_authoritative_mm = authoritative_position;
        view.local_predicted_mm = local_predicted_mm;
        view.welcome_resumed = client.welcome().is_some_and(|welcome| welcome.resumed);
        view.reconnect_count = client.reconnect_count();
        view.acked_input_seq = client.acked_input_seq();
        view.commands_sent = commands_sent;
        view.command_acks = command_acks;
        view.rejects = rejects;
        view.snapshots_applied = snapshots_applied;
        view.snapshots_full = snapshots_full;
        view.snapshots_delta = snapshots_delta;
        view.mispredicts = mispredicts;
        view.udp_active = client.udp_active();
        view.last_error = None;
        publish(&shared, view.clone());
    }

    if client.state() == ClientState::Joined || client.state() == ClientState::Disconnected {
        let _ = client.disconnect();
    }
    view.status = if view.status == NetClientStatus::Failed {
        NetClientStatus::Failed
    } else {
        NetClientStatus::Disconnected
    };
    view.detail = "stopped".to_owned();
    publish(&shared, view);
}
