//! Playable crystal-collection demo: winit + LSSMJ 3D surface + TRIT runtime.
//!
//! This is an application shell. It owns the window and game rules, translates
//! OS input into engine input values, drives `Runtime` fixed steps, and lets the
//! LSSMJ scene backend render the `SceneFrame` plus an HUD canvas.

mod diagnostics;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use diagnostics::{
    AutoSave, AutoSaveData, CrashMarker, FileLogger, install_panic_hook, sanitize_callsign,
};
use lssmj_glass::{GlassCanvas, GlassPresetId, GlassStyle, GlassSurface};
use lssmj_scene_wgpu::{PostFxSettings, SceneWgpuBackend};
use lssmj_ui::unicode::FontFace;
use lssmj_ui::{ColumnLayout, RichText, TextStyle, Theme, Ui, UiCanvas, UiInput, UiKey};
use lssmj_view::{FrameOutput, InputEvent, InputKind, PointerSample};
use trit_cook_lssmj::CookedAssetRuntime;
use trit_input::InputFrame;
use trit_kernel::prelude::*;
use trit_runtime::Runtime;
use trit_window::assets;
use trit_window::device_audio::DeviceAudio;
use trit_window::game::{Game, Status};
use trit_window::net::{
    self, BoundSliceServer, NetClient, NetClientSnapshot, NetClientStatus, NetMode, SessionState,
    SliceServerOptions, SnapshotTracker,
};
use trit_window::scene_mode::DemoMode;
use trit_window::slice::{
    EVENT_AUDIO_PULSE, EVENT_COLLECT, EVENT_GAME_LOST, EVENT_GAME_WON, SLICE_FIXED_STEP_NS,
    SliceSession, load_slice_scene, slice_scene_path,
};
use trit_window::slice_audio::SliceAudio;
use trit_world::World;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, Ime, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};
use winit::window::{Window, WindowId};

const CLEAR: [f32; 4] = [0.035, 0.055, 0.095, 1.0];
const STEP_NS: u64 = 1_000_000_000 / 60;
const EYE_MM: i64 = 1_600;
const ARENA_MM: i64 = 19_000;
const MOVE_MM_S: f64 = 3_600.0;
const COLLECT_MM: i128 = 1_450;
const TOTAL_CRYSTALS: u32 = 8;
const GAME_NS: u64 = 60_000_000_000;
const CYAN: [f32; 4] = [0.25, 1.0, 0.95, 1.0];
const WHITE: [f32; 4] = [0.94, 0.97, 1.0, 1.0];
const DIM: [f32; 4] = [0.62, 0.68, 0.78, 1.0];
const AMBER: [f32; 4] = [1.0, 0.72, 0.22, 1.0];
const GREEN: [f32; 4] = [0.35, 1.0, 0.55, 1.0];
const RED: [f32; 4] = [1.0, 0.36, 0.32, 1.0];
const PANEL: [f32; 4] = [0.015, 0.025, 0.045, 0.86];
const AUTOSAVE_INTERVAL: Duration = Duration::from_secs(5);
const AUTOSAVE_FILE: &str = "autosave.txt";
const DATA_DIR_ENV: &str = "TRIT_WINDOW_DATA_DIR";
const SLICE_MAX_STEPS: u32 = 8;
const SLICE_AUTOSAVE_SLOT: &str = "autosave";
const SLICE_QUICK_SLOT: &str = "quick";

fn env_window_size(default: (u32, u32)) -> (u32, u32) {
    let Ok(raw) = std::env::var("TRIT_WINDOW_SIZE") else {
        return default;
    };
    let parsed = raw.trim().to_lowercase();
    let mut parts = parsed.split('x');
    let width = parts.next().and_then(|v| v.parse::<u32>().ok());
    let height = parts.next().and_then(|v| v.parse::<u32>().ok());
    match (width, height) {
        (Some(w), Some(h)) if (640..=2560).contains(&w) && (480..=1600).contains(&h) => (w, h),
        _ => default,
    }
}

fn env_frames() -> u64 {
    std::env::var("TRIT_WINDOW_FRAMES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

/// Directory that holds `logs/`, `running.marker` and `autosave.txt`.
/// `TRIT_WINDOW_DATA_DIR` overrides the default (current working directory).
fn data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os(DATA_DIR_ENV).filter(|value| !value.is_empty()) {
        return PathBuf::from(dir);
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn autosave_snapshot(game: &Game, callsign: &str, camera_mm: [i64; 3]) -> AutoSaveData {
    AutoSaveData {
        callsign: callsign.to_owned(),
        score: game.score(),
        total: game.total(),
        remaining_ns: game.remaining_ns(),
        elapsed_ns: game.elapsed_ns(),
        pos_x_mm: camera_mm[0],
        pos_z_mm: camera_mm[2],
        saved_unix: 0,
    }
}

/// Writes `autosave.txt` when `force` is set (a crystal was just collected) or
/// when the periodic interval elapsed. Failures are logged, never fatal.
/// Returns whether a save was attempted.
#[allow(clippy::too_many_arguments)]
fn autosave_if_due(
    game: &Game,
    callsign: &str,
    autosave: &AutoSave,
    last_save: &mut Option<Instant>,
    logger: &FileLogger,
    camera_mm: [i64; 3],
    force: bool,
) -> bool {
    let now = Instant::now();
    if !force && !autosave.should_save(*last_save, now) {
        return false;
    }
    let snapshot = autosave_snapshot(game, callsign, camera_mm);
    match autosave.save(&snapshot) {
        Ok(()) => {
            *last_save = Some(now);
            logger.info(
                "autosave",
                &format!(
                    "saved callsign={} score={}/{} remaining_s={}",
                    sanitize_callsign(&snapshot.callsign),
                    snapshot.score,
                    snapshot.total,
                    snapshot.remaining_ns.div_ceil(1_000_000_000)
                ),
            );
        }
        Err(error) => {
            *last_save = Some(now);
            logger.warn("autosave", &format!("save failed: {error}"));
        }
    }
    true
}

fn warn_logger(logger: &FileLogger, target: &str, line: &str) {
    eprintln!("{line}");
    logger.warn(target, line);
}

/// Rebuilds the app-level [`Game`] view from slice runtime state (score,
/// elapsed clock and level timer) so HUD/mission panels match restored state.
fn game_from_slice(slice: &SliceSession) -> Game {
    let total = slice.total_collectibles();
    let mut game = Game::new(total, GAME_NS);
    let collected = slice.collected().min(total);
    if slice.is_level_over() {
        if collected > 0 {
            game.collect(collected);
        }
        if game.status() == Status::Playing {
            let remaining = game.remaining_ns();
            game.advance(remaining);
        }
    } else {
        let elapsed = slice.elapsed_ns().min(GAME_NS);
        if elapsed > 0 {
            game.advance(elapsed);
        }
        if collected > 0 {
            game.collect(collected);
        }
    }
    game
}

/// Rebuilds a playable game from an autosave snapshot: `Playing`, at least one
/// nanosecond left on the clock, score clamped below the crystal total and
/// `elapsed + remaining == GAME_NS`. `None` when the snapshot has no time left.
fn restored_game(saved: &AutoSaveData) -> Option<Game> {
    if saved.remaining_ns == 0 {
        return None;
    }
    let remaining = saved.remaining_ns.clamp(1, GAME_NS);
    let elapsed = GAME_NS - remaining;
    let score = saved.score.min(TOTAL_CRYSTALS.saturating_sub(1));
    let mut game = Game::new(TOTAL_CRYSTALS, GAME_NS);
    game.collect(score);
    game.advance(elapsed);
    (game.status() == Status::Playing && game.remaining_ns() > 0).then_some(game)
}

/// Rebuilds the app-level [`Game`] view from the replicated authoritative
/// `session-state` (score, remaining timer, won/lost flags).
fn game_from_session_state(state: &SessionState) -> Game {
    let total = state.total;
    let collected = state.collected.min(total);
    let mut game = Game::new(total, GAME_NS);
    if state.won && !state.lost {
        let elapsed = GAME_NS
            .saturating_sub(state.remaining_ns.max(1))
            .min(GAME_NS.saturating_sub(1));
        if elapsed > 0 {
            game.advance(elapsed);
        }
        let target = if total > 0 { total } else { collected };
        if target > 0 {
            game.collect(target);
        }
    } else if state.lost {
        if collected > 0 {
            game.collect(collected);
        }
        if game.status() == Status::Playing {
            let remaining = game.remaining_ns();
            game.advance(remaining);
        }
    } else {
        let elapsed = GAME_NS.saturating_sub(state.remaining_ns).min(GAME_NS);
        if elapsed > 0 {
            game.advance(elapsed);
        }
        if collected > 0 {
            game.collect(collected);
        }
    }
    game
}

/// Removes already-collected crystals from a freshly built world so a recovered
/// score matches the number of crystals still present.
fn restore_world_progress(runtime: &mut Runtime, collected: u32) {
    if collected == 0 {
        return;
    }
    let Some(scene_id) = runtime.active_scene() else {
        return;
    };
    let Some(world) = runtime.scene(scene_id) else {
        return;
    };
    let mut targets = Vec::new();
    'scan: for zone in world.zones() {
        for body in zone.bodies() {
            if body.asset < 10 {
                continue;
            }
            targets.push((zone.id(), body.id));
            if targets.len() as u32 >= collected {
                break 'scan;
            }
        }
    }
    if let Some(world) = runtime.scene_mut(scene_id) {
        for (zone, body) in targets {
            world.despawn(zone, body);
        }
    }
}

fn demo_world() -> World {
    let path = assets::asset_root().join("levels/demo.trit");
    World::load_scene(&path).unwrap_or_else(|error| {
        panic!(
            "load editor-authored level {}: {error} (run author_level first)",
            path.display()
        )
    })
}

fn load_font() -> Option<FontFace> {
    let mut candidates = vec![assets::asset_root().join("fonts/NotoSansSC-VF.ttf")];
    candidates.push(PathBuf::from("C:/Windows/Fonts/simhei.ttf"));
    for path in candidates {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        if let Ok(face) = FontFace::from_bytes(bytes, 0) {
            return Some(face);
        }
    }
    None
}

fn build_frame_runtime() -> Runtime {
    let mut graph = FrameGraph::new();
    let root = graph
        .add_root("Universe", FrameKind::Universe)
        .expect("root frame");
    Runtime::new(
        graph,
        WorldPos::new(root, Vec3Mm::new(0, EYE_MM, -12_000)),
        0.12,
        89.0,
    )
    .with_fixed_step_ns(STEP_NS)
}

fn build_runtime() -> Runtime {
    build_frame_runtime().with_world(demo_world())
}

fn key_code(code: KeyCode) -> Option<u32> {
    match code {
        KeyCode::KeyW => Some(87),
        KeyCode::KeyA => Some(65),
        KeyCode::KeyS => Some(83),
        KeyCode::KeyD => Some(68),
        KeyCode::ShiftLeft => Some(16),
        _ => None,
    }
}

fn apply_movement(camera: &mut WorldPos, yaw_deg: f32, held: &BTreeSet<u32>, dt_ns: u64) {
    let forward = i64::from(held.contains(&87)) - i64::from(held.contains(&83));
    let strafe = i64::from(held.contains(&68)) - i64::from(held.contains(&65));
    if forward == 0 && strafe == 0 {
        camera.local_mm.y = EYE_MM;
        return;
    }
    let yaw = f64::from(yaw_deg.to_radians());
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let mut dx = sin_yaw * forward as f64 + cos_yaw * strafe as f64;
    let mut dz = cos_yaw * forward as f64 - sin_yaw * strafe as f64;
    let length = (dx * dx + dz * dz).sqrt();
    dx /= length;
    dz /= length;
    let distance = MOVE_MM_S * dt_ns as f64 / 1_000_000_000.0;
    camera.local_mm.x =
        (camera.local_mm.x + (dx * distance).round() as i64).clamp(-ARENA_MM, ARENA_MM);
    camera.local_mm.z =
        (camera.local_mm.z + (dz * distance).round() as i64).clamp(-ARENA_MM, ARENA_MM);
    camera.local_mm.y = EYE_MM;
}

fn collect_nearby(runtime: &mut Runtime) -> u32 {
    let Some(scene_id) = runtime.active_scene() else {
        return 0;
    };
    let camera = runtime.camera().local_mm;
    let Some(world) = runtime.scene(scene_id) else {
        return 0;
    };
    let mut collected = Vec::new();
    for zone in world.zones() {
        for body in zone.bodies() {
            if body.asset < 10 {
                continue;
            }
            let dx = i128::from(body.center_mm[0] - camera.x);
            let dz = i128::from(body.center_mm[2] - camera.z);
            if dx * dx + dz * dz <= COLLECT_MM * COLLECT_MM {
                collected.push((zone.id(), body.id));
            }
        }
    }
    if let Some(world) = runtime.scene_mut(scene_id) {
        for (zone, body) in &collected {
            world.despawn(*zone, *body);
        }
    }
    collected.len() as u32
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuAction {
    None,
    Resume,
    Restart,
    Quit,
    SwitchMode,
    QuickSave,
    QuickLoad,
}

fn game_hud_scale(width: f32, height: f32) -> f32 {
    (height / 400.0).min(width / 420.0).clamp(1.0, 3.0)
}

fn game_pause_panel(width: f32, height: f32) -> [f32; 4] {
    let panel_width = (width * 0.9).min(700.0);
    let panel_height = (height * 0.94).min(700.0);
    [
        (width - panel_width) * 0.5,
        (height - panel_height) * 0.5,
        panel_width,
        panel_height,
    ]
}

/// Pause card geometry: `(panel, ui_scale, content, bottom_pad)`. `content`
/// keeps text and controls clear of the glass card's squircle corners, and
/// `bottom_pad` keeps the scrollable manual from touching the card's bottom
/// edge.
fn game_pause_layout(width: f32, height: f32) -> ([f32; 4], f32, [f32; 4], f32) {
    let panel = game_pause_panel(width, height);
    let hs = (height / 600.0).clamp(0.68, 1.15);
    let inset = (14.0 * hs).clamp(10.0, 18.0);
    let content = [
        panel[0] + inset,
        panel[1] + 4.0 * hs,
        (panel[2] - inset * 2.0).max(40.0),
        (panel[3] - 8.0 * hs).max(40.0),
    ];
    let bottom_pad = (14.0 * hs).clamp(10.0, 16.0);
    (panel, hs, content, bottom_pad)
}

fn game_hud_panels(
    width: f32,
    height: f32,
    has_scene: bool,
    paused: bool,
) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let scale = game_hud_scale(width, height);
    let hud_h = if has_scene {
        76.0 * scale
    } else {
        62.0 * scale
    };
    let top = [12.0, 10.0, (width - 24.0).max(40.0), hud_h];
    let bottom_h = 32.0 * scale;
    let bottom = [
        12.0,
        (height - bottom_h - 4.0).max(0.0),
        (width - 24.0).max(40.0),
        bottom_h,
    ];
    let pause = game_pause_panel(width, height);
    let _ = paused;
    (top, bottom, pause)
}

fn game_glass_style(radius: f32, pause: bool) -> GlassStyle {
    let mut style = GlassPresetId::Regular.style();
    style.corner_radius_px = radius;
    style.squircle = 0.38;
    style.opacity = if pause { 0.74 } else { 0.72 };
    style.blur.enabled = true;
    style.blur.radius_px = if pause { 26.0 } else { 22.0 };
    style.blur.quality = 3;
    style.blur.saturation = 1.32;
    style.blur.brightness = 0.01;
    style.blur.contrast = 1.05;
    style.lens.enabled = true;
    style.lens.bevel_px = if pause { 26.0 } else { 20.0 };
    style.lens.thickness = 0.68;
    style.lens.ior = 1.48;
    style.lens.dispersion_px = 1.0;
    style.lens.falloff = 2.0;
    style.tint.enabled = true;
    style.tint.color = if pause {
        [0.012, 0.026, 0.050, 0.70]
    } else {
        [0.012, 0.024, 0.042, 0.78]
    };
    style.tint.tint_strength = 0.56;
    style.tint.luminance_adapt = 0.48;
    style.rim.enabled = true;
    style.rim.width_px = 1.7;
    style.rim.color = [0.70, 0.88, 1.0, 0.96];
    style.rim.intensity = 1.25;
    style.rim.light_deg = 228.0;
    style.rim.sharpness = 2.5;
    style.rim.inner_glow = 0.22;
    style.rim.top_line = 0.8;
    style.shadow.enabled = true;
    style.shadow.offset_x = 0.0;
    style.shadow.offset_y = 10.0;
    style.shadow.blur_px = if pause { 30.0 } else { 20.0 };
    style.shadow.spread_px = 0.0;
    style.shadow.ambient = 0.32;
    style.shadow.key = 0.48;
    style.clamped()
}

fn fit_text_scale(ui: &UiCanvas, text: &str, scale: f32, max_width: f32) -> f32 {
    let raw = ui.text_size(text, scale)[0];
    if raw > max_width && raw > 1.0 {
        scale * (max_width / raw)
    } else {
        scale
    }
}

fn truncate_text_width(ui: &UiCanvas, text: &str, scale: f32, max_width: f32) -> String {
    if ui.text_size(text, scale)[0] <= max_width {
        return text.to_owned();
    }
    let char_w = (8.0 * scale).max(1.0);
    let keep = ((max_width / char_w).floor() as usize)
        .saturating_sub(3)
        .max(8);
    let mut out: String = text.chars().take(keep).collect();
    out.push_str("...");
    out
}

fn game_theme() -> Theme {
    Theme {
        panel: [0.020, 0.040, 0.072, 0.30],
        panel_border: [0.48, 0.76, 1.0, 0.62],
        text: [0.95, 0.98, 1.0, 1.0],
        text_dim: [0.68, 0.76, 0.87, 1.0],
        accent: [0.36, 0.86, 1.0, 1.0],
        hover: [0.14, 0.30, 0.48, 0.62],
        pressed: [0.18, 0.40, 0.60, 0.72],
        disabled: [0.10, 0.13, 0.17, 0.55],
        focus: [1.0, 0.76, 0.28, 1.0],
        danger: [1.0, 0.38, 0.34, 1.0],
        success: [0.36, 0.86, 0.56, 1.0],
        ..Theme::DARK
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_pause_menu(
    ui: &mut Ui,
    game: &Game,
    width: f32,
    height: f32,
    shadows: &mut bool,
    sensitivity: &mut f32,
    post_fx: &mut PostFxSettings,
    callsign: &mut String,
    font: &mut Option<FontFace>,
    mode: DemoMode,
    scene_hud: Option<&str>,
    online: bool,
) -> MenuAction {
    let theme = game_theme();
    // The pause card itself is a Liquid Glass surface rendered by the backend;
    // the UI layer only draws the controls on top of it (no flat panel fill).
    let (_panel, hs, content, bottom_pad) = game_pause_layout(width, height);
    let max_line_w = (content[2] - theme.padding * 2.0).max(40.0);
    let mut column = ColumnLayout::new(content, &theme);
    ui.label_centered_scaled(
        column.next(42.0 * hs),
        "GAME PAUSED",
        2.2 * hs.clamp(0.8, 1.0),
    );
    ui.progress(
        column.next(22.0 * hs),
        game.score() as f32 / game.total() as f32,
        &format!(
            "MISSION {}/{} - {} SECONDS LEFT",
            game.score(),
            game.total(),
            game.seconds_left()
        ),
    );
    let mode_line = match scene_hud {
        Some(stats) => format!("MODE: {}  |  {}", mode.title(), stats),
        None => format!("MODE: {}", mode.title()),
    };
    let mode_scale = 0.86 * hs.clamp(0.85, 1.0);
    let mode_line = truncate_text_width(ui.canvas(), &mode_line, mode_scale, max_line_w);
    ui.label_scaled(column.next(18.0 * hs), &mode_line, mode_scale);

    let mut action = MenuAction::None;
    if ui
        .button("pause.resume", column.next(40.0 * hs), "RESUME")
        .clicked
    {
        action = MenuAction::Resume;
    }

    ui.slider(
        "pause.sensitivity",
        column.next(34.0 * hs),
        sensitivity,
        0.3,
        2.5,
        "MOUSE SENSITIVITY",
    );
    ui.slider(
        "pause.bloom",
        column.next(34.0 * hs),
        &mut post_fx.bloom_strength,
        0.0,
        1.0,
        "BLOOM STRENGTH",
    );
    ui.checkbox(
        "pause.shadows",
        column.next(30.0 * hs),
        shadows,
        "DIRECTIONAL SHADOWS",
    );
    if !online
        && ui
            .button(
                "pause.switch_mode",
                column.next(34.0 * hs),
                mode.switch_label(),
            )
            .clicked
    {
        action = MenuAction::SwitchMode;
    }
    if mode == DemoMode::Scene && !online {
        let mut io_rect = column.next(34.0 * hs);
        io_rect[2] = (io_rect[2] - theme.gap) * 0.5;
        if ui.button("pause.save", io_rect, "SAVE (F5)").clicked {
            action = MenuAction::QuickSave;
        }
        io_rect[0] += io_rect[2] + theme.gap;
        if ui.button("pause.load", io_rect, "LOAD (F9)").clicked {
            action = MenuAction::QuickLoad;
        }
    }

    let mut row_rect = column.next(38.0 * hs);
    if online {
        if ui.button("pause.quit", row_rect, "QUIT").clicked {
            action = MenuAction::Quit;
        }
    } else {
        row_rect[2] = (row_rect[2] - theme.gap) * 0.5;
        if ui.button("pause.restart", row_rect, "RESTART").clicked {
            action = MenuAction::Restart;
        }
        row_rect[0] += row_rect[2] + theme.gap;
        if ui.button("pause.quit", row_rect, "QUIT").clicked {
            action = MenuAction::Quit;
        }
    }

    ui.label_scaled(column.next(18.0 * hs), "CALLSIGN (IME)", 0.85);
    let callsign_rect = column.next((32.0 * hs).max(24.0));
    if let Some(face) = font.as_mut() {
        let _ = ui.text_input_with_font("pause.callsign", callsign_rect, callsign, 16, face, 20.0);
    } else {
        ui.text_input("pause.callsign", callsign_rect, callsign, 16);
    }

    let mut help_frame = column.remaining();
    help_frame[3] = (help_frame[3] - bottom_pad).max(0.0);
    if help_frame[3] > 72.0 {
        ui.panel(help_frame);
        let pad = 4.0;
        let help_viewport = [
            help_frame[0] + pad,
            help_frame[1] + pad,
            (help_frame[2] - pad * 2.0).max(0.0),
            (help_frame[3] - pad * 2.0).max(0.0),
        ];
        let area = ui.begin_scroll("pause.manual", help_viewport, 310.0);
        let heading = TextStyle {
            color: theme.accent,
            scale: 1.45,
            underline: true,
            ..TextStyle::default()
        };
        let body = TextStyle {
            color: theme.text,
            scale: 1.2,
            ..TextStyle::default()
        };
        let warn = TextStyle {
            color: theme.focus,
            scale: 1.2,
            strikethrough: true,
            ..TextStyle::default()
        };
        let done = TextStyle {
            color: theme.success,
            scale: 1.2,
            background: Some([0.06, 0.18, 0.10, 0.9]),
            ..TextStyle::default()
        };
        let manual = RichText::new()
            .span("FIELD MANUAL\n", heading)
            .span(
                "Collect all glowing crystals before the timer expires. ",
                body,
            )
            .span(
                "Shadows and bloom can be changed here live.\n",
                warn,
            )
            .span("Controls: ", heading)
            .span(
                "WASD moves, mouse looks, Space pauses, R restarts. In scene mode F5 quick-saves, F9 quick-loads, F6 toggles replay recording, F7 verifies the last replay and F10 re-cooks assets. CALLSIGN is kept for this session and accepts IME commit events.\n",
                body,
            )
            .span("Asset pipeline notes: ", heading)
            .span(
                "Assets are cooked from assets/cook.project into a verified manifest with PNG textures, a skinned GLB model and material manifests; the scene uses GUID references with runtime refcounts, and hot reload swaps the cooked library atomically.\n",
                body,
            )
            .span("Post FX: ", heading)
            .span(
                "The scene renders to a floating-point HDR target, bloom is extracted and blurred at quarter resolution, then exposure, vignette, film grain and ACES tone mapping are applied. The HUD is drawn after post FX.\n",
                body,
            )
            .span("Generic scene runtime: ", heading)
            .span(
                "Scene mode runs trit-scene-runtime at 60 Hz with patrol, spin, pickup, pulse and mission systems; pickup despawns crystals through deferred commands, the HUD timer is a runtime timer, checkpoints save the stateful pulse system, and replays verify every fixed-step digest. Spatial audio is pure PCM mixing with no device. Use the switch button to compare the retained World demo. M switches mode while paused.\n",
                body,
            )
            .span("Multiplayer: ", heading)
            .span(
                "Start a host with TRIT_WINDOW_NET=host or join with TRIT_WINDOW_NET=client. Cameras drive predicted player transforms, the authoritative server validates movement, owns crystals, timer and score, and resumes leased sessions after reconnects. Offline save/load/replay keys are disabled while online.\n",
                body,
            )
            .span("Scroll with the mouse wheel while paused. ", done)
            .span(
                "This manual is intentionally taller than its viewport to demonstrate clipping and scrolling.\n",
                body,
            );
        if let Some(face) = font.as_mut() {
            let chinese = RichText::new()
                .span("现场手册\n", heading)
                .span("在倒计时结束前收集所有发光晶体。阴影、泛光和鼠标灵敏度可以在暂停菜单中实时调整。\n", body)
                .span("操作：", heading)
                .span("WASD 移动，鼠标观察，空格暂停，R 重新开始。场景模式下 F5 快速存档、F9 快速读档、F6 录制回放、F7 校验回放、F10 重新 cook 资产。呼号输入框支持输入法组合与提交。\n", done)
                .span("内容管线：", heading)
                .span("资产由 assets/cook.project 烹饪为带校验的清单（PNG 纹理、GLB 骨骼模型、材质清单），场景通过 GUID 引用并维护引用计数，热重载原子切换 cooked 库。\n", body)
                .span("渲染：", heading)
                .span("场景先写入浮点 HDR 目标，再经泛光、曝光、暗角、颗粒和 ACES；中文字形由整形引擎与图集渲染。\n", body)
                .span("通用场景运行时：", heading)
                .span("场景模式以 60Hz 固定步运行 trit-scene-runtime，巡逻、旋转、拾取、脉冲与任务系统协作；拾取通过延迟命令删除晶体，HUD 计时来自运行时计时器，检查点保存有状态系统，回放逐帧校验摘要，空间音频只做纯 PCM 混音。可用切换按钮对比保留的 World demo。暂停时按 M 也可切换。\n", body)
                .span("多人联机：", heading)
                .span("使用 TRIT_WINDOW_NET=host 开房或 TRIT_WINDOW_NET=client 加入。相机驱动带预测的玩家变换，权威服务端校验移动并拥有晶体、计时与比分，断线可在租约内恢复会话。联机时离线存读档与回放按键停用。\n", body)
                .span("暂停时滚轮滚动本手册。", done)
                .span("这段文字故意高于视口，用来验证裁剪和滚动。\n", body);
            let _ = ui.rich_text_with_font(area.rect(0.0, 310.0), &chinese, true, 18.0, face);
        } else {
            ui.rich_text(area.rect(0.0, 310.0), &manual, true);
        }
        ui.end_scroll();
    }
    action
}

fn draw_ui(ui: &mut UiCanvas, game: &Game, mode: DemoMode, scene_hud: Option<&str>, online: bool) {
    let width = ui.width();
    let height = ui.height();
    if game.status() == Status::Paused {
        // Paused: hide gameplay HUD text; dim only outside the glass pause card.
        let panel = game_pause_panel(width, height);
        let [px, py, pw, ph] = panel;
        let dim = [0.0, 0.0, 0.0, 0.42];
        ui.rect([0.0, 0.0, width, py.max(0.0)], dim);
        ui.rect([0.0, py + ph, width, (height - py - ph).max(0.0)], dim);
        ui.rect([0.0, py.max(0.0), px.max(0.0), ph.min(height - py)], dim);
        ui.rect(
            [
                px + pw,
                py.max(0.0),
                (width - px - pw).max(0.0),
                ph.min(height - py),
            ],
            dim,
        );
        return;
    }
    let scale = game_hud_scale(width, height);
    let hud_h = if scene_hud.is_some() {
        76.0 * scale
    } else {
        62.0 * scale
    };
    // The top/bottom HUD backgrounds are real Liquid Glass panels rendered by
    // the backend; the HUD only adds text, glow and progress accents on top.
    let _ = hud_h;

    let score = format!("CRYSTALS {}/{}", game.score(), game.total());
    let time = format!("TIME {}", game.seconds_left());
    let top_font = 2.0 * scale;
    let score_width = ui.text_size(&score, top_font)[0];
    let time_width = ui.text_size(&time, top_font)[0];
    let fit = if score_width + time_width + 72.0 > width {
        ((width - 72.0) / (score_width + time_width).max(1.0)).clamp(0.5, 1.0)
    } else {
        1.0
    };
    ui.text(24.0, 20.0, top_font * fit, CYAN, &score);
    let bar_w = (220.0 * scale).min((width * 0.42).max(80.0));
    let time_fraction = (game.remaining_ns() as f32 / GAME_NS as f32).clamp(0.0, 1.0);
    ui.rect(
        [24.0, 46.0 * scale, bar_w, 6.0 * scale],
        [0.1, 0.14, 0.2, 0.9],
    );
    let bar_color = if game.seconds_left() <= 10 {
        AMBER
    } else {
        CYAN
    };
    ui.rect(
        [24.0, 44.5 * scale, bar_w * time_fraction, 9.0 * scale],
        [bar_color[0], bar_color[1], bar_color[2], 0.16],
    );
    ui.rect(
        [24.0, 46.0 * scale, bar_w * time_fraction, 6.0 * scale],
        bar_color,
    );
    let fitted_time_width = ui.text_size(&time, top_font * fit)[0];
    ui.text(
        width - fitted_time_width - 24.0,
        20.0,
        top_font * fit,
        if game.seconds_left() <= 10 {
            AMBER
        } else {
            WHITE
        },
        &time,
    );
    if let Some(stats) = scene_hud {
        let line = format!("{}  {}", mode.title(), stats);
        let line_scale = fit_text_scale(ui, &line, 0.95 * scale, (width - 48.0).max(80.0));
        ui.text(24.0, 58.0 * scale, line_scale, DIM, &line);
    }

    ui.crosshair(width * 0.5, height * 0.5, 10.0 * scale, 3.0 * scale, CYAN);

    if game.status() != Status::Paused {
        let hints = if online {
            "WASD MOVE  MOUSE LOOK  SPACE PAUSE  ESC QUIT  ONLINE MATCH"
        } else if mode == DemoMode::Scene {
            "WASD MOVE  MOUSE LOOK  SPACE PAUSE  R RESTART  F5/F9 SAVE/LOAD  F6/F7 REPLAY  F10 RECOOK"
        } else {
            "WASD MOVE   MOUSE LOOK   SPACE PAUSE   R RESTART   ESC QUIT"
        };
        let mut hint_scale = if mode == DemoMode::Scene || online {
            0.85 * scale
        } else {
            scale
        };
        let available_hint_width = (width - 24.0).max(1.0);
        let raw_hint_width = ui.text_size(hints, hint_scale)[0];
        if raw_hint_width > available_hint_width {
            hint_scale *= available_hint_width / raw_hint_width;
        }
        let hint_width = ui.text_size(hints, hint_scale)[0];
        ui.text(
            (width - hint_width) * 0.5,
            height - 20.0 - 8.0 * hint_scale,
            hint_scale,
            DIM,
            hints,
        );
    }

    if game.status() == Status::Playing && game.elapsed_ns() < 3_500_000_000 {
        let title = "COLLECT ALL 8 CRYSTALS";
        let sub = "FOLLOW THE GLOW - 60 SECONDS";
        let title_scale = fit_text_scale(ui, title, 2.5 * scale, width * 0.86);
        let sub_scale = fit_text_scale(ui, sub, 1.2 * scale, width * 0.86);
        ui.text_centered(width * 0.5, height * 0.25, title_scale, WHITE, title);
        ui.text_centered(
            width * 0.5,
            height * 0.25 + 8.0 * 3.0 * scale,
            sub_scale,
            DIM,
            sub,
        );
    }

    let panel_message = match game.status() {
        Status::Playing | Status::Paused => None,
        Status::Won => Some(("MISSION COMPLETE", "PRESS R TO PLAY AGAIN", GREEN)),
        Status::Lost => Some(("OUT OF TIME", "PRESS R TO RETRY", RED)),
    };
    if let Some((title, action, color)) = panel_message {
        ui.rect([0.0, 0.0, width, height], [0.0, 0.0, 0.0, 0.52]);
        let panel_width = (width * 0.62).min(700.0);
        let panel_height = 190.0 * scale;
        let x = (width - panel_width) * 0.5;
        let y = (height - panel_height) * 0.5;
        ui.rect([x, y, panel_width, panel_height], PANEL);
        ui.outline([x, y, panel_width, panel_height], color);
        let title_scale = fit_text_scale(ui, title, 2.6 * scale, panel_width - 32.0);
        let action_scale = fit_text_scale(ui, action, 1.2 * scale, panel_width - 32.0);
        ui.text_centered(width * 0.5, y + 38.0 * scale, title_scale, color, title);
        if game.status() == Status::Won || game.status() == Status::Lost {
            let stats = format!(
                "CRYSTALS {}/{}   TIME LEFT {}",
                game.score(),
                game.total(),
                game.seconds_left()
            );
            let stats_scale = fit_text_scale(ui, &stats, 1.4 * scale, panel_width - 32.0);
            ui.text_centered(width * 0.5, y + 92.0 * scale, stats_scale, WHITE, &stats);
            ui.text_centered(width * 0.5, y + 132.0 * scale, action_scale, DIM, action);
        } else {
            ui.text_centered(width * 0.5, y + 112.0 * scale, action_scale, DIM, action);
        }
    }
}

struct App {
    instance: Option<wgpu::Instance>,
    window: Option<Arc<Window>>,
    backend: Option<SceneWgpuBackend>,
    runtime: Option<Runtime>,
    mode: DemoMode,
    slice: Option<SliceSession>,
    cooked_assets: Option<CookedAssetRuntime>,
    audio: Option<SliceAudio>,
    device_audio: Option<DeviceAudio>,
    net_mode: NetMode,
    net_server: Option<BoundSliceServer>,
    net_client: Option<NetClient>,
    net_tracker: SnapshotTracker,
    net_view: NetClientSnapshot,
    net_session: Option<SessionState>,
    net_audio_loops_ready: bool,
    net_last_status: Option<(NetClientStatus, String)>,
    net_last_error_logged: Option<String>,
    slice_status: String,
    audio_last_error: Option<String>,
    save_root: PathBuf,
    game: Game,
    frame_target: u64,
    frames: u64,
    submitted: u64,
    failures: u64,
    started: Instant,
    last_frame: Instant,
    last_output: Option<FrameOutput>,
    last_cursor: Option<[f64; 2]>,
    pending_dx: f32,
    pending_dy: f32,
    pointer_events: u64,
    held: BTreeSet<u32>,
    pending_events: Vec<InputEvent>,
    resized_to_test_size: bool,
    resize_seen: bool,
    pause_on_focus: bool,
    paused_by_focus: bool,
    ui: Ui,
    cursor_pos: [f32; 2],
    mouse_down: bool,
    mouse_pressed: bool,
    mouse_released: bool,
    wheel: f32,
    ui_keys: Vec<UiKey>,
    focus_lost_frame: bool,
    ctrl_down: bool,
    shift_down: bool,
    clipboard: String,
    shadows: bool,
    mouse_sensitivity: f32,
    post_fx: PostFxSettings,
    callsign: String,
    ime_preedit: String,
    ime_commits: Vec<String>,
    ime_enabled: bool,
    font: Option<FontFace>,
    logger: FileLogger,
    autosave: AutoSave,
    last_autosave: Option<Instant>,
    crash_marker: Option<CrashMarker>,
    pending_recovery: Option<AutoSaveData>,
    asset_watcher: Option<lssmj_assets::AssetHotReload>,
    asset_last_error: Option<String>,
}

impl App {
    fn new(
        logger: FileLogger,
        autosave: AutoSave,
        crash_marker: Option<CrashMarker>,
        pending_recovery: Option<AutoSaveData>,
    ) -> Self {
        let now = Instant::now();
        let callsign = pending_recovery
            .as_ref()
            .map(|saved| sanitize_callsign(&saved.callsign))
            .unwrap_or_else(|| "PILOT".to_owned());
        let save_root = autosave
            .path()
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."))
            .join("saves");
        let net_mode = NetMode::from_env();
        let mode = if net_mode.is_enabled() {
            DemoMode::Scene
        } else {
            DemoMode::from_env()
        };
        let device_audio = match DeviceAudio::open() {
            Ok(device) => {
                let info = device.info();
                logger.info(
                    "audio",
                    &format!(
                        "audio output device opened: {} Hz {} ch {:?} {}-bit buffer={} frames",
                        info.sample_rate,
                        info.channels,
                        info.format,
                        info.bits_per_sample,
                        info.buffer_frames
                    ),
                );
                Some(device)
            }
            Err(error) => {
                logger.warn(
                    "audio",
                    &format!("audio output device unavailable: {error}"),
                );
                None
            }
        };
        Self {
            instance: None,
            window: None,
            backend: None,
            runtime: None,
            mode,
            slice: None,
            cooked_assets: None,
            audio: None,
            device_audio,
            net_mode,
            net_server: None,
            net_client: None,
            net_tracker: SnapshotTracker::new(),
            net_view: NetClientSnapshot::default(),
            net_session: None,
            net_audio_loops_ready: false,
            net_last_status: None,
            net_last_error_logged: None,
            slice_status: String::new(),
            audio_last_error: None,
            save_root,
            game: Game::new(TOTAL_CRYSTALS, GAME_NS),
            frame_target: env_frames(),
            frames: 0,
            submitted: 0,
            failures: 0,
            started: now,
            last_frame: now,
            last_output: None,
            last_cursor: None,
            pending_dx: 0.0,
            pending_dy: 0.0,
            pointer_events: 0,
            held: BTreeSet::new(),
            pending_events: Vec::new(),
            resized_to_test_size: std::env::var("TRIT_WINDOW_SIZE").is_ok(),
            resize_seen: false,
            pause_on_focus: std::env::var("TRIT_WINDOW_IGNORE_FOCUS").as_deref() != Ok("1"),
            paused_by_focus: false,
            ui: Ui::new(800, 600, Theme::DARK),
            cursor_pos: [0.0, 0.0],
            mouse_down: false,
            mouse_pressed: false,
            mouse_released: false,
            wheel: 0.0,
            ui_keys: Vec::new(),
            focus_lost_frame: false,
            ctrl_down: false,
            shift_down: false,
            clipboard: String::new(),
            shadows: true,
            mouse_sensitivity: 1.0,
            post_fx: PostFxSettings::default(),
            callsign,
            ime_preedit: String::new(),
            ime_commits: Vec::new(),
            ime_enabled: false,
            font: load_font(),
            logger,
            autosave,
            last_autosave: None,
            crash_marker,
            pending_recovery,
            asset_watcher: None,
            asset_last_error: None,
        }
    }

    fn log_warn(&self, target: &str, line: &str) {
        eprintln!("{line}");
        self.logger.warn(target, line);
    }

    fn log_error(&self, target: &str, line: &str) {
        eprintln!("{line}");
        self.logger.error(target, line);
    }

    fn reload_slice_from_file(&mut self) -> Result<(), String> {
        let path = slice_scene_path();
        let document = load_slice_scene(&path)
            .map_err(|error| format!("load slice scene {}: {error}", path.display()))?;
        let mut session = SliceSession::new(document.scene().clone()).map_err(|e| e.to_string())?;
        if let Some(cooked) = self.cooked_assets.as_mut() {
            let issues = session.sync_asset_refs(cooked).map_err(|e| e.to_string())?;
            if !issues.is_empty() {
                let lines: Vec<String> = issues.iter().map(ToString::to_string).collect();
                return Err(format!(
                    "unresolved slice asset references: {}",
                    lines.join("; ")
                ));
            }
        }
        self.slice = Some(session);
        if self.audio.is_none() {
            self.audio = Some(SliceAudio::new().map_err(|e| e.to_string())?);
        }
        if let (Some(audio), Some(slice)) = (self.audio.as_mut(), self.slice.as_ref())
            && let Err(error) = audio.reset_loops(slice.scene())
        {
            return Err(format!("reset audio loops: {error}"));
        }
        if let Some(device) = self.device_audio.as_ref() {
            device.set_loop(true);
        }
        Ok(())
    }

    fn ensure_cooked_assets(&mut self) -> Result<(), String> {
        if self.cooked_assets.is_none() {
            let mut cooked = assets::load_cooked_runtime().map_err(|e| e.to_string())?;
            if let Some(backend) = self.backend.as_mut() {
                cooked
                    .apply_to_backend(backend)
                    .map_err(|e| format!("apply cooked assets: {e}"))?;
            }
            self.cooked_assets = Some(cooked);
        } else if let (Some(cooked), Some(backend)) =
            (self.cooked_assets.as_mut(), self.backend.as_mut())
        {
            cooked
                .apply_to_backend(backend)
                .map_err(|e| format!("apply cooked assets: {e}"))?;
        }
        Ok(())
    }

    fn ensure_world_assets(&mut self) -> Result<(), String> {
        if self.asset_watcher.is_none() {
            self.asset_watcher = Some(assets::load_watcher().map_err(|e| e.to_string())?);
        }
        if let (Some(watcher), Some(backend)) = (self.asset_watcher.as_ref(), self.backend.as_mut())
        {
            backend
                .apply_assets(watcher.library())
                .map_err(|e| format!("apply legacy assets: {e}"))?;
        }
        Ok(())
    }

    fn start_network(&mut self) -> Result<(), String> {
        if !self.net_mode.is_enabled() {
            return Ok(());
        }
        let secret = match std::env::var(net::NET_PSK_ENV) {
            Ok(value) if !value.trim().is_empty() => {
                net::parse_psk_hex(&value).map_err(|error| error.to_string())?
            }
            _ => net::dev_psk_secret(),
        };
        let (default_cert, default_key) =
            net::load_dev_pems().map_err(|error| error.to_string())?;
        let cert_pem = match std::env::var(net::NET_CERT_ENV) {
            Ok(path) if !path.trim().is_empty() => std::fs::read_to_string(path.trim())
                .map_err(|error| format!("read {}: {error}", path.trim()))?,
            _ => default_cert,
        };
        let key_pem = match std::env::var(net::NET_KEY_ENV) {
            Ok(path) if !path.trim().is_empty() => std::fs::read_to_string(path.trim())
                .map_err(|error| format!("read {}: {error}", path.trim()))?,
            _ => default_key,
        };
        let user = std::env::var(net::NET_USER_ENV)
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "pilot".to_owned());
        let display_name = std::env::var(net::NET_NAME_ENV)
            .ok()
            .map(|value| net::sanitize_player_name(&value))
            .unwrap_or_else(|| net::sanitize_player_name(&self.callsign));
        let udp_enabled = match std::env::var(net::NET_UDP_ENV)
            .ok()
            .map(|value| value.trim().to_ascii_lowercase())
        {
            Some(value) if matches!(value.as_str(), "0" | "false" | "off" | "no") => false,
            Some(value) if matches!(value.as_str(), "1" | "true" | "on" | "yes") => true,
            _ => self.net_mode == NetMode::Host,
        };
        let addr: std::net::SocketAddr = match self.net_mode {
            NetMode::Host => {
                let bind = std::env::var(net::NET_BIND_ENV)
                    .ok()
                    .map(|value| value.trim().to_owned())
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| net::DEFAULT_NET_BIND.to_owned());
                let udp_bind = if udp_enabled {
                    let ip = bind
                        .parse::<std::net::SocketAddr>()
                        .map(|address| address.ip())
                        .unwrap_or(std::net::Ipv4Addr::LOCALHOST.into());
                    let ip = if ip.is_unspecified() {
                        std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)
                    } else {
                        ip
                    };
                    Some(std::net::SocketAddr::new(ip, 0).to_string())
                } else {
                    None
                };
                let mut psk: Vec<(String, [u8; 32])> = Vec::new();
                let users = std::env::var(net::NET_USERS_ENV)
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| net::DEFAULT_NET_USERS.to_owned());
                for entry in users.split(',') {
                    let name = entry.trim();
                    if !name.is_empty() && !psk.iter().any(|(existing, _)| existing == name) {
                        psk.push((name.to_owned(), secret));
                    }
                }
                if !psk.iter().any(|(existing, _)| existing == &user) {
                    psk.push((user.clone(), secret));
                }
                let options = SliceServerOptions {
                    bind,
                    udp_bind,
                    cert_pem: cert_pem.clone(),
                    key_pem,
                    psk,
                    passwords: Vec::new(),
                    lease_ticks: 300,
                    tick_interval_ns: SLICE_FIXED_STEP_NS,
                    max_clients: net::NET_MAX_PLAYERS,
                };
                let server = net::bind_slice_server(&options).map_err(|error| error.to_string())?;
                let addr = server.addr;
                let line = format!(
                    "net host listening tls={} udp={}",
                    addr,
                    server
                        .udp_addr
                        .map_or_else(|| "none".to_owned(), |udp| udp.to_string())
                );
                println!("{line}");
                self.logger.info("net", &line);
                self.net_server = Some(server);
                addr
            }
            NetMode::Client => {
                let raw = std::env::var(net::NET_ADDR_ENV)
                    .ok()
                    .filter(|value| !value.trim().is_empty())
                    .unwrap_or_else(|| net::DEFAULT_NET_ADDR.to_owned());
                raw.trim()
                    .parse::<std::net::SocketAddr>()
                    .map_err(|error| format!("invalid {}={raw:?}: {error}", net::NET_ADDR_ENV))?
            }
            NetMode::Off => return Ok(()),
        };
        let config = net::NetClientConfig::new(
            addr,
            user.clone(),
            display_name.clone(),
            secret,
            cert_pem,
            udp_enabled,
        );
        let client = NetClient::connect(config).map_err(|error| error.to_string())?;
        let line = format!(
            "net client connecting role={} addr={addr} user={user} name={display_name} udp={udp_enabled}",
            self.net_mode.label()
        );
        println!("{line}");
        self.logger.info("net", &line);
        self.net_client = Some(client);
        self.net_tracker = SnapshotTracker::new();
        self.net_view = NetClientSnapshot::default();
        self.net_session = None;
        self.net_audio_loops_ready = false;
        self.net_last_status = None;
        self.net_last_error_logged = None;
        Ok(())
    }

    fn update_network_desired_pose(&self, camera_mm: [i64; 3], yaw_deg: f32) {
        if let Some(client) = self.net_client.as_ref() {
            client.set_desired_pose(
                camera_mm,
                net::yaw_rotation_q30(yaw_deg),
                (f64::from(yaw_deg) * 1000.0).round() as i64,
            );
        }
    }

    fn poll_network_snapshot(
        &mut self,
        playing: bool,
        camera_mm: [i64; 3],
        yaw_deg: f32,
        frame_dt_ns: u64,
    ) {
        let Some(view) = self.net_client.as_ref().map(NetClient::snapshot) else {
            return;
        };
        let status_key = (view.status, view.detail.clone());
        if self.net_last_status.as_ref() != Some(&status_key) {
            let line = format!(
                "net client status={} client={:?} tick={} detail={}",
                view.status.label(),
                view.client_id,
                view.tick,
                view.detail
            );
            println!("{line}");
            if matches!(
                view.status,
                NetClientStatus::Failed | NetClientStatus::Disconnected
            ) {
                self.logger.warn("net", &line);
            } else {
                self.logger.info("net", &line);
            }
            self.net_last_status = Some(status_key);
        }
        if view.status == NetClientStatus::Failed
            && let Some(error) = &view.last_error
            && self.net_last_error_logged.as_deref() != Some(error.as_str())
        {
            self.logger.warn("net", &format!("net error: {error}"));
            self.net_last_error_logged = Some(error.clone());
        }
        let events = self
            .net_tracker
            .update(&view.replicated, view.session_state.as_ref());
        let mut audio_error: Option<String> = None;
        if let Some(audio) = self.audio.as_mut() {
            if events.loops_changed {
                match audio.reset_loop_entries(&events.loop_entries) {
                    Ok(()) => self.net_audio_loops_ready = true,
                    Err(error) => audio_error = Some(format!("audio loops: {error}")),
                }
            }
            for position in &events.collected_positions {
                if let Err(error) = audio.trigger_collect(*position) {
                    audio_error = Some(format!("audio collect: {error}"));
                }
            }
            if events.won_fired
                && let Err(error) = audio.trigger_win()
            {
                audio_error = Some(format!("audio win: {error}"));
            }
            if events.lost_fired
                && let Err(error) = audio.trigger_lose()
            {
                audio_error = Some(format!("audio lose: {error}"));
            }
            for _ in 0..events.pulses_fired.min(8) {
                if let Err(error) = audio.trigger_pulse() {
                    audio_error = Some(format!("audio pulse: {error}"));
                    break;
                }
            }
            if playing
                && self.net_audio_loops_ready
                && let Err(error) = audio.advance_loop_positions(
                    self.net_tracker.loop_positions(),
                    camera_mm,
                    yaw_deg,
                    frame_dt_ns,
                )
            {
                audio_error = Some(format!("audio advance: {error}"));
            }
        }
        if let Some(device) = self.device_audio.as_ref() {
            if events.loops_changed {
                device.set_loop(true);
            }
            for _ in &events.collected_positions {
                device.trigger_collect();
            }
            if events.won_fired {
                device.trigger_win();
            }
            if events.lost_fired {
                device.trigger_lose();
            }
            for _ in 0..events.pulses_fired.min(8) {
                device.trigger_pulse();
            }
        }
        if let Some(error) = audio_error
            && self.audio_last_error.as_deref() != Some(error.as_str())
        {
            self.logger.warn("audio", &error);
            self.audio_last_error = Some(error);
        }
        if let Some(state) = view.session_state.as_ref()
            && self.game.status() != Status::Paused
        {
            self.game = game_from_session_state(state);
        }
        self.net_session = view.session_state;
        self.net_view = view;
    }

    fn restart(&mut self) {
        self.slice_status.clear();
        self.audio_last_error = None;
        self.asset_last_error = None;
        self.net_tracker = SnapshotTracker::new();
        self.net_audio_loops_ready = false;
        let runtime = match self.mode {
            DemoMode::Scene => {
                if let Err(error) = self.ensure_cooked_assets() {
                    self.log_error("assets", &format!("restart assets failed: {error}"));
                    return;
                }
                if let (Some(old), Some(cooked)) =
                    (self.slice.as_mut(), self.cooked_assets.as_mut())
                {
                    old.release_asset_refs(cooked);
                }
                if let Err(error) = self.reload_slice_from_file() {
                    self.log_error("scene", &format!("reload slice scene failed: {error}"));
                    return;
                }
                build_frame_runtime()
            }
            DemoMode::World => {
                if let Err(error) = self.ensure_world_assets() {
                    self.log_error("assets", &format!("restart legacy assets failed: {error}"));
                    return;
                }
                let runtime = build_runtime();
                let validation = runtime
                    .active_scene()
                    .and_then(|scene_id| runtime.scene(scene_id))
                    .map_or(Ok(()), |world| {
                        assets::validate_world(
                            world,
                            self.asset_watcher
                                .as_ref()
                                .expect("legacy watcher ensured")
                                .library(),
                        )
                    });
                if let Err(error) = validation {
                    self.log_error("assets", &format!("asset validation failed: {error}"));
                    return;
                }
                if let (Some(old), Some(cooked)) =
                    (self.slice.as_mut(), self.cooked_assets.as_mut())
                {
                    old.release_asset_refs(cooked);
                }
                self.slice = None;
                self.audio = None;
                if let Some(device) = self.device_audio.as_ref() {
                    device.set_loop(false);
                }
                runtime
            }
        };
        let total = self
            .slice
            .as_ref()
            .map_or(TOTAL_CRYSTALS, SliceSession::total_collectibles);
        self.runtime = Some(runtime);
        self.game = Game::new(total, GAME_NS);
        self.frames = 0;
        self.submitted = 0;
        self.failures = 0;
        self.last_output = None;
        self.held.clear();
        self.pending_events.clear();
        self.pending_dx = 0.0;
        self.pending_dy = 0.0;
        self.last_frame = Instant::now();
        self.started = self.last_frame;
        self.resized_to_test_size = false;
        self.resize_seen = false;
        self.last_autosave = None;
        println!("demo restarted mode={}", self.mode.label());
        self.logger.info(
            "game",
            &format!("demo restarted mode={}", self.mode.label()),
        );
    }

    /// Switches between the generic scene and World demos and restarts.
    fn switch_mode(&mut self) {
        if self.net_mode.is_enabled() {
            self.logger
                .info("game", "mode switch ignored in multiplayer mode");
            self.slice_status = "OFFLINE ONLY".to_owned();
            return;
        }
        self.mode = self.mode.other();
        self.logger
            .info("game", &format!("mode switched to {}", self.mode.label()));
        println!("mode -> {} ({})", self.mode.label(), self.mode.title());
        self.restart();
    }

    fn quick_save(&mut self) {
        if self.net_client.is_some() {
            self.logger
                .info("save", "quick save ignored in multiplayer mode");
            self.slice_status = "OFFLINE ONLY".to_owned();
            return;
        }
        let Some(slice) = self.slice.as_ref() else {
            return;
        };
        let label = format!(
            "quick mode={} tick={}",
            self.mode.label(),
            slice.tick_count()
        );
        match slice.save_to_library(&self.save_root, SLICE_QUICK_SLOT, &label) {
            Ok(receipt) => {
                self.slice_status = format!("SAVED #{}", receipt.generation);
                let line = format!(
                    "quick save: slot={} generation={} bytes={} tick={} score={}/{}",
                    receipt.slot,
                    receipt.generation,
                    receipt.bytes,
                    slice.tick_count(),
                    slice.collected(),
                    slice.total_collectibles()
                );
                println!("{line}");
                self.logger.info("save", &line);
            }
            Err(error) => {
                self.slice_status = "SAVE FAILED".to_owned();
                self.log_warn("save", &format!("quick save failed: {error}"));
            }
        }
    }

    fn quick_load(&mut self) {
        if self.net_client.is_some() {
            self.logger
                .info("save", "quick load ignored in multiplayer mode");
            self.slice_status = "OFFLINE ONLY".to_owned();
            return;
        }
        let Some(slice) = self.slice.as_mut() else {
            return;
        };
        match slice.load_from_library(&self.save_root, SLICE_QUICK_SLOT) {
            Ok(receipt) => {
                self.game = game_from_slice(slice);
                let line = format!(
                    "quick load: slot={} generation={} tick={} score={}/{} state={:?}",
                    receipt.meta.label,
                    receipt.generation,
                    slice.tick_count(),
                    slice.collected(),
                    slice.total_collectibles(),
                    self.game.status()
                );
                if let Some(cooked) = self.cooked_assets.as_mut()
                    && let Err(error) = slice.sync_asset_refs(cooked)
                {
                    warn_logger(
                        &self.logger,
                        "assets",
                        &format!("asset ref sync after load failed: {error}"),
                    );
                }
                let issues: Vec<String> = slice
                    .asset_issues()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                if !issues.is_empty() {
                    warn_logger(
                        &self.logger,
                        "assets",
                        &format!("unresolved asset refs after load: {}", issues.join("; ")),
                    );
                }
                if let Some(audio) = self.audio.as_mut()
                    && let Err(error) = audio.reset_loops(slice.scene())
                {
                    warn_logger(
                        &self.logger,
                        "audio",
                        &format!("audio loop reset after load failed: {error}"),
                    );
                }
                self.slice_status = format!("LOADED #{}", receipt.generation);
                self.last_autosave = Some(Instant::now());
                println!("{line}");
                self.logger.info("save", &line);
            }
            Err(error) => {
                self.slice_status = "LOAD FAILED".to_owned();
                self.log_warn("save", &format!("quick load failed: {error}"));
            }
        }
    }

    fn toggle_replay_recording(&mut self) {
        if self.net_client.is_some() {
            self.logger
                .info("replay", "replay recording ignored in multiplayer mode");
            self.slice_status = "OFFLINE ONLY".to_owned();
            return;
        }
        let Some(slice) = self.slice.as_mut() else {
            return;
        };
        if slice.is_recording() {
            if let Some(recorded) = slice.stop_recording() {
                let frames = recorded.frame_count();
                let bytes = recorded.to_bytes().map(|bytes| bytes.len()).unwrap_or(0);
                self.slice_status = format!("REPLAY {frames}f");
                let line =
                    format!("replay recording stopped: frames={frames} encoded_bytes={bytes}");
                println!("{line}");
                self.logger.info("replay", &line);
            }
        } else {
            match slice.start_recording() {
                Ok(()) => {
                    let tick = slice.tick_count();
                    self.slice_status = "REC".to_owned();
                    let line = format!("replay recording started: tick={tick}");
                    println!("{line}");
                    self.logger.info("replay", &line);
                }
                Err(error) => {
                    self.slice_status = "REC FAILED".to_owned();
                    self.log_warn(
                        "replay",
                        &format!("replay recording failed to start: {error}"),
                    );
                }
            }
        }
    }

    fn verify_replay(&mut self) {
        if self.net_client.is_some() {
            self.logger
                .info("replay", "replay verify ignored in multiplayer mode");
            self.slice_status = "OFFLINE ONLY".to_owned();
            return;
        }
        let Some(slice) = self.slice.as_mut() else {
            return;
        };
        match slice.verify_last_replay() {
            Ok(verification) => {
                self.slice_status = if verification.clean {
                    format!("REPLAY OK {}f", verification.frames)
                } else {
                    "REPLAY DIVERGED".to_owned()
                };
                let line = format!(
                    "replay verify: frames={} clean={} divergence={:?} digest={}",
                    verification.frames,
                    verification.clean,
                    verification.divergence_frame,
                    verification.final_digest
                );
                println!("{line}");
                if verification.clean {
                    self.logger.info("replay", &line);
                } else {
                    self.logger.warn("replay", &line);
                }
            }
            Err(error) => {
                self.slice_status = "REPLAY N/A".to_owned();
                self.log_warn("replay", &format!("replay verify failed: {error}"));
            }
        }
    }

    fn recook_assets(&mut self) {
        match assets::cook_demo_assets() {
            Ok(report) => {
                let line = format!(
                    "cooked assets: entries={} cooked={} reused={} artifacts_written={} manifest={}",
                    report.manifest.len(),
                    report.cooked.len(),
                    report.reused.len(),
                    report.artifacts_written,
                    assets::cooked_manifest_path().display()
                );
                println!("{line}");
                self.logger.info("assets", &line);
                self.apply_cooked_hot_reload(true);
            }
            Err(error) => {
                self.slice_status = "COOK FAILED".to_owned();
                self.log_warn("assets", &format!("asset cook failed: {error}"));
            }
        }
    }

    fn apply_cooked_hot_reload(&mut self, force: bool) {
        let outcome = {
            let (Some(cooked), Some(backend)) =
                (self.cooked_assets.as_mut(), self.backend.as_mut())
            else {
                return;
            };
            if force {
                cooked
                    .reload_now_and_apply(|library| backend.apply_assets(library))
                    .map(Some)
            } else {
                cooked.poll_and_apply_to_backend(backend)
            }
        };
        match outcome {
            Ok(Some(report)) => {
                let line = format!(
                    "cooked hot reload applied: generation={} textures={} models={} materials={} changes={} missing_refs={}",
                    report.generation,
                    report.textures,
                    report.models,
                    report.materials,
                    report.changes.len(),
                    report.missing_refs.len()
                );
                self.logger.info("assets", &line);
                self.slice_status = format!("ASSETS #{}", report.generation);
                self.asset_last_error = None;
                if let (Some(cooked), Some(slice)) =
                    (self.cooked_assets.as_mut(), self.slice.as_mut())
                {
                    match slice.sync_asset_refs(cooked) {
                        Ok(issues) => {
                            let issue_lines: Vec<String> =
                                issues.iter().map(ToString::to_string).collect();
                            if !issue_lines.is_empty() {
                                let warning = format!(
                                    "scene asset references unresolved after hot reload: {}",
                                    issue_lines.join("; ")
                                );
                                self.log_warn("assets", &warning);
                                self.asset_last_error = Some(warning);
                            }
                        }
                        Err(error) => {
                            let warning =
                                format!("scene asset ref sync failed after hot reload: {error}");
                            self.log_warn("assets", &warning);
                            self.asset_last_error = Some(warning);
                        }
                    }
                }
            }
            Ok(None) => {
                self.asset_last_error = None;
            }
            Err(error) => {
                let line = format!("cooked hot reload failed, previous assets kept: {error}");
                if self.asset_last_error.as_deref() != Some(line.as_str()) {
                    self.logger.warn("assets", &line);
                    self.asset_last_error = Some(line);
                }
            }
        }
    }

    /// Hot-reloads assets every 30 frames: the cooked manifest for scene mode
    /// (validated before backend commit via `CookedAssetRuntime`) or the legacy
    /// JSON watcher for World mode. Failures keep the previous library and are
    /// logged once per distinct error.
    fn poll_asset_hot_reload(&mut self) {
        if self.frames == 0 || !self.frames.is_multiple_of(30) {
            return;
        }
        if self.mode == DemoMode::Scene {
            self.apply_cooked_hot_reload(false);
            return;
        }
        let Some(watcher) = self.asset_watcher.as_mut() else {
            return;
        };
        match watcher.poll() {
            Ok(Some(candidate)) => {
                let fingerprint = candidate.fingerprint();
                let applied = match self.backend.as_mut() {
                    Some(backend) => backend
                        .apply_assets(candidate.library())
                        .map_err(|error| error.to_string()),
                    None => Err("scene backend not ready".to_owned()),
                };
                match applied {
                    Ok(()) => {
                        watcher.commit(candidate);
                        self.asset_last_error = None;
                        self.logger.info(
                            "assets",
                            &format!("hot reload applied: fingerprint={fingerprint}"),
                        );
                    }
                    Err(error) => {
                        let line = format!("hot reload candidate rejected: {error}");
                        if self.asset_last_error.as_deref() != Some(line.as_str()) {
                            self.logger.warn("assets", &line);
                            self.asset_last_error = Some(line);
                        }
                    }
                }
            }
            Ok(None) => {
                self.asset_last_error = None;
            }
            Err(error) => {
                let line = format!("hot reload failed, previous library kept: {error}");
                if self.asset_last_error.as_deref() != Some(line.as_str()) {
                    self.logger.warn("assets", &line);
                    self.asset_last_error = Some(line);
                }
            }
        }
    }

    /// Applies the pending crash-recovery snapshot once the runtime exists.
    ///
    /// The restored state is always playable: `Playing`, at least 1 ns left on
    /// the clock, and a score below the crystal total. In scene mode the
    /// runtime checkpoint slot `autosave` is preferred; if it is unavailable
    /// the legacy text autosave is applied directly to the slice runtime.
    fn apply_recovery(&mut self) {
        if self.net_mode.is_enabled() {
            self.pending_recovery = None;
            self.logger.info(
                "recovery",
                "offline crash recovery skipped in multiplayer mode",
            );
            return;
        }
        let Some(saved) = self.pending_recovery.take() else {
            return;
        };
        let Some(game) = restored_game(&saved) else {
            println!("crash recovery skipped: autosave has no time left");
            self.logger.warn(
                "recovery",
                "crash recovery skipped: autosave is not playable; starting a fresh run",
            );
            return;
        };
        let score = game.score();
        let fallback_remaining = game.remaining_ns();
        self.game = game;
        let callsign = sanitize_callsign(&saved.callsign);
        self.callsign = callsign.clone();
        match self.mode {
            DemoMode::World => {
                if let Some(runtime) = self.runtime.as_mut() {
                    restore_world_progress(runtime, score);
                }
            }
            DemoMode::Scene => {
                let mut restored_runtime = false;
                if let Some(slice) = self.slice.as_mut() {
                    match slice.load_from_library(&self.save_root, SLICE_AUTOSAVE_SLOT) {
                        Ok(receipt) => {
                            let candidate = game_from_slice(slice);
                            if candidate.status() == Status::Playing && candidate.remaining_ns() > 0
                            {
                                self.game = candidate;
                                restored_runtime = true;
                                if let Some(cooked) = self.cooked_assets.as_mut()
                                    && let Err(error) = slice.sync_asset_refs(cooked)
                                {
                                    warn_logger(
                                        &self.logger,
                                        "recovery",
                                        &format!("asset ref sync after recovery failed: {error}"),
                                    );
                                }
                                let issues: Vec<String> = slice
                                    .asset_issues()
                                    .iter()
                                    .map(ToString::to_string)
                                    .collect();
                                if !issues.is_empty() {
                                    warn_logger(
                                        &self.logger,
                                        "recovery",
                                        &format!(
                                            "unresolved asset refs after recovery: {}",
                                            issues.join("; ")
                                        ),
                                    );
                                }
                                if let Some(audio) = self.audio.as_mut()
                                    && let Err(error) = audio.reset_loops(slice.scene())
                                {
                                    warn_logger(
                                        &self.logger,
                                        "recovery",
                                        &format!("audio loop reset after recovery failed: {error}"),
                                    );
                                }
                                let line = format!(
                                    "runtime autosave restored: slot={SLICE_AUTOSAVE_SLOT} generation={} label={} tick={} score={}/{} remaining_s={}",
                                    receipt.generation,
                                    receipt.meta.label,
                                    slice.tick_count(),
                                    slice.collected(),
                                    slice.total_collectibles(),
                                    slice.remaining_ns().div_ceil(1_000_000_000)
                                );
                                println!("{line}");
                                self.logger.info("recovery", &line);
                            } else {
                                self.logger.info(
                                    "recovery",
                                    "runtime autosave is not playable; falling back to text autosave",
                                );
                            }
                        }
                        Err(error) => {
                            self.logger.info(
                                "recovery",
                                &format!(
                                    "runtime autosave unavailable ({error}); using text autosave fallback"
                                ),
                            );
                        }
                    }
                }
                if !restored_runtime && let Some(slice) = self.slice.as_mut() {
                    match slice.restore_fallback_progress(score, fallback_remaining) {
                        Ok(removed) => {
                            self.game = game_from_slice(slice);
                            if let Some(cooked) = self.cooked_assets.as_mut()
                                && let Err(error) = slice.sync_asset_refs(cooked)
                            {
                                warn_logger(
                                    &self.logger,
                                    "recovery",
                                    &format!("asset ref sync after fallback failed: {error}"),
                                );
                            }
                            if let Some(audio) = self.audio.as_mut()
                                && let Err(error) = audio.reset_loops(slice.scene())
                            {
                                warn_logger(
                                    &self.logger,
                                    "recovery",
                                    &format!("audio loop reset after fallback failed: {error}"),
                                );
                            }
                            let line = format!(
                                "slice fallback progress restored: removed={removed} score={score} remaining_s={}",
                                self.game.seconds_left()
                            );
                            println!("{line}");
                            self.logger.info("recovery", &line);
                        }
                        Err(error) => {
                            warn_logger(
                                &self.logger,
                                "recovery",
                                &format!("slice fallback progress restore failed: {error}"),
                            );
                        }
                    }
                }
            }
        }
        self.last_autosave = Some(Instant::now());
        let line = format!(
            "crash recovery applied: callsign={} score={}/{} remaining_s={} elapsed_s={} state={:?} saved_at_unix={} (player position kept at start; saved pos=({}, {}))",
            callsign,
            self.game.score(),
            self.game.total(),
            self.game.seconds_left(),
            self.game.elapsed_ns() / 1_000_000_000,
            self.game.status(),
            saved.saved_unix,
            saved.pos_x_mm,
            saved.pos_z_mm
        );
        println!("{line}");
        self.logger.warn("recovery", &line);
    }

    /// Normal shutdown: clear `autosave.txt` and remove `running.marker`.
    fn finish_clean(&mut self) {
        let line = format!(
            "clean exit: frames={} submitted={} score={}/{} remaining_s={} state={:?}",
            self.frames,
            self.submitted,
            self.game.score(),
            self.game.total(),
            self.game.seconds_left(),
            self.game.status()
        );
        self.logger.info("app", &line);
        if let Err(error) = self.autosave.clear() {
            self.logger.warn(
                "autosave",
                &format!("could not clear autosave on exit: {error}"),
            );
        }
        self.last_autosave = None;
        if let Some(mut client) = self.net_client.take() {
            client.shutdown();
        }
        if let Some(mut server) = self.net_server.take() {
            match server.shutdown() {
                Ok(stats) => self.logger.info(
                    "net",
                    &format!(
                        "net host shutdown: ticks={} joins={} reconnects={} inputs={} snapshots={}",
                        stats.ticks,
                        stats.joins,
                        stats.reconnects,
                        stats.inputs,
                        stats.snapshots_sent
                    ),
                ),
                Err(error) => self
                    .logger
                    .warn("net", &format!("net host shutdown failed: {error}")),
            }
        }
        if let Some(marker) = self.crash_marker.take() {
            drop(marker); // CrashMarker::drop removes running.marker
        }
    }

    fn scene_hud_line(&self) -> Option<String> {
        if self.mode != DemoMode::Scene {
            return None;
        }
        if self.net_client.is_some() {
            let view = &self.net_view;
            let mut line = if view.status == NetClientStatus::Joined {
                let session = self.net_session.as_ref();
                let crystals = session.map_or_else(
                    || "-/-".to_owned(),
                    |state| format!("{}/{}", state.collected.min(state.total), state.total),
                );
                let players = session.map_or(0, |state| state.players);
                let mispredicts = if view.mispredicts > 0 {
                    format!("  MIS {}", view.mispredicts)
                } else {
                    String::new()
                };
                format!(
                    "ONLINE #{}  TICK {}  P {}  CRYSTALS {crystals}  CMD {}  ACK {}{mispredicts}  {}",
                    view.client_id.unwrap_or(0),
                    view.tick,
                    players,
                    view.commands_sent,
                    view.acked_input_seq,
                    if view.udp_active { "UDP" } else { "TLS" }
                )
            } else {
                let detail: String = view.detail.chars().take(40).collect();
                format!("ONLINE {}  [{}]", view.status.label(), detail)
            };
            if !self.slice_status.is_empty() {
                line.push_str(&format!("  [{}]", self.slice_status));
            }
            return Some(line);
        }
        let slice = self.slice.as_ref()?;
        let mut line = slice.hud_line();
        if let Some(audio) = self.audio.as_ref() {
            line.push_str(&format!("  AUDIO {}v", audio.active_voices_count()));
        }
        if let Some(cooked) = self.cooked_assets.as_ref() {
            line.push_str(&format!("  ASSETS #{}", cooked.generation()));
        }
        if slice.is_recording() {
            line.push_str(&format!("  REC {}", slice.recording_frames()));
        } else if let Some(verification) = slice.last_replay_verification() {
            line.push_str(if verification.clean {
                "  REPLAY OK"
            } else {
                "  REPLAY ERR"
            });
        }
        if !self.slice_status.is_empty() {
            line.push_str(&format!("  [{}]", self.slice_status));
        }
        Some(line)
    }

    fn render_one(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_asset_hot_reload();
        if let Some(server) = self.net_server.as_mut()
            && let Err(error) = server.pump(Duration::ZERO)
        {
            let line = format!("net host pump error: {error}");
            if self.net_last_error_logged.as_deref() != Some(line.as_str()) {
                self.logger.warn("net", &line);
                self.net_last_error_logged = Some(line);
            }
        }
        let online = self.net_client.is_some();
        let Some((width, height)) = self
            .backend
            .as_ref()
            .map(|backend| (backend.width(), backend.height()))
        else {
            return;
        };

        let mut ui_input = UiInput::new();
        ui_input.pointer_pos = self.cursor_pos;
        ui_input.pointer_down = self.mouse_down;
        ui_input.pointer_pressed = self.mouse_pressed;
        ui_input.pointer_released = self.mouse_released;
        ui_input.wheel = self.wheel;
        ui_input.key_events = std::mem::take(&mut self.ui_keys);
        ui_input.focus_lost = self.focus_lost_frame;
        ui_input.ime_preedit = self.ime_preedit.clone();
        ui_input.ime_commit = std::mem::take(&mut self.ime_commits);
        ui_input.shift_down = self.shift_down;
        ui_input.ctrl_down = self.ctrl_down;
        ui_input.clipboard = self.clipboard.clone();
        self.mouse_pressed = false;
        self.mouse_released = false;
        self.wheel = 0.0;
        self.focus_lost_frame = false;

        let scene_hud = self.scene_hud_line();
        self.ui.begin(width, height, ui_input, game_theme());
        let mut hud = UiCanvas::new(width, height);
        draw_ui(
            &mut hud,
            &self.game,
            self.mode,
            scene_hud.as_deref(),
            online,
        );
        let mut action = MenuAction::None;
        if self.game.status() == Status::Paused {
            action = draw_pause_menu(
                &mut self.ui,
                &self.game,
                width as f32,
                height as f32,
                &mut self.shadows,
                &mut self.mouse_sensitivity,
                &mut self.post_fx,
                &mut self.callsign,
                &mut self.font,
                self.mode,
                scene_hud.as_deref(),
                online,
            );
            let clipboard_writes = self.ui.take_clipboard_writes();
            if let Some(text) = clipboard_writes.last() {
                self.clipboard = text.clone();
            }
            hud.append_canvas(self.ui.canvas());
        }
        let text_focus = self.ui.has_text_focus();
        if text_focus != self.ime_enabled {
            if let Some(window) = self.window.as_ref() {
                window.set_ime_allowed(text_focus);
            }
            self.ime_enabled = text_focus;
        }
        match action {
            MenuAction::Resume => {
                self.game.resume();
                if let Some(state) = self.net_session.as_ref() {
                    self.game = game_from_session_state(state);
                }
                self.paused_by_focus = false;
                self.logger.info("game", "pause menu: resume");
            }
            MenuAction::Restart => {
                if online {
                    self.logger
                        .info("game", "pause menu: restart ignored in multiplayer mode");
                    self.slice_status = "OFFLINE ONLY".to_owned();
                } else {
                    self.logger.info("game", "pause menu: restart");
                    self.restart();
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                    return;
                }
            }
            MenuAction::Quit => {
                self.logger.info("game", "pause menu: quit");
                event_loop.exit();
                return;
            }
            MenuAction::SwitchMode => {
                self.logger.info("game", "pause menu: switch mode");
                self.switch_mode();
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
                return;
            }
            MenuAction::QuickSave => {
                self.quick_save();
            }
            MenuAction::QuickLoad => {
                self.logger.info("game", "pause menu: quick load");
                self.quick_load();
                if let Some(window) = self.window.as_ref() {
                    window.request_redraw();
                }
                return;
            }
            MenuAction::None => {}
        }

        let now = Instant::now();
        let wall_dt = now
            .saturating_duration_since(self.last_frame)
            .clamp(Duration::from_millis(1), Duration::from_millis(100));
        self.last_frame = now;
        let mut playing = self.game.is_playing();
        let mut frame_dt_ns = if playing {
            u64::try_from(wall_dt.as_nanos()).unwrap_or(STEP_NS)
        } else {
            0
        };
        let camera_mm = self
            .runtime
            .as_ref()
            .map(|runtime| {
                let camera = runtime.camera().local_mm;
                [camera.x, camera.y, camera.z]
            })
            .unwrap_or([0, EYE_MM, -12_000]);
        let yaw = self
            .runtime
            .as_ref()
            .map(|runtime| runtime.drive().yaw_deg())
            .unwrap_or(0.0);

        if online {
            self.update_network_desired_pose(camera_mm, yaw);
            self.poll_network_snapshot(playing, camera_mm, yaw, frame_dt_ns);
            if playing && !self.game.is_playing() {
                playing = false;
                frame_dt_ns = 0;
            }
        }
        if let Some(device) = self.device_audio.as_ref() {
            device.set_active(playing);
        }

        let mut scene_collected = 0u32;
        if self.mode == DemoMode::Scene && playing && !online {
            let scene_advance = {
                let Some(slice) = self.slice.as_mut() else {
                    return;
                };
                match slice.advance(frame_dt_ns, SLICE_MAX_STEPS, camera_mm) {
                    Ok(advance) => advance,
                    Err(error) => {
                        self.failures += 1;
                        self.log_error(
                            "scene",
                            &format!("slice advance error at {}: {error}", self.frames),
                        );
                        return;
                    }
                }
            };
            let scene_steps = scene_advance.steps;
            scene_collected = scene_advance.collected;
            let events = self
                .slice
                .as_mut()
                .map(SliceSession::take_new_events)
                .unwrap_or_default();
            if let Some(audio) = self.audio.as_mut() {
                for event in &events {
                    let result = match event.name.as_str() {
                        EVENT_COLLECT => match event.payload.as_vec3i() {
                            Some(position) => audio.trigger_collect(position),
                            None => Ok(()),
                        },
                        EVENT_AUDIO_PULSE => audio.trigger_pulse(),
                        EVENT_GAME_WON => audio.trigger_win(),
                        EVENT_GAME_LOST => audio.trigger_lose(),
                        _ => Ok(()),
                    };
                    if let Err(error) = result {
                        let line = format!("audio event error: {error}");
                        if self.audio_last_error.as_deref() != Some(line.as_str()) {
                            self.logger.warn("audio", &line);
                            self.audio_last_error = Some(line);
                        }
                    }
                }
            }
            if let Some(device) = self.device_audio.as_ref() {
                for event in &events {
                    match event.name.as_str() {
                        EVENT_COLLECT => device.trigger_collect(),
                        EVENT_AUDIO_PULSE => device.trigger_pulse(),
                        EVENT_GAME_WON => device.trigger_win(),
                        EVENT_GAME_LOST => device.trigger_lose(),
                        _ => {}
                    }
                }
            }
            if let (Some(slice), Some(audio)) = (self.slice.as_ref(), self.audio.as_mut()) {
                match audio.advance(slice.scene(), camera_mm, yaw, frame_dt_ns) {
                    Ok(()) => {
                        self.audio_last_error = None;
                    }
                    Err(error) => {
                        let line = format!("audio advance error: {error}");
                        if self.audio_last_error.as_deref() != Some(line.as_str()) {
                            self.logger.warn("audio", &line);
                            self.audio_last_error = Some(line);
                        }
                    }
                }
            }
            if scene_steps > 0 {
                self.game.advance(u64::from(scene_steps) * STEP_NS);
            }
            if scene_collected > 0 {
                self.game.collect(scene_collected);
                self.logger.info(
                    "game",
                    &format!(
                        "collected {scene_collected} crystal(s) in scene mode: score={}/{}",
                        self.game.score(),
                        self.game.total()
                    ),
                );
                if let (Some(slice), Some(cooked)) =
                    (self.slice.as_mut(), self.cooked_assets.as_mut())
                {
                    match slice.sync_asset_refs(cooked) {
                        Ok(issues) => {
                            if !issues.is_empty() {
                                let lines: Vec<String> =
                                    issues.iter().map(ToString::to_string).collect();
                                self.logger.warn(
                                    "assets",
                                    &format!(
                                        "unresolved asset refs after pickup: {}",
                                        lines.join("; ")
                                    ),
                                );
                            }
                        }
                        Err(error) => {
                            self.logger.warn(
                                "assets",
                                &format!("asset ref sync after pickup failed: {error}"),
                            );
                        }
                    }
                }
            }
        }

        let scene_instances = if self.mode == DemoMode::Scene {
            let Some(frame) = self.runtime.as_ref().map(|runtime| runtime.camera().frame) else {
                return;
            };
            if online {
                match net::snapshot_instances(
                    &self.net_view.replicated,
                    frame,
                    self.net_view.client_id,
                ) {
                    Ok(instances) => instances,
                    Err(error) => {
                        self.failures += 1;
                        self.log_error(
                            "net",
                            &format!("snapshot adapter error at {}: {error}", self.frames),
                        );
                        return;
                    }
                }
            } else {
                let (Some(slice), Some(cooked)) =
                    (self.slice.as_ref(), self.cooked_assets.as_ref())
                else {
                    return;
                };
                match slice.instances(frame, cooked.assets()) {
                    Ok(instances) => instances,
                    Err(error) => {
                        self.failures += 1;
                        self.log_error(
                            "scene",
                            &format!("scene adapter error at {}: {error}", self.frames),
                        );
                        return;
                    }
                }
            }
        } else {
            Vec::new()
        };

        let animation_time_ns = if online {
            self.net_session
                .map_or(0, |state| GAME_NS.saturating_sub(state.remaining_ns))
        } else if self.mode == DemoMode::Scene {
            self.slice.as_ref().map_or(0, SliceSession::elapsed_ns)
        } else {
            self.game.elapsed_ns()
        };
        let (Some(runtime), Some(backend), Some(window)) = (
            self.runtime.as_mut(),
            self.backend.as_mut(),
            self.window.as_ref(),
        ) else {
            return;
        };
        backend.set_shadows_enabled(self.shadows);
        backend.set_post_fx(self.post_fx);
        backend.set_animation_time(animation_time_ns as f32 / 1_000_000_000.0);
        let camera = runtime.camera().local_mm;
        backend.set_camera_world_mm([camera.x, camera.y, camera.z]);
        let paused = self.game.status() == Status::Paused;
        let width_f = width as f32;
        let height_f = height as f32;
        let (top_panel, bottom_panel, pause_panel) =
            game_hud_panels(width_f, height_f, scene_hud.is_some(), paused);
        let radius = (16.0 * (height_f / 600.0)).clamp(12.0, 26.0);
        let mut glass = GlassCanvas::new(width, height);
        if paused {
            glass.push(GlassSurface {
                id: 1,
                rect_px: pause_panel,
                style: game_glass_style((radius * 1.5).min(30.0), true),
                z: 0,
            });
        } else {
            glass.push(GlassSurface {
                id: 1,
                rect_px: top_panel,
                style: game_glass_style(radius, false),
                z: 0,
            });
            glass.push(GlassSurface {
                id: 2,
                rect_px: bottom_panel,
                style: game_glass_style(radius, false),
                z: 1,
            });
        }
        // Menus/pause UI sit over the glass; keep the panel semi-transparent
        // (theme alpha ~0.30) so blurred scene colour and the lit rim show.
        backend.set_glass_ui(&glass);
        backend.set_ui(&hud);

        let held_for_step: BTreeSet<u32> = self.held.clone();
        let sample_ns = runtime.host_ns_now();
        let pointer = if playing && (self.pending_dx != 0.0 || self.pending_dy != 0.0) {
            Some(PointerSample::new(
                sample_ns,
                self.pending_dx * self.mouse_sensitivity,
                self.pending_dy * self.mouse_sensitivity,
            ))
        } else {
            None
        };
        self.pending_dx = 0.0;
        self.pending_dy = 0.0;
        let input = InputFrame {
            events: if playing {
                std::mem::take(&mut self.pending_events)
            } else {
                self.pending_events.clear();
                Vec::new()
            },
            pointer,
            dropped: 0,
            held: if playing {
                held_for_step.iter().copied().collect()
            } else {
                Vec::new()
            },
        };
        let moving = playing;
        let result = match self.mode {
            DemoMode::World => runtime.frame_owned_with_input_dt(
                backend,
                input,
                CLEAR,
                1,
                frame_dt_ns,
                |_, _| {},
                move |camera, _, step| {
                    if moving {
                        apply_movement(camera, yaw, &held_for_step, step.dt_ns);
                    }
                },
            ),
            DemoMode::Scene => runtime.frame_with_input_dt(
                backend,
                input,
                &scene_instances,
                CLEAR,
                frame_dt_ns,
                move |camera, step| {
                    if moving {
                        apply_movement(camera, yaw, &held_for_step, step.dt_ns);
                    }
                },
            ),
        };
        self.frames += 1;
        match result {
            Ok(Some(outcome)) => {
                self.submitted += 1;
                self.last_output = Some(outcome.output.clone());
                if self.mode == DemoMode::Scene {
                    if !online && playing && (scene_collected > 0 || self.game.is_playing()) {
                        let camera = runtime.camera().local_mm;
                        let saved = autosave_if_due(
                            &self.game,
                            &self.callsign,
                            &self.autosave,
                            &mut self.last_autosave,
                            &self.logger,
                            [camera.x, camera.y, camera.z],
                            scene_collected > 0,
                        );
                        if saved {
                            let tick = self.slice.as_ref().map_or(0, SliceSession::tick_count);
                            let label = format!("autosave tick={tick}");
                            let runtime_save = self.slice.as_ref().map(|slice| {
                                slice.save_to_library(&self.save_root, SLICE_AUTOSAVE_SLOT, &label)
                            });
                            match runtime_save {
                                Some(Ok(receipt)) => self.logger.info(
                                    "save",
                                    &format!(
                                        "runtime autosave saved: slot={} generation={} bytes={} tick={}",
                                        receipt.slot, receipt.generation, receipt.bytes, tick
                                    ),
                                ),
                                Some(Err(error)) => self.logger.warn(
                                    "save",
                                    &format!("runtime autosave failed: {error}"),
                                ),
                                None => {}
                            }
                        }
                    }
                } else if playing {
                    self.game.advance(outcome.steps as u64 * STEP_NS);
                    if self.game.is_playing() {
                        let collected = collect_nearby(runtime);
                        self.game.collect(collected);
                        if collected > 0 {
                            self.logger.info(
                                "game",
                                &format!(
                                    "collected {collected} crystal(s) in {} mode: score={}/{}",
                                    self.mode.label(),
                                    self.game.score(),
                                    self.game.total()
                                ),
                            );
                        }
                        let camera = runtime.camera().local_mm;
                        let _ = autosave_if_due(
                            &self.game,
                            &self.callsign,
                            &self.autosave,
                            &mut self.last_autosave,
                            &self.logger,
                            [camera.x, camera.y, camera.z],
                            collected > 0,
                        );
                    }
                }
                if self.submitted.is_multiple_of(30) {
                    let ticks = if online {
                        self.net_view.tick
                    } else if self.mode == DemoMode::Scene {
                        self.slice.as_ref().map_or(0, SliceSession::tick_count)
                    } else {
                        runtime.tick_count()
                    };
                    println!(
                        "frame={} ticks={} size={}x{} score={}/{} time={} state={:?} pointer_events={} mode={}",
                        self.submitted,
                        ticks,
                        outcome.output.width,
                        outcome.output.height,
                        self.game.score(),
                        self.game.total(),
                        self.game.seconds_left(),
                        self.game.status(),
                        self.pointer_events,
                        self.mode.label()
                    );
                }
                if self.submitted == 60 && !self.resized_to_test_size {
                    self.resized_to_test_size = true;
                    let _ = window.request_inner_size(PhysicalSize::new(1024, 768));
                    println!("resize requested: 800x600 -> 1024x768");
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.failures += 1;
                eprintln!("frame error at {}: {error}", self.frames);
                self.logger.error(
                    "render",
                    &format!("frame error at {}: {error}", self.frames),
                );
            }
        }

        if self.frame_target > 0 && self.submitted >= self.frame_target {
            let output = self.last_output.as_ref();
            let size = output
                .map(|output| format!("{}x{}", output.width, output.height))
                .unwrap_or_else(|| "none".to_owned());
            let hash = output
                .map(|output| format!("{:016x}", output.pixels_hash))
                .unwrap_or_else(|| "none".to_owned());
            let line = format!(
                "VALIDATION frames={} submitted={} failures={} elapsed_ms={} final_size={} final_hash={} score={}/{} time={} state={:?} pointer_events={} resize_seen={} mode={} scene_entities={}",
                self.frames,
                self.submitted,
                self.failures,
                self.started.elapsed().as_millis(),
                size,
                hash,
                self.game.score(),
                self.game.total(),
                self.game.seconds_left(),
                self.game.status(),
                self.pointer_events,
                self.resize_seen,
                self.mode.label(),
                if online {
                    self.net_view.replicated.entities.len()
                } else {
                    self.slice.as_ref().map_or(0, |slice| slice.scene().len())
                }
            );
            println!("{line}");
            self.logger.info("validation", &line);
            event_loop.exit();
            return;
        }
        window.request_redraw();
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.backend.is_some() {
            if let Some(window) = self.window.as_ref() {
                window.request_redraw();
            }
            return;
        }
        let (init_w, init_h) = env_window_size((800, 600));
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title(format!("TRIT · Crystal Run · {}", self.mode.title()))
                        .with_inner_size(PhysicalSize::new(init_w, init_h)),
                )
                .expect("create window"),
        );
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            eprintln!("window has zero size; exiting");
            self.logger.error("window", "window has zero size; exiting");
            event_loop.exit();
            return;
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ));
        let surface = instance
            .create_surface(window.clone())
            .expect("create wgpu surface");
        let mut backend = SceneWgpuBackend::new(&instance, surface, size.width, size.height)
            .expect("create LSSMJ scene backend");
        let runtime;
        match self.mode {
            DemoMode::Scene => {
                runtime = build_frame_runtime();
                let mut cooked = match assets::load_cooked_runtime() {
                    Ok(cooked) => cooked,
                    Err(error) => {
                        eprintln!("cooked asset pipeline failed: {error}");
                        self.logger
                            .error("assets", &format!("cooked asset pipeline failed: {error}"));
                        event_loop.exit();
                        return;
                    }
                };
                let path = slice_scene_path();
                let document = match load_slice_scene(&path) {
                    Ok(document) => document,
                    Err(error) => {
                        eprintln!("slice scene load failed ({}): {error}", path.display());
                        self.logger.error(
                            "scene",
                            &format!("slice scene load failed ({}): {error}", path.display()),
                        );
                        event_loop.exit();
                        return;
                    }
                };
                if let Err(error) = assets::validate_slice_scene(document.scene(), cooked.assets())
                {
                    eprintln!("asset validation failed: {error}");
                    self.logger
                        .error("assets", &format!("asset validation failed: {error}"));
                    event_loop.exit();
                    return;
                }
                let mut session = match SliceSession::new(document.scene().clone()) {
                    Ok(session) => session,
                    Err(error) => {
                        eprintln!("slice runtime init failed: {error}");
                        self.logger
                            .error("scene", &format!("slice runtime init failed: {error}"));
                        event_loop.exit();
                        return;
                    }
                };
                if let Err(error) = session.sync_asset_refs(&mut cooked) {
                    eprintln!("slice asset ref sync failed: {error}");
                    self.logger
                        .error("assets", &format!("slice asset ref sync failed: {error}"));
                    event_loop.exit();
                    return;
                }
                if !session.asset_issues().is_empty() {
                    let lines: Vec<String> = session
                        .asset_issues()
                        .iter()
                        .map(ToString::to_string)
                        .collect();
                    let message = format!(
                        "slice scene has unresolved asset references: {}",
                        lines.join("; ")
                    );
                    eprintln!("asset validation failed: {message}");
                    self.logger
                        .error("assets", &format!("asset validation failed: {message}"));
                    event_loop.exit();
                    return;
                }
                let refs = session.asset_ref_count();
                if let Err(error) = cooked.apply_to_backend(&mut backend) {
                    eprintln!("apply cooked assets failed: {error}");
                    self.logger
                        .error("assets", &format!("apply cooked assets failed: {error}"));
                    event_loop.exit();
                    return;
                }
                let mut audio = match SliceAudio::new() {
                    Ok(audio) => audio,
                    Err(error) => {
                        eprintln!("slice audio init failed: {error}");
                        self.logger
                            .error("audio", &format!("slice audio init failed: {error}"));
                        event_loop.exit();
                        return;
                    }
                };
                if let Err(error) = audio.reset_loops(session.scene()) {
                    eprintln!("slice audio loop init failed: {error}");
                    self.logger
                        .error("audio", &format!("slice audio loop init failed: {error}"));
                    event_loop.exit();
                    return;
                }
                self.logger.info(
                    "assets",
                    &format!(
                        "cooked manifest library loaded: generation={} textures={} models={} materials={} refs={} manifest={}",
                        cooked.generation(),
                        cooked.assets().texture_count(),
                        cooked.assets().model_count(),
                        cooked.assets().material_count(),
                        refs,
                        cooked.manifest_path().display()
                    ),
                );
                self.slice = Some(session);
                self.cooked_assets = Some(cooked);
                self.audio = Some(audio);
                if let Some(device) = self.device_audio.as_ref() {
                    device.set_loop(true);
                }
                self.asset_watcher = None;
                if self.net_mode.is_enabled()
                    && let Err(error) = self.start_network()
                {
                    eprintln!("net startup failed: {error}");
                    self.logger
                        .error("net", &format!("net startup failed: {error}"));
                    self.slice_status = "NET ERROR".to_owned();
                }
            }
            DemoMode::World => {
                runtime = build_runtime();
                let watcher = match assets::load_watcher() {
                    Ok(watcher) => watcher,
                    Err(error) => {
                        eprintln!("PBR asset pipeline failed: {error}");
                        self.logger
                            .error("assets", &format!("PBR asset pipeline failed: {error}"));
                        event_loop.exit();
                        return;
                    }
                };
                let validation = runtime
                    .active_scene()
                    .and_then(|scene_id| runtime.scene(scene_id))
                    .map_or(Ok(()), |world| {
                        assets::validate_world(world, watcher.library())
                    });
                if let Err(error) = validation {
                    eprintln!("asset validation failed: {error}");
                    self.logger
                        .error("assets", &format!("asset validation failed: {error}"));
                    event_loop.exit();
                    return;
                }
                if let Err(error) = backend.apply_assets(watcher.library()) {
                    eprintln!("apply PBR assets failed: {error}");
                    self.logger
                        .error("assets", &format!("apply PBR assets failed: {error}"));
                    event_loop.exit();
                    return;
                }
                self.logger.info(
                    "assets",
                    &format!(
                        "manifest library loaded: fingerprint={} manifest={}",
                        watcher.fingerprint(),
                        watcher.manifest_path().display()
                    ),
                );
                self.asset_watcher = Some(watcher);
                self.slice = None;
                self.cooked_assets = None;
                self.audio = None;
                if let Some(device) = self.device_audio.as_ref() {
                    device.set_loop(false);
                }
            }
        }
        backend.set_shadows_enabled(self.shadows);
        let ready = format!(
            "window ready: {}x{} {:?} adapter={} mode={} net={} (WASD move, mouse look, Space pause, R restart, M switch mode, F5/F9 save/load, F6/F7 replay, F10 recook, Esc quit)",
            backend.width(),
            backend.height(),
            backend.format(),
            backend.adapter_name(),
            self.mode.label(),
            self.net_mode.label()
        );
        println!("{ready}");
        self.logger.info("window", &ready);
        window.set_ime_allowed(false);
        self.instance = Some(instance);
        self.window = Some(window);
        self.backend = Some(backend);
        self.runtime = Some(runtime);
        let total = self
            .slice
            .as_ref()
            .map_or(TOTAL_CRYSTALS, SliceSession::total_collectibles);
        self.game = Game::new(total, GAME_NS);
        self.apply_recovery();
        self.started = Instant::now();
        self.last_frame = self
            .started
            .checked_sub(Duration::from_millis(16))
            .unwrap_or(self.started);
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Focused(focused) => {
                if !self.pause_on_focus {
                    let focus = if focused { "gained" } else { "lost" };
                    println!("focus {focus} (pause-on-focus disabled)");
                    self.logger.info(
                        "window",
                        &format!("focus {focus} (pause-on-focus disabled)"),
                    );
                    self.last_cursor = None;
                    if !focused {
                        self.held.clear();
                        self.ctrl_down = false;
                        self.shift_down = false;
                        self.focus_lost_frame = true;
                    }
                    return;
                }
                if focused {
                    self.last_cursor = None;
                    if self.paused_by_focus {
                        self.paused_by_focus = false;
                        self.game.resume();
                        println!("focus gained, resumed");
                        self.logger.info("game", "focus gained, resumed");
                    }
                } else {
                    self.held.clear();
                    self.ctrl_down = false;
                    self.shift_down = false;
                    self.last_cursor = None;
                    self.focus_lost_frame = true;
                    if self.game.is_playing() {
                        self.game.pause();
                        self.paused_by_focus = true;
                        println!("focus lost, paused");
                        self.logger.info("game", "focus lost, paused");
                    }
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0 && size.height > 0 {
                    if let Some(backend) = self.backend.as_mut() {
                        backend.resize(size.width, size.height);
                        if self.resized_to_test_size {
                            self.resize_seen = true;
                        }
                        println!("resize applied: {}x{}", backend.width(), backend.height());
                        self.logger.info(
                            "window",
                            &format!("resize applied: {}x{}", backend.width(), backend.height()),
                        );
                    }
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some([x, y]) = self.last_cursor {
                    self.pending_dx += (position.x - x) as f32;
                    self.pending_dy += (position.y - y) as f32;
                    self.pointer_events += 1;
                }
                self.last_cursor = Some([position.x, position.y]);
                self.cursor_pos = [position.x as f32, position.y as f32];
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if button == MouseButton::Left {
                    match state {
                        ElementState::Pressed => {
                            self.mouse_down = true;
                            self.mouse_pressed = true;
                        }
                        ElementState::Released => {
                            self.mouse_down = false;
                            self.mouse_released = true;
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                self.wheel += match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 20.0,
                    MouseScrollDelta::PixelDelta(delta) => delta.y as f32,
                };
            }
            WindowEvent::KeyboardInput {
                event:
                    KeyEvent {
                        physical_key,
                        logical_key,
                        state,
                        ..
                    },
                ..
            } => {
                let pressed = state == ElementState::Pressed;
                if matches!(&logical_key, Key::Named(NamedKey::Escape)) && pressed {
                    self.logger.info("game", "escape pressed: exiting");
                    event_loop.exit();
                    return;
                }
                if let PhysicalKey::Code(code) = physical_key {
                    match code {
                        KeyCode::ControlLeft | KeyCode::ControlRight => self.ctrl_down = pressed,
                        KeyCode::ShiftLeft | KeyCode::ShiftRight => self.shift_down = pressed,
                        _ => {}
                    }
                    let text_focus =
                        self.game.status() == Status::Paused && self.ui.has_text_focus();
                    if code == KeyCode::KeyM
                        && pressed
                        && self.game.status() == Status::Paused
                        && !text_focus
                    {
                        if self.net_client.is_some() {
                            self.logger
                                .info("game", "mode switch ignored in multiplayer mode");
                            self.slice_status = "OFFLINE ONLY".to_owned();
                            return;
                        }
                        self.logger.info("game", "mode switch requested (M)");
                        self.switch_mode();
                        if let Some(window) = self.window.as_ref() {
                            window.request_redraw();
                        }
                        return;
                    }
                    if code == KeyCode::Space && pressed {
                        if text_focus {
                            self.ui_keys.push(UiKey::Char(' '));
                        } else {
                            self.game.toggle_pause();
                            self.paused_by_focus = false;
                            println!("state -> {:?}", self.game.status());
                            self.logger
                                .info("game", &format!("state -> {:?}", self.game.status()));
                            return;
                        }
                    }
                    if code == KeyCode::KeyR && pressed && !text_focus {
                        if self.net_client.is_some() {
                            self.logger
                                .info("game", "restart ignored in multiplayer mode");
                            self.slice_status = "OFFLINE ONLY".to_owned();
                            return;
                        }
                        self.logger.info("game", "restart requested (R)");
                        self.restart();
                        return;
                    }
                    if self.mode == DemoMode::Scene && pressed {
                        let handled = match code {
                            KeyCode::F5 => {
                                self.quick_save();
                                true
                            }
                            KeyCode::F9 => {
                                self.quick_load();
                                true
                            }
                            KeyCode::F6 => {
                                self.toggle_replay_recording();
                                true
                            }
                            KeyCode::F7 => {
                                self.verify_replay();
                                true
                            }
                            KeyCode::F8 => {
                                if let Some(client) = self.net_client.as_ref() {
                                    client.request_reconnect();
                                    self.slice_status = "RECONNECT".to_owned();
                                    self.logger.info("net", "manual reconnect requested (F8)");
                                    true
                                } else {
                                    false
                                }
                            }
                            KeyCode::F10 => {
                                self.recook_assets();
                                true
                            }
                            _ => false,
                        };
                        if handled {
                            if let Some(window) = self.window.as_ref() {
                                window.request_redraw();
                            }
                            return;
                        }
                    }
                    if pressed && self.game.status() == Status::Paused {
                        let ui_key = match code {
                            KeyCode::Tab if self.held.contains(&16) => Some(UiKey::BackTab),
                            KeyCode::Tab => Some(UiKey::Tab),
                            KeyCode::Enter => Some(UiKey::Enter),
                            KeyCode::Backspace => Some(UiKey::Backspace),
                            KeyCode::Delete => Some(UiKey::Delete),
                            KeyCode::Home => Some(UiKey::Home),
                            KeyCode::End => Some(UiKey::End),
                            KeyCode::ArrowLeft => Some(UiKey::Left),
                            KeyCode::ArrowRight => Some(UiKey::Right),
                            KeyCode::ArrowUp => Some(UiKey::Up),
                            KeyCode::ArrowDown => Some(UiKey::Down),
                            _ => None,
                        };
                        if let Some(ui_key) = ui_key {
                            self.ui_keys.push(ui_key);
                        } else if let Key::Character(text) = &logical_key
                            && let Some(ch) = text.chars().next()
                        {
                            self.ui_keys.push(UiKey::Char(ch));
                        }
                    }
                    if let Some(key) = key_code(code) {
                        if pressed {
                            self.held.insert(key);
                        } else {
                            self.held.remove(&key);
                        }
                        self.pending_events.push(InputEvent {
                            frame_id: self.frames,
                            kind: InputKind::Key,
                            hit: None,
                            text: None,
                        });
                    }
                }
            }
            WindowEvent::Ime(ime) => match ime {
                Ime::Preedit(text, _) => self.ime_preedit = text,
                Ime::Commit(text) => {
                    self.ime_commits.push(text);
                    self.ime_preedit.clear();
                }
                Ime::Enabled | Ime::Disabled => {}
            },
            WindowEvent::RedrawRequested => self.render_one(event_loop),
            _ => {}
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        if std::thread::panicking() {
            // Keep `running.marker` on disk so the next launch reports the crash
            // instead of `CrashMarker::drop` removing it during unwinding.
            if let Some(marker) = self.crash_marker.take() {
                std::mem::forget(marker);
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = data_dir();
    let logger = FileLogger::new(&data_dir);
    install_panic_hook(logger.clone());

    // Crash detection must run before this session writes its own marker.
    let crash_detected = CrashMarker::check_previous(&data_dir);
    let autosave = AutoSave::new(data_dir.join(AUTOSAVE_FILE), AUTOSAVE_INTERVAL);
    let mut recovery = None;
    if crash_detected {
        logger.warn(
            "crash",
            "previous session did not exit cleanly (stale running.marker archived)",
        );
        match autosave.load() {
            Ok(Some(saved)) => {
                println!("CRASH RECOVERY AVAILABLE");
                logger.warn(
                    "recovery",
                    &format!(
                        "CRASH RECOVERY AVAILABLE: autosave callsign={} score={}/{} remaining_s={}",
                        sanitize_callsign(&saved.callsign),
                        saved.score,
                        saved.total,
                        saved.remaining_ns.div_ceil(1_000_000_000)
                    ),
                );
                recovery = Some(saved);
            }
            Ok(None) => logger.info("recovery", "no autosave.txt to recover; starting fresh"),
            Err(error) => logger.warn(
                "recovery",
                &format!("autosave.txt is unreadable ({error}); starting fresh"),
            ),
        }
    }

    let event_loop = match EventLoop::new() {
        Ok(event_loop) => event_loop,
        Err(error) => {
            logger.error("app", &format!("failed to create event loop: {error}"));
            return Err(error.into());
        }
    };
    event_loop.set_control_flow(ControlFlow::Poll);

    let crash_marker = match CrashMarker::begin(&data_dir) {
        Ok(marker) => {
            logger.info(
                "crash",
                &format!(
                    "crash marker written: pid={} session={}",
                    marker.pid(),
                    marker.session()
                ),
            );
            Some(marker)
        }
        Err(error) => {
            logger.warn("crash", &format!("could not write running.marker: {error}"));
            None
        }
    };
    let session_log = if logger.is_active() {
        logger
            .session_path()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "unknown".to_owned())
    } else {
        eprintln!(
            "warning: session log could not be opened under {}; continuing without file logging",
            data_dir.join("logs").display()
        );
        "unavailable".to_owned()
    };
    logger.info(
        "app",
        &format!(
            "trit-window {} starting pid={} data_dir={} session_log={} autosave={} every {}s",
            env!("CARGO_PKG_VERSION"),
            std::process::id(),
            data_dir.display(),
            session_log,
            autosave.path().display(),
            autosave.interval().as_secs()
        ),
    );

    let mut app = App::new(logger.clone(), autosave, crash_marker, recovery);
    let run_result = event_loop.run_app(&mut app);
    if let Err(error) = run_result {
        logger.error("app", &format!("event loop failed: {error}"));
        // Keep running.marker + autosave on disk: the next launch reports the crash.
        std::mem::forget(app);
        return Err(error.into());
    }
    app.finish_clean();
    let summary = format!(
        "window shell exited: frames={} submitted={} mode={} score={}/{}",
        app.frames,
        app.submitted,
        app.mode.label(),
        app.game.score(),
        app.game.total()
    );
    println!("{summary}");
    logger.info("app", &summary);
    Ok(())
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    use trit_window::scene_mode::DEMO_CRYSTALS;
    use trit_window::slice::{SLICE_FIXED_STEP_NS, SliceSession, build_slice_scene};

    fn snapshot(score: u32, remaining_ns: u64) -> AutoSaveData {
        AutoSaveData {
            callsign: "ACE".to_owned(),
            score,
            total: TOTAL_CRYSTALS,
            remaining_ns,
            elapsed_ns: GAME_NS.saturating_sub(remaining_ns),
            pos_x_mm: 100,
            pos_z_mm: -200,
            saved_unix: 1_700_000_000,
        }
    }

    #[test]
    fn restored_game_is_always_playing_with_time_left() {
        let mid =
            restored_game(&snapshot(3, 42_000_000_000)).expect("mid-run snapshot is playable");
        assert_eq!(mid.status(), Status::Playing);
        assert_eq!(mid.score(), 3);
        assert_eq!(mid.total(), TOTAL_CRYSTALS);
        assert_eq!(mid.remaining_ns(), 42_000_000_000);
        assert_eq!(mid.seconds_left(), 42);
        assert_eq!(mid.elapsed_ns(), GAME_NS - 42_000_000_000);

        let edge = restored_game(&snapshot(0, 1)).expect("one nanosecond left is playable");
        assert_eq!(edge.status(), Status::Playing);
        assert_eq!(edge.remaining_ns(), 1);
        assert_eq!(edge.elapsed_ns(), GAME_NS - 1);

        let won = restored_game(&snapshot(TOTAL_CRYSTALS, 30_000_000_000))
            .expect("a finished score is clamped back to playable");
        assert_eq!(won.status(), Status::Playing);
        assert_eq!(won.score(), TOTAL_CRYSTALS - 1);

        let over = restored_game(&snapshot(99, 999_000_000_000)).expect("clamped to the rules");
        assert_eq!(over.status(), Status::Playing);
        assert_eq!(over.score(), TOTAL_CRYSTALS - 1);
        assert_eq!(over.remaining_ns(), GAME_NS);
        assert_eq!(over.elapsed_ns(), 0);

        assert!(
            restored_game(&snapshot(4, 0)).is_none(),
            "an expired autosave must not be recovered"
        );
    }

    #[test]
    fn game_from_slice_tracks_score_clock_and_terminal_states() {
        let scene = build_slice_scene().unwrap().scene().clone();
        let mut session = SliceSession::new(scene.clone()).expect("session");
        let camera = [0, 1_600, DEMO_CRYSTALS[0][1] - 1_450];
        let advance = session
            .advance(SLICE_FIXED_STEP_NS, 1, camera)
            .expect("pickup step");
        assert_eq!(advance.collected, 1);
        let game = game_from_slice(&session);
        assert_eq!(game.status(), Status::Playing);
        assert_eq!(game.score(), 1);
        assert_eq!(game.total(), 8);
        assert_eq!(game.elapsed_ns(), SLICE_FIXED_STEP_NS);
        assert_eq!(game.remaining_ns(), GAME_NS - SLICE_FIXED_STEP_NS);

        // Run out the level timer: Game mirrors Lost at the same remaining clock.
        let far = [19_000, 1_600, 19_000];
        let steps_to_finish = (GAME_NS / SLICE_FIXED_STEP_NS) as u32 + 1;
        session
            .advance(GAME_NS + SLICE_FIXED_STEP_NS, steps_to_finish, far)
            .expect("run level out");
        assert!(session.is_level_over());
        let lost = game_from_slice(&session);
        assert_eq!(lost.status(), Status::Lost);
        assert_eq!(lost.score(), 1);
        assert_eq!(lost.remaining_ns(), 0);

        // Collecting every crystal maps to a frozen Won state with elapsed time.
        let mut winner = SliceSession::new(scene).expect("winner session");
        for [x, z] in DEMO_CRYSTALS {
            let camera = [x, 1_600, z - 1_450];
            let advance = winner
                .advance(SLICE_FIXED_STEP_NS, 1, camera)
                .expect("collect step");
            assert_eq!(advance.collected, 1);
        }
        assert!(winner.won());
        let won = game_from_slice(&winner);
        assert_eq!(won.status(), Status::Won);
        assert_eq!(won.score(), 8);
        assert_eq!(won.total(), 8);
        assert_eq!(won.elapsed_ns(), 8 * SLICE_FIXED_STEP_NS);
        assert_eq!(won.remaining_ns(), GAME_NS - 8 * SLICE_FIXED_STEP_NS);
    }

    #[test]
    fn game_hud_panels_fit_supported_window_sizes() {
        for (w, h) in [
            (640.0_f32, 480.0_f32),
            (800.0, 600.0),
            (1024.0, 768.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
        ] {
            let (top, bottom, pause) = game_hud_panels(w, h, true, false);
            for rect in [top, bottom, pause] {
                assert!(rect[0] >= 0.0 && rect[1] >= 0.0, "{w}x{h}: {rect:?}");
                assert!(rect[0] + rect[2] <= w + 0.01, "{w}x{h}: {rect:?}");
                assert!(rect[1] + rect[3] <= h + 0.01, "{w}x{h}: {rect:?}");
                assert!(rect[2] > 100.0 && rect[3] > 20.0);
            }
            assert!(top[1] + top[3] < bottom[1], "{w}x{h}: HUD cards overlap");
            assert!(
                pause[0] >= 0.0 && pause[0] + pause[2] <= w + 0.01,
                "{w}x{h}: pause card overflows"
            );
            assert!(
                pause[1] >= 0.0 && pause[1] + pause[3] <= h + 0.01,
                "{w}x{h}: pause card overflows vertically"
            );
            // Mode line truncation must always stay inside the card width.
            let scale = 0.86 * (h / 600.0).clamp(0.68, 1.15).clamp(0.85, 1.0);
            let canvas = UiCanvas::new(w as u32, h as u32);
            let long = "MODE: GENERIC SCENE  |  GENERIC SCENE  TICK 12345  ENT 20  REFS 42  AUDIO 3v  ASSETS #1  [COOKED HOT RELOAD]";
            let line = truncate_text_width(&canvas, long, scale, pause[2] - 56.0);
            assert!(
                canvas.text_size(&line, scale)[0] <= pause[2] - 56.0 + 0.01,
                "{w}x{h}: truncated mode line still too wide"
            );
        }
    }

    #[test]
    fn game_pause_card_content_clears_glass_edges_and_manual_scroll_fits() {
        for (w, h) in [
            (640.0_f32, 480.0_f32),
            (800.0, 600.0),
            (1024.0, 768.0),
            (1280.0, 720.0),
            (1920.0, 1080.0),
        ] {
            let (panel, hs, content, bottom_pad) = game_pause_layout(w, h);
            assert!(panel[0] >= 0.0 && panel[1] >= 0.0);
            assert!(panel[0] + panel[2] <= w + 0.01);
            assert!(panel[1] + panel[3] <= h + 0.01);
            assert!(content[0] >= panel[0] && content[1] >= panel[1]);
            assert!(content[0] + content[2] <= panel[0] + panel[2] + 0.01);
            assert!(content[1] + content[3] <= panel[1] + panel[3] + 0.01);
            // ColumnLayout::new(content) adds Theme::DARK padding (6px).
            let inner_left = content[0] + 6.0;
            let inner_right = content[0] + content[2] - 6.0;
            let inner_top = content[1] + 6.0;
            let inner_bottom = content[1] + content[3] - 6.0;
            assert!(
                inner_left - panel[0] >= 16.0,
                "{w}x{h}: control column enters rounded corner"
            );
            assert!(
                panel[0] + panel[2] - inner_right >= 16.0,
                "{w}x{h}: control column enters rounded corner"
            );
            assert!(inner_bottom <= panel[1] + panel[3] - 6.0 + 0.01);
            // Rows before the manual: heights 42/22/18/40/34/34/30/34/34/38/18/32
            // times `hs` plus 12 gaps of 8px.
            let manual_top = inner_top + 376.0 * hs + 12.0 * 8.0;
            let frame_h = (inner_bottom - bottom_pad - manual_top).max(0.0);
            if frame_h > 72.0 {
                let frame_bottom = manual_top + frame_h;
                assert!(
                    frame_bottom <= inner_bottom - 10.0 + 0.01,
                    "{w}x{h}: manual scroll touches card bottom"
                );
                assert!(
                    frame_bottom <= panel[1] + panel[3] - 12.0 + 0.01,
                    "{w}x{h}: manual scroll enters glass corner"
                );
            }
            let scale = 0.86 * hs.clamp(0.85, 1.0);
            let canvas = UiCanvas::new(w as u32, h as u32);
            let long = "MODE: GENERIC SCENE  |  GENERIC SCENE  TICK 12345  ENT 20  REFS 42  AUDIO 3v  ASSETS #1  [COOKED HOT RELOAD]";
            let line = truncate_text_width(&canvas, long, scale, content[2] - 12.0);
            assert!(
                canvas.text_size(&line, scale)[0] <= content[2] - 12.0 + 0.01,
                "{w}x{h}: pause mode line exceeds the inset column"
            );
        }
    }
}
