//! 3D viewport renderer process for the TRIT editor host.
//!
//! Runs as a **separate OS process** spawned by `trit-studio`. It owns the
//! engine renderer window (which the host embeds as a child window), loads the
//! cooked + imported 3D assets, renders the scene with GPU skinning and sends
//! interaction events (selection, dragging, camera orbit, wheel, shortcuts)
//! back to the host over line-delimited JSON on stdout. Editor chrome
//! (Liquid Glass panels, asset sidebar, inspector, animation sequencer) never
//! runs in this process — it lives in the host.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lssmj_scene_wgpu::{PostFxSettings, SceneWgpuBackend};
use lssmj_ui::UiCanvas;
use trit_cook_lssmj::CookedAssetRuntime;
use trit_input::{InputFrame, PointerSample};
use trit_kernel::prelude::*;
use trit_runtime::Runtime;
use trit_view_adapter::{InstanceSpec, ShapeSpec, shape_hint};
use trit_window::assets;
use trit_window::editor_protocol::{
    HostCommand, SyncState, ViewportActor, ViewportCamera, ViewportEvent, camera_basis,
    camera_eye_mm, encode_viewport_event, parse_host_command, project_point,
};
use trit_window::studio::{CAMERA_SENSITIVITY_DEG_PER_PX, StudioState};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const STEP_NS: u64 = 1_000_000_000 / 60;
const EYE_MM: i64 = 1_600;
const TAN_HALF_FOV: f32 = 0.577_350_3;
const Q30_ONE: f64 = 1_073_741_824.0;

fn build_runtime() -> Runtime {
    let mut graph = FrameGraph::new();
    let root = graph
        .add_root("Universe", FrameKind::Universe)
        .expect("root frame");
    Runtime::new(
        graph,
        WorldPos::new(root, Vec3Mm::new(0, EYE_MM, -12_000)),
        CAMERA_SENSITIVITY_DEG_PER_PX,
        89.0,
    )
    .with_fixed_step_ns(STEP_NS)
}

fn stage_post_fx() -> PostFxSettings {
    PostFxSettings {
        exposure: 1.05,
        bloom_strength: 0.35,
        vignette: 0.2,
        grain: 0.0,
        ssao_strength: 0.8,
        dof_strength: 0.0,
        focus_distance_m: 12.0,
        aperture: 1.0,
        taa_enabled: false,
    }
}

fn yaw_q30(yaw_deg: f32) -> [i32; 4] {
    let half = (yaw_deg as f64).to_radians() * 0.5;
    [
        0,
        (half.sin() * Q30_ONE).round() as i32,
        0,
        (half.cos() * Q30_ONE).round() as i32,
    ]
}

fn emit_event(event: &ViewportEvent) {
    let line = encode_viewport_event(event);
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn window_handle_i64(window: &Window) -> i64 {
    #[cfg(windows)]
    {
        use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = window.window_handle()
            && let RawWindowHandle::Win32(win32) = handle.as_raw()
        {
            return win32.hwnd.get() as i64;
        }
    }
    0
}

#[derive(Clone, Debug)]
struct SharedInput {
    sync: Option<SyncState>,
    reload_models: bool,
    shutdown: bool,
}

#[derive(Clone, Debug)]
struct ActorDrag {
    actor_id: u64,
    last_pointer: [f32; 2],
    local_position: [f32; 3],
}

struct ViewportApp {
    window: Option<Arc<Window>>,
    backend: Option<SceneWgpuBackend>,
    runtime: Option<Runtime>,
    cooked: Option<CookedAssetRuntime>,
    asset_root: PathBuf,
    shared: Arc<Mutex<SharedInput>>,
    sync: SyncState,
    camera: ViewportCamera,
    drag: Option<ActorDrag>,
    orbit_anchor: Option<[f32; 2]>,
    pan_anchor: Option<[f32; 2]>,
    cursor: [f32; 2],
    left_down: bool,
    left_pressed: bool,
    left_released: bool,
    right_down: bool,
    right_pressed: bool,
    right_released: bool,
    middle_down: bool,
    middle_pressed: bool,
    middle_released: bool,
    ctrl_down: bool,
    wheel: f32,
    focus_lost: bool,
    drive_yaw: f32,
    drive_pitch: f32,
    last_frame: Instant,
    started: Instant,
    frames: u64,
    failures: u64,
}

/// `(chrome, glyph)` scales for the viewport HUD: chrome may shrink to 0.75,
/// but 8x8 bitmap glyphs never go below one cell row (scale 1.0) or their
/// pixel rows collapse into unreadable smears.
fn hud_text_metrics(width: f32, height: f32) -> (f32, f32) {
    let ui = (height / 600.0).min(width / 760.0).clamp(0.6, 2.0);
    (ui.max(0.75), ui.max(1.0))
}

fn fit_hud_label(
    hud: &UiCanvas,
    raw: &str,
    compact: &str,
    width: f32,
    geo: f32,
    glyph: f32,
) -> (String, f32) {
    let pad_x = 7.0 * geo;
    let max_chip_w = (width - 12.0 * geo).max(40.0);
    let mut label = raw.to_owned();
    let mut scale = 1.35 * glyph;
    let mut tw = hud.text_size(&label, scale)[0];
    if tw + pad_x * 2.0 > max_chip_w {
        label = compact.to_owned();
        tw = hud.text_size(&label, scale)[0];
    }
    if tw + pad_x * 2.0 > max_chip_w {
        scale = glyph;
        tw = hud.text_size(&label, scale)[0];
    }
    if tw + pad_x * 2.0 > max_chip_w {
        scale *= ((max_chip_w - pad_x * 2.0).max(8.0) / tw).max(0.25);
    }
    (label, scale)
}

fn hud_hint_layout(hud: &UiCanvas, width: f32, geo: f32, glyph: f32) -> (Vec<&'static str>, f32) {
    let margin = 9.0 * geo;
    let max_hint_w = (width - margin * 2.0 - 12.0 * geo).max(40.0);
    let full = "LMB SELECT/DRAG | RMB ORBIT | MMB PAN | CTRL+WHEEL ZOOM | Q/E ROTATE";
    let medium = "LMB DRAG | RMB ORBIT | MMB PAN | CTRL+WHEEL ZOOM";
    let two_line = ["LMB DRAG | RMB ORBIT", "MMB PAN | CTRL+WHEEL ZOOM"];
    let wide_scale = 1.15 * glyph;
    let narrow_scale = glyph;
    let fits = |lines: &[&str], scale: f32| -> bool {
        lines
            .iter()
            .all(|line| hud.text_size(line, scale)[0] <= max_hint_w)
    };
    if fits(&[full], wide_scale) {
        (vec![full], wide_scale)
    } else if fits(&[medium], wide_scale) {
        (vec![medium], wide_scale)
    } else if fits(&two_line, narrow_scale) {
        (two_line.to_vec(), narrow_scale)
    } else {
        let widest = two_line
            .iter()
            .map(|line| hud.text_size(line, narrow_scale)[0])
            .fold(0.0f32, f32::max)
            .max(1.0);
        (
            two_line.to_vec(),
            narrow_scale * (max_hint_w / widest).max(0.25),
        )
    }
}

impl ViewportApp {
    fn new(shared: Arc<Mutex<SharedInput>>) -> Self {
        let now = Instant::now();
        let asset_root = assets::asset_root();
        Self {
            window: None,
            backend: None,
            runtime: None,
            cooked: None,
            asset_root,
            shared,
            sync: SyncState::default(),
            camera: ViewportCamera::default(),
            drag: None,
            orbit_anchor: None,
            pan_anchor: None,
            cursor: [0.0; 2],
            left_down: false,
            left_pressed: false,
            left_released: false,
            right_down: false,
            right_pressed: false,
            right_released: false,
            middle_down: false,
            middle_pressed: false,
            middle_released: false,
            ctrl_down: false,
            wheel: 0.0,
            focus_lost: false,
            drive_yaw: 0.0,
            drive_pitch: 0.0,
            last_frame: now,
            started: now,
            frames: 0,
            failures: 0,
        }
    }

    fn rebuild_asset_library(&mut self) {
        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        let Some(cooked) = self.cooked.as_ref() else {
            return;
        };
        let mut library = cooked.library().clone();
        if let Ok(import_studio) = StudioState::with_asset_root(self.asset_root.clone())
            && let Err(error) = import_studio.apply_imports_to_library(&mut library)
        {
            eprintln!("viewport: apply imports failed: {error}");
            emit_event(&ViewportEvent::Error {
                message: format!("导入模型加载失败: {error}"),
            });
            return;
        }
        if let Err(error) = backend.apply_assets(&library) {
            eprintln!("viewport: apply_assets failed: {error}");
            emit_event(&ViewportEvent::Error {
                message: error.to_string(),
            });
        }
    }

    fn poll_shared(&mut self, event_loop: &ActiveEventLoop) {
        let (sync, reload, shutdown) = {
            let mut shared = match self.shared.lock() {
                Ok(guard) => guard,
                Err(_) => return,
            };
            (
                shared.sync.clone(),
                std::mem::take(&mut shared.reload_models),
                shared.shutdown,
            )
        };
        if shutdown {
            event_loop.exit();
            return;
        }
        if reload {
            self.rebuild_asset_library();
        }
        if let Some(sync) = sync {
            let dragging = self
                .drag
                .as_ref()
                .map(|drag| (drag.actor_id, drag.local_position));
            let drag_camera = self.orbit_anchor.is_some() || self.pan_anchor.is_some();
            let incoming_selected = sync.selected_actor;
            self.sync = sync;
            if !drag_camera {
                self.camera = self.sync.camera;
            } else {
                self.sync.camera = self.camera;
            }
            if let Some((id, position)) = dragging {
                if let Some(actor) = self.sync.actors.iter_mut().find(|actor| actor.id == id) {
                    actor.position_mm = position;
                }
                self.sync.selected_actor = Some(id);
            } else if incoming_selected.is_none() && self.drag.is_some() {
                self.sync.selected_actor = self.drag.as_ref().map(|d| d.actor_id);
            }
        }
    }

    fn actor_radius_px(actor: &ViewportActor, depth: f32, height: f32) -> f32 {
        let px_per_mm = height / (2.0 * depth * TAN_HALF_FOV);
        let extent = actor.half_mm[0].max(actor.half_mm[1]).max(1) as f32 * actor.scale;
        (extent * px_per_mm).max(14.0)
    }

    fn hit_test(&self, pointer: [f32; 2], width: f32, height: f32) -> Option<u64> {
        let mut best: Option<(u64, f32)> = None;
        for actor in &self.sync.actors {
            if actor.ambient {
                continue;
            }
            let Some((center, depth)) =
                project_point(&self.camera, actor.position_mm, width, height)
            else {
                continue;
            };
            let radius = Self::actor_radius_px(actor, depth, height);
            let dx = pointer[0] - center[0];
            let dy = pointer[1] - center[1];
            if dx * dx + dy * dy <= (radius * 1.12) * (radius * 1.12)
                && best.is_none_or(|(_, best_depth)| depth < best_depth)
            {
                best = Some((actor.id, depth));
            }
        }
        best.map(|(id, _)| id)
    }

    fn handle_camera_and_pointer(&mut self, width: f32, height: f32) {
        let pointer = self.cursor;
        let over_window =
            pointer[0] >= 0.0 && pointer[1] >= 0.0 && pointer[0] < width && pointer[1] < height;
        if self.right_pressed && over_window {
            self.orbit_anchor = Some(pointer);
        }
        if self.right_down
            && let Some(anchor) = self.orbit_anchor
        {
            let dx = pointer[0] - anchor[0];
            let dy = pointer[1] - anchor[1];
            if dx != 0.0 || dy != 0.0 {
                self.camera.yaw_deg = wrap_deg(self.camera.yaw_deg + dx * 0.30);
                self.camera.pitch_deg = (self.camera.pitch_deg + dy * 0.22).clamp(-75.0, 70.0);
                self.orbit_anchor = Some(pointer);
                self.sync.camera = self.camera;
                emit_event(&ViewportEvent::CameraChanged {
                    camera: self.camera,
                });
            }
        }
        if self.right_released {
            self.orbit_anchor = None;
        }
        if self.middle_pressed && over_window {
            self.pan_anchor = Some(pointer);
        }
        if self.middle_down
            && let Some(anchor) = self.pan_anchor
        {
            let dx = pointer[0] - anchor[0];
            let dy = pointer[1] - anchor[1];
            if dx != 0.0 || dy != 0.0 {
                let (right, up, _) = camera_basis(self.camera.yaw_deg, self.camera.pitch_deg);
                let mm_per_px = 2.0 * self.camera.distance_mm * TAN_HALF_FOV / height.max(1.0);
                for axis in 0..3 {
                    self.camera.target_mm[axis] +=
                        -right[axis] * dx * mm_per_px + up[axis] * dy * mm_per_px;
                }
                self.camera.target_mm[0] = self.camera.target_mm[0].clamp(-8000.0, 8000.0);
                self.camera.target_mm[1] = self.camera.target_mm[1].clamp(-1000.0, 6000.0);
                self.camera.target_mm[2] = self.camera.target_mm[2].clamp(-11000.0, 4000.0);
                self.pan_anchor = Some(pointer);
                self.sync.camera = self.camera;
                emit_event(&ViewportEvent::CameraChanged {
                    camera: self.camera,
                });
            }
        }
        if self.middle_released {
            self.pan_anchor = None;
        }
        if self.wheel != 0.0 && over_window {
            let zoom_camera =
                self.ctrl_down || self.sync.showcase || self.sync.selected_actor.is_none();
            if zoom_camera {
                let factor = (1.0 - self.wheel * 0.0025).clamp(0.5, 2.0);
                self.camera.distance_mm =
                    (self.camera.distance_mm * factor).clamp(1400.0, 18_000.0);
                self.sync.camera = self.camera;
                emit_event(&ViewportEvent::CameraChanged {
                    camera: self.camera,
                });
            } else {
                emit_event(&ViewportEvent::WheelScale {
                    factor: 1.0 + self.wheel * 0.0009,
                });
            }
        }
        if self.left_pressed && over_window {
            let hit = self.hit_test(pointer, width, height);
            self.sync.selected_actor = hit;
            emit_event(&ViewportEvent::SelectActor { id: hit });
            if let Some(id) = hit
                && self.sync.allow_drag
                && let Some(actor) = self.sync.actors.iter().find(|actor| actor.id == id)
            {
                self.drag = Some(ActorDrag {
                    actor_id: id,
                    last_pointer: pointer,
                    local_position: actor.position_mm,
                });
            } else {
                self.drag = None;
            }
        }
        if self.left_down
            && let Some(drag) = self.drag.as_mut()
        {
            let dx = pointer[0] - drag.last_pointer[0];
            let dy = pointer[1] - drag.last_pointer[1];
            if dx != 0.0 || dy != 0.0 {
                let Some((_, depth)) =
                    project_point(&self.camera, drag.local_position, width, height)
                else {
                    return;
                };
                let (right, up, _) = camera_basis(self.camera.yaw_deg, self.camera.pitch_deg);
                let mm_per_px = 2.0 * depth * TAN_HALF_FOV / height.max(1.0);
                for axis in 0..3 {
                    drag.local_position[axis] +=
                        right[axis] * dx * mm_per_px - up[axis] * dy * mm_per_px;
                }
                drag.local_position[0] = drag.local_position[0].clamp(-6500.0, 6500.0);
                drag.local_position[1] = drag.local_position[1].clamp(200.0, 4200.0);
                drag.local_position[2] = drag.local_position[2].clamp(-9500.0, -2500.0);
                drag.last_pointer = pointer;
                let id = drag.actor_id;
                let position_mm = drag.local_position;
                if let Some(actor) = self.sync.actors.iter_mut().find(|actor| actor.id == id) {
                    actor.position_mm = position_mm;
                }
                emit_event(&ViewportEvent::ActorMoved { id, position_mm });
            }
        }
        if self.left_released {
            self.drag = None;
        }
    }

    fn build_hud(&mut self, width: f32, height: f32) -> UiCanvas {
        let mut hud = UiCanvas::new(width.max(1.0) as u32, height.max(1.0) as u32);
        let (geo, glyph) = hud_text_metrics(width, height);
        if let Some(actor_id) = self.sync.selected_actor
            && let Some(actor) = self.sync.actors.iter().find(|actor| actor.id == actor_id)
            && let Some((center, depth)) =
                project_point(&self.camera, actor.position_mm, width, height)
        {
            let radius = Self::actor_radius_px(actor, depth, height);
            let [cx, cy] = center;
            let th = 2.0 * geo;
            let arm = (radius * 0.34).clamp(8.0 * geo, 18.0 * geo);
            let accent = [0.36, 0.78, 1.0, 1.0];
            for (x, y, sx, sy) in [
                (cx - radius, cy - radius, 1.0, 1.0),
                (cx + radius, cy - radius, -1.0, 1.0),
                (cx - radius, cy + radius, 1.0, -1.0),
                (cx + radius, cy + radius, -1.0, -1.0),
            ] {
                let hx = if sx > 0.0 { x } else { x - arm };
                let vy = if sy > 0.0 { y } else { y - arm };
                hud.rect([hx, y - th * 0.5, arm, th], accent);
                hud.rect([x - th * 0.5, vy, th, arm], accent);
            }
            if self.sync.allow_drag {
                let axis_x = (radius * 0.95).clamp(26.0 * geo, 56.0 * geo);
                let axis_y = (radius * 0.95).clamp(26.0 * geo, 56.0 * geo);
                hud.rect([cx, cy - th * 0.5, axis_x, th], [1.0, 0.42, 0.42, 0.95]);
                hud.rect(
                    [
                        cx + axis_x - 3.0 * geo,
                        cy - 3.0 * geo,
                        6.0 * geo,
                        6.0 * geo,
                    ],
                    [1.0, 0.42, 0.42, 1.0],
                );
                hud.rect(
                    [cx - th * 0.5, cy - axis_y, th, axis_y],
                    [0.45, 1.0, 0.58, 0.95],
                );
                hud.rect(
                    [
                        cx - 3.0 * geo,
                        cy - axis_y - 3.0 * geo,
                        6.0 * geo,
                        6.0 * geo,
                    ],
                    [0.45, 1.0, 0.58, 1.0],
                );
            }
            let raw = format!(
                "Actor #{}  x{:.0} y{:.0}  {:.2}x  {:.0}deg",
                actor.id, actor.position_mm[0], actor.position_mm[1], actor.scale, actor.yaw_deg
            );
            let compact = format!(
                "Actor #{} x{:.0} y{:.0} {:.1}x {:.0}deg",
                actor.id, actor.position_mm[0], actor.position_mm[1], actor.scale, actor.yaw_deg
            );
            let (label, scale_txt) = fit_hud_label(&hud, &raw, &compact, width, geo, glyph);
            let pad_x = 7.0 * geo;
            let tw = hud.text_size(&label, scale_txt)[0];
            let text_h = 8.0 * scale_txt;
            let chip_w = tw + pad_x * 2.0;
            let chip_h = text_h + 8.0 * geo;
            let chip = [
                (cx - chip_w * 0.5).clamp(6.0 * geo, (width - chip_w - 6.0 * geo).max(6.0 * geo)),
                (cy - radius - chip_h - 6.0 * geo).max(6.0 * geo),
                chip_w,
                chip_h,
            ];
            hud.rect(chip, [0.0, 0.0, 0.0, 0.72]);
            hud.outline(chip, [accent[0], accent[1], accent[2], 0.7]);
            hud.text(
                chip[0] + pad_x,
                chip[1] + (chip_h - text_h) * 0.5,
                scale_txt,
                [0.96, 0.98, 1.0, 1.0],
                &label,
            );
        }
        let margin = 9.0 * geo;
        let (lines, hint_scale) = hud_hint_layout(&hud, width, geo, glyph);
        let line_h = 8.0 * hint_scale;
        let gap = 3.0 * geo;
        let total_h = lines.len() as f32 * line_h + (lines.len().saturating_sub(1)) as f32 * gap;
        let top = (height - 6.0 * geo - total_h).max(6.0 * geo);
        let widest = lines
            .iter()
            .map(|line| hud.text_size(line, hint_scale)[0])
            .fold(0.0f32, f32::max);
        hud.rect(
            [
                margin,
                top - 4.0 * geo,
                widest + 12.0 * geo,
                total_h + 8.0 * geo,
            ],
            [0.0, 0.0, 0.0, 0.52],
        );
        for (index, line) in lines.iter().enumerate() {
            hud.text(
                margin + 6.0 * geo,
                top + index as f32 * (line_h + gap),
                hint_scale,
                [0.78, 0.84, 0.93, 1.0],
                line,
            );
        }
        hud
    }

    fn render(&mut self, event_loop: &ActiveEventLoop) {
        self.poll_shared(event_loop);
        let Some((width, height)) = self
            .backend
            .as_ref()
            .map(|backend| (backend.width(), backend.height()))
        else {
            return;
        };
        let width_f = width as f32;
        let height_f = height as f32;
        self.handle_camera_and_pointer(width_f, height_f);

        let now = Instant::now();
        let wall_dt = now
            .saturating_duration_since(self.last_frame)
            .clamp(Duration::from_millis(1), Duration::from_millis(100));
        self.last_frame = now;
        let hud = self.build_hud(width_f, height_f);
        let (Some(runtime), Some(backend)) = (self.runtime.as_mut(), self.backend.as_mut()) else {
            return;
        };
        let frame = runtime.camera().frame;
        let instances: Vec<InstanceSpec> = self
            .sync
            .actors
            .iter()
            .map(|actor| {
                let half = [
                    ((actor.half_mm[0] as f32) * actor.scale).round() as i64,
                    ((actor.half_mm[1] as f32) * actor.scale).round() as i64,
                    ((actor.half_mm[2] as f32) * actor.scale).round() as i64,
                ];
                InstanceSpec {
                    id: actor.id,
                    asset: actor.asset,
                    position: WorldPos::new(
                        frame,
                        Vec3Mm::new(
                            actor.position_mm[0].round() as i64,
                            actor.position_mm[1].round() as i64,
                            actor.position_mm[2].round() as i64,
                        ),
                    ),
                    prev_position: None,
                    rotation_q30: Some(yaw_q30(actor.yaw_deg)),
                    prev_rotation_q30: None,
                    shape: Some(ShapeSpec::Box { half_mm: half }),
                    flags: shape_hint::with_model_scale(0, actor.scale),
                }
            })
            .collect();
        backend.set_shadows_enabled(true);
        backend.set_post_fx(stage_post_fx());
        backend.set_animation_time(self.sync.anim_time_s);
        if let Some(blend) = &self.sync.anim_blend {
            let (times_s, weights) = blend.pose_slots();
            backend.set_pose_mixes(&[lssmj_scene_wgpu::PoseMix {
                entity_id: blend.actor_id,
                times_s,
                weights,
            }]);
        } else {
            backend.clear_pose_blends();
        }
        let camera = runtime.camera().local_mm;
        backend.set_camera_world_mm([camera.x, camera.y, camera.z]);
        backend.clear_glass_ui();
        backend.set_ui_images(Vec::new());
        backend.set_ui_foreground_images(Vec::new());
        backend.set_ui(&hud);

        let sync_pointer = {
            let camera = ViewportCamera {
                target_mm: self.camera.target_mm,
                yaw_deg: self.camera.yaw_deg,
                pitch_deg: self.camera.pitch_deg,
                distance_mm: self.camera.distance_mm,
            };
            let dyaw = wrap_deg(camera.yaw_deg - self.drive_yaw);
            let dpitch = camera.pitch_deg - self.drive_pitch;
            if dyaw.abs() < 0.002 && dpitch.abs() < 0.002 {
                None
            } else {
                Some((
                    (dyaw / CAMERA_SENSITIVITY_DEG_PER_PX).clamp(-2000.0, 2000.0),
                    (-dpitch / CAMERA_SENSITIVITY_DEG_PER_PX).clamp(-2000.0, 2000.0),
                ))
            }
        };
        let input_frame = InputFrame {
            events: Vec::new(),
            pointer: sync_pointer.map(|(dx, dy)| {
                let stamp = self.started.elapsed().as_nanos().max(1) as u64;
                PointerSample::new(stamp, dx, dy)
            }),
            dropped: 0,
            held: Vec::new(),
        };
        let eye = camera_eye_mm(&self.camera);
        let eye_mm = Vec3Mm::new(
            eye[0].round() as i64,
            eye[1].round() as i64,
            eye[2].round() as i64,
        );
        let dt_ns = u64::try_from(wall_dt.as_nanos()).unwrap_or(STEP_NS);
        let result = runtime.frame_with_input_dt(
            backend,
            input_frame,
            &instances,
            [0.0, 0.0, 0.0, 1.0],
            dt_ns,
            move |camera, _| {
                *camera = WorldPos::new(camera.frame, eye_mm);
            },
        );
        self.frames += 1;
        match result {
            Ok(Some(outcome)) => {
                self.drive_yaw = outcome.pose.yaw_deg;
                self.drive_pitch = outcome.pose.pitch_deg;
            }
            Ok(None) => {}
            Err(error) => {
                let message = error.to_string();
                if !message.contains("surface outdated") {
                    self.failures += 1;
                    eprintln!("viewport frame error at {}: {message}", self.frames);
                }
            }
        }
        if let Some(window) = self.window.as_ref() {
            window.request_redraw();
        }
    }
}

fn wrap_deg(deg: f32) -> f32 {
    let wrapped = (deg + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == 180.0 { -180.0 } else { wrapped }
}

impl ApplicationHandler for ViewportApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.backend.is_some() {
            if let Some(window) = self.window.as_ref() {
                window.request_redraw();
            }
            return;
        }
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("TRIT Viewport · Render Process")
                        .with_inner_size(PhysicalSize::new(640, 420)),
                )
                .expect("create viewport window"),
        );
        let size = window.inner_size();
        if size.width == 0 || size.height == 0 {
            event_loop.exit();
            return;
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_with_display_handle(
            Box::new(window.clone()),
        ));
        let surface = instance
            .create_surface(window.clone())
            .expect("create viewport surface");
        let mut backend = SceneWgpuBackend::new(&instance, surface, size.width, size.height)
            .expect("create viewport backend");
        let mut cooked = match assets::load_cooked_runtime() {
            Ok(cooked) => cooked,
            Err(error) => {
                eprintln!("viewport cooked assets failed: {error}");
                emit_event(&ViewportEvent::Error {
                    message: error.to_string(),
                });
                event_loop.exit();
                return;
            }
        };
        if let Err(error) = cooked.apply_to_backend(&mut backend) {
            eprintln!("viewport apply cooked assets failed: {error}");
            emit_event(&ViewportEvent::Error {
                message: error.to_string(),
            });
            event_loop.exit();
            return;
        }
        self.backend = Some(backend);
        self.cooked = Some(cooked);
        self.rebuild_asset_library();
        self.runtime = Some(build_runtime());
        self.window = Some(window.clone());
        self.started = Instant::now();
        self.last_frame = self
            .started
            .checked_sub(Duration::from_millis(16))
            .unwrap_or(self.started);
        self.drive_yaw = 0.0;
        self.drive_pitch = 0.0;
        let hwnd = window_handle_i64(&window);
        emit_event(&ViewportEvent::Ready {
            hwnd,
            pid: std::process::id(),
        });
        window.request_redraw();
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
                if !focused {
                    self.left_down = false;
                    self.right_down = false;
                    self.middle_down = false;
                    self.drag = None;
                    self.orbit_anchor = None;
                    self.pan_anchor = None;
                    self.focus_lost = true;
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0
                    && size.height > 0
                    && let Some(backend) = self.backend.as_mut()
                {
                    backend.resize(size.width, size.height);
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = [position.x as f32, position.y as f32];
            }
            WindowEvent::MouseInput { state, button, .. } => match (button, state) {
                (MouseButton::Left, ElementState::Pressed) => {
                    self.left_down = true;
                    self.left_pressed = true;
                }
                (MouseButton::Left, ElementState::Released) => {
                    self.left_down = false;
                    self.left_released = true;
                }
                (MouseButton::Right, ElementState::Pressed) => {
                    self.right_down = true;
                    self.right_pressed = true;
                }
                (MouseButton::Right, ElementState::Released) => {
                    self.right_down = false;
                    self.right_released = true;
                }
                (MouseButton::Middle, ElementState::Pressed) => {
                    self.middle_down = true;
                    self.middle_pressed = true;
                }
                (MouseButton::Middle, ElementState::Released) => {
                    self.middle_down = false;
                    self.middle_released = true;
                }
                _ => {}
            },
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
                        state,
                        repeat,
                        ..
                    },
                ..
            } => {
                let pressed = state == ElementState::Pressed;
                if let PhysicalKey::Code(code) = physical_key {
                    match code {
                        KeyCode::ControlLeft | KeyCode::ControlRight => {
                            self.ctrl_down = pressed;
                            return;
                        }
                        _ => {}
                    }
                    if pressed && !repeat {
                        let key = match code {
                            KeyCode::KeyQ => Some("KeyQ"),
                            KeyCode::KeyE => Some("KeyE"),
                            KeyCode::KeyF => Some("KeyF"),
                            KeyCode::KeyR => Some("KeyR"),
                            KeyCode::Space => Some("Space"),
                            KeyCode::Delete | KeyCode::Backspace => Some("Delete"),
                            KeyCode::KeyD if self.ctrl_down => Some("KeyD"),
                            KeyCode::KeyZ if self.ctrl_down => Some("KeyZ"),
                            KeyCode::KeyY if self.ctrl_down => Some("KeyY"),
                            KeyCode::KeyS if self.ctrl_down => Some("KeyS"),
                            KeyCode::KeyO if self.ctrl_down => Some("KeyO"),
                            KeyCode::Tab => Some("Tab"),
                            _ => None,
                        };
                        if let Some(key) = key {
                            emit_event(&ViewportEvent::Key {
                                code: key.to_owned(),
                            });
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render(event_loop);
                self.left_pressed = false;
                self.left_released = false;
                self.right_pressed = false;
                self.right_released = false;
                self.middle_pressed = false;
                self.middle_released = false;
                self.wheel = 0.0;
                self.focus_lost = false;
            }
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let shared = Arc::new(Mutex::new(SharedInput {
        sync: None,
        reload_models: false,
        shutdown: false,
    }));
    let reader_shared = Arc::clone(&shared);
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let reader = BufReader::new(stdin.lock());
        for line in reader.lines() {
            let Ok(line) = line else {
                break;
            };
            if line.trim().is_empty() {
                continue;
            }
            match parse_host_command(&line) {
                Ok(HostCommand::Sync(sync)) => {
                    if let Ok(mut guard) = reader_shared.lock() {
                        guard.sync = Some(*sync);
                    }
                }
                Ok(HostCommand::ReloadModels) => {
                    if let Ok(mut guard) = reader_shared.lock() {
                        guard.reload_models = true;
                    }
                }
                Ok(HostCommand::Shutdown) => {
                    if let Ok(mut guard) = reader_shared.lock() {
                        guard.shutdown = true;
                    }
                    break;
                }
                Err(error) => eprintln!("viewport: bad command: {error}"),
            }
        }
        // Host exited / pipe closed: shut the viewport down so no orphan
        // render process survives a killed editor host.
        if let Ok(mut guard) = reader_shared.lock() {
            guard.shutdown = true;
        }
    });
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = ViewportApp::new(shared);
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod hud_layout_tests {
    use super::*;

    #[test]
    fn viewport_hud_text_stays_legible_and_inside_bounds() {
        let raw = "Actor #1  x0 y1600  1.50x  -18deg";
        let compact = "Actor #1 x0 y1600 1.5x -18deg";
        for (width, height) in [
            (160.0, 100.0),
            (300.0, 180.0),
            (358.0, 204.0),
            (520.0, 300.0),
            (900.0, 520.0),
            (1400.0, 800.0),
        ] {
            let hud = UiCanvas::new(width as u32, height as u32);
            let (geo, glyph) = hud_text_metrics(width, height);
            assert!(geo >= 0.75 && glyph >= 1.0);
            let (label, label_scale) = fit_hud_label(&hud, raw, compact, width, geo, glyph);
            assert!(label.is_ascii());
            let pad_x = 7.0 * geo;
            let chip_w = hud.text_size(&label, label_scale)[0] + pad_x * 2.0;
            let max_chip_w = (width - 12.0 * geo).max(40.0);
            assert!(
                chip_w <= max_chip_w + 0.01,
                "label chip {chip_w} exceeds {max_chip_w} at {width}x{height}"
            );
            if width >= 340.0 {
                assert!(
                    label_scale >= 1.35,
                    "label shrank to {label_scale} at {width}x{height}"
                );
            } else if width >= 260.0 {
                assert!(
                    label_scale >= 1.0,
                    "label shrank to {label_scale} at {width}x{height}"
                );
            }
            if width >= 300.0 {
                let chip_h = 8.0 * label_scale + 8.0 * geo;
                assert!(6.0 * geo + chip_h <= height);
            }
            let (lines, hint_scale) = hud_hint_layout(&hud, width, geo, glyph);
            let margin = 9.0 * geo;
            let max_hint_w = (width - margin * 2.0 - 12.0 * geo).max(40.0);
            let mut widest = 0.0f32;
            for line in &lines {
                assert!(line.is_ascii(), "hint must use bitmap-font glyphs: {line}");
                let w = hud.text_size(line, hint_scale)[0];
                widest = widest.max(w);
                assert!(
                    w <= max_hint_w + 0.01,
                    "hint {w} exceeds {max_hint_w} at {width}x{height}"
                );
            }
            if width >= 300.0 {
                assert!(
                    hint_scale >= 1.0,
                    "hint shrank to {hint_scale} at {width}x{height}"
                );
            }
            let line_h = 8.0 * hint_scale;
            let gap = 3.0 * geo;
            let total_h = lines.len() as f32 * line_h + (lines.len() - 1) as f32 * gap;
            assert!(
                margin + widest + 12.0 * geo <= width - margin + 0.01,
                "hint chip overflows at {width}x{height}"
            );
            assert!(
                6.0 * geo + total_h <= height - 6.0 * geo + 0.01,
                "hint block is clipped at {width}x{height}"
            );
        }
    }
}
