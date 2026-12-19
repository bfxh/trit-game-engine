//! TRIT Studio editor host process (UI lives **outside** the game/render
//! process).
//!
//! This binary is the desktop-style editor shell: top bar + search, asset
//! sidebar, inspector, Liquid Glass viewport frame and the non-linear
//! animation sequencer. It spawns `trit-studio-viewport` as a separate child
//! process, embeds that process's native window into the viewport rectangle on
//! Windows and talks to it over line-delimited JSON on stdin/stdout. The 3D
//! scene, GPU skinning and viewport picking/orbiting all run in the child.

use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use lssmj_glass::{GlassCanvas, GlassPresetId, GlassStyle, GlassSurface};
use lssmj_scene_wgpu::{PostFxSettings, SceneWgpuBackend, UiImage};
use lssmj_ui::UiCanvas;
use lssmj_ui::unicode::FontFace;
use lssmj_view::FrameOutput;
use trit_input::InputFrame;
use trit_kernel::prelude::*;
use trit_runtime::Runtime;
use trit_window::assets;
use trit_window::editor_host::{EditorHostState, HostLayout, host_layout};
use trit_window::editor_protocol::{
    HostCommand, SyncState, ViewportAnimBlend, ViewportEvent, encode_host_command,
    parse_viewport_event,
};
use trit_window::studio::{EditorMode, StudioInput};
use trit_window::studio_ui::PaintCtx;
use trit_window::viewport_embed;
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{ElementState, KeyEvent, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

const STEP_NS: u64 = 1_000_000_000 / 60;
const EYE_MM: i64 = 1_600;

fn env_window_size(default: (u32, u32)) -> (u32, u32) {
    let Ok(raw) = std::env::var("TRIT_WINDOW_SIZE") else {
        return default;
    };
    let parsed = raw.trim().to_lowercase();
    let mut parts = parsed.split('x');
    let width = parts.next().and_then(|v| v.parse::<u32>().ok());
    let height = parts.next().and_then(|v| v.parse::<u32>().ok());
    match (width, height) {
        (Some(w), Some(h)) if (720..=2560).contains(&w) && (480..=1600).contains(&h) => (w, h),
        _ => default,
    }
}

fn env_frames() -> u64 {
    std::env::var("TRIT_WINDOW_FRAMES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(0)
}

fn load_font() -> Option<FontFace> {
    let candidates = [
        assets::asset_root().join("fonts/NotoSansSC-VF.ttf"),
        PathBuf::from("C:/Windows/Fonts/simhei.ttf"),
    ];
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

fn build_runtime() -> Runtime {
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

fn host_post_fx() -> PostFxSettings {
    PostFxSettings {
        exposure: 1.0,
        bloom_strength: 0.0,
        vignette: 0.0,
        grain: 0.0,
        ssao_strength: 0.0,
        dof_strength: 0.0,
        focus_distance_m: 10.0,
        aperture: 1.0,
        taa_enabled: false,
    }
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

struct ViewportLink {
    child: Child,
    stdin: ChildStdin,
    rx: Receiver<ViewportEvent>,
    alive: bool,
}

impl ViewportLink {
    fn spawn() -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|error| error.to_string())?;
        let dir = exe
            .parent()
            .ok_or_else(|| "无法定位可执行文件目录".to_owned())?;
        let name = if cfg!(windows) {
            "trit-studio-viewport.exe"
        } else {
            "trit-studio-viewport"
        };
        let viewport_exe = std::env::var_os("TRIT_VIEWPORT_EXE")
            .map(PathBuf::from)
            .unwrap_or_else(|| dir.join(name));
        if !viewport_exe.is_file() {
            return Err(format!(
                "找不到 3D 视口进程 {}（请先构建 trit-studio-viewport）",
                viewport_exe.display()
            ));
        }
        let mut child = Command::new(&viewport_exe)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("启动视口进程失败: {error}"))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| "视口进程 stdin 不可用".to_owned())?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| "视口进程 stdout 不可用".to_owned())?;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            for line in reader.lines() {
                let Ok(line) = line else {
                    break;
                };
                if line.trim().is_empty() {
                    continue;
                }
                match parse_viewport_event(&line) {
                    Ok(event) => {
                        if tx.send(event).is_err() {
                            break;
                        }
                    }
                    Err(error) => eprintln!("host: bad viewport event: {error}"),
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            rx,
            alive: true,
        })
    }

    fn send(&mut self, command: HostCommand) {
        if !self.alive {
            return;
        }
        let line = encode_host_command(&command);
        if writeln!(self.stdin, "{line}")
            .and_then(|()| self.stdin.flush())
            .is_err()
        {
            self.alive = false;
        }
    }

    fn poll(&self) -> Vec<ViewportEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.rx.try_recv() {
            events.push(event);
        }
        events
    }
}

impl Drop for ViewportLink {
    fn drop(&mut self) {
        self.send(HostCommand::Shutdown);
        if let Ok(Some(_)) = self.child.try_wait() {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(600);
        while Instant::now() < deadline {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn host_glass_style(radius: f32, tint: [f32; 4], rim: [f32; 4]) -> GlassStyle {
    let mut style = GlassPresetId::Regular.style();
    style.corner_radius_px = radius;
    style.squircle = 0.42;
    style.opacity = 0.80;
    style.blur.enabled = true;
    style.blur.radius_px = 32.0;
    style.blur.quality = 3;
    style.blur.saturation = 1.38;
    style.blur.brightness = 0.008;
    style.blur.contrast = 1.05;
    style.lens.enabled = true;
    style.lens.bevel_px = 34.0;
    style.lens.thickness = 0.84;
    style.lens.ior = 1.52;
    style.lens.dispersion_px = 1.5;
    style.lens.falloff = 1.8;
    style.tint.enabled = true;
    style.tint.color = tint;
    style.tint.tint_strength = 0.56;
    style.tint.luminance_adapt = 0.40;
    style.rim.enabled = true;
    style.rim.width_px = 1.7;
    style.rim.color = rim;
    style.rim.intensity = 1.30;
    style.rim.light_deg = 228.0;
    style.rim.sharpness = 2.4;
    style.rim.inner_glow = 0.30;
    style.rim.top_line = 0.95;
    style.shadow.enabled = true;
    style.shadow.offset_x = 0.0;
    style.shadow.offset_y = 14.0;
    style.shadow.blur_px = 36.0;
    style.shadow.spread_px = 0.0;
    style.shadow.ambient = 0.36;
    style.shadow.key = 0.52;
    style.clamped()
}

/// Dark aurora light field composited behind the Liquid Glass panels. Real
/// glass only reads as glass when there is colour behind it to blur, bend and
/// pick up in its rim; a flat black backdrop turns every panel into a grey
/// slab. Generated at half resolution and stretched by the sampler.
fn ambient_backdrop(width: u32, height: u32) -> UiImage {
    let iw = (width / 2).clamp(240, 720);
    let ih = (height / 2).clamp(160, 480);
    let mut rgba8 = vec![0u8; (iw * ih * 4) as usize];
    let blobs: [(f32, f32, f32, f32, [f32; 3], f32); 9] = [
        (0.07, 0.10, 0.30, 0.30, [0.10, 0.36, 0.92], 0.85),
        (0.94, 0.08, 0.28, 0.26, [0.52, 0.26, 0.98], 0.80),
        (0.10, 0.88, 0.32, 0.34, [0.04, 0.58, 0.72], 0.72),
        (0.90, 0.86, 0.34, 0.36, [0.24, 0.32, 0.98], 0.82),
        (0.56, 1.00, 0.24, 0.20, [1.00, 0.46, 0.18], 0.55),
        (0.50, 0.44, 0.34, 0.36, [0.08, 0.24, 0.64], 0.62),
        (0.02, 0.46, 0.17, 0.24, [0.86, 0.26, 0.52], 0.58),
        (0.98, 0.48, 0.17, 0.24, [0.08, 0.58, 0.94], 0.62),
        (0.36, 0.16, 0.16, 0.20, [0.16, 0.74, 0.86], 0.42),
    ];
    for y in 0..ih {
        let v = (y as f32 + 0.5) / ih as f32;
        for x in 0..iw {
            let u = (x as f32 + 0.5) / iw as f32;
            let lift = 1.0 - (v - 0.5).abs() * 0.9;
            let mut c = [
                0.010 + 0.008 * lift,
                0.015 + 0.011 * lift,
                0.036 + 0.024 * lift,
            ];
            for (bx, by, sx, sy, color, strength) in &blobs {
                let dx = (u - bx) / sx;
                let dy = (v - by) / sy;
                let w = (-(dx * dx + dy * dy) * 1.15).exp() * strength;
                c[0] += color[0] * w * 0.36;
                c[1] += color[1] * w * 0.36;
                c[2] += color[2] * w * 0.36;
            }
            let ribbon_pos = u * 0.78 - v * 0.46 - 0.04 - 0.10 * (v * 3.1).sin();
            let ribbon = (-(ribbon_pos * ribbon_pos) * 28.0).exp() * (1.0 - 0.35 * u);
            let ribbon_tint = [0.18 + 0.42 * u, 0.52, 0.98 - 0.22 * u];
            for (i, value) in ribbon_tint.iter().enumerate() {
                c[i] += value * ribbon * 0.075;
            }
            let arc_d = ((u - 0.80) * 1.15).powi(2) + ((v - 0.74) * 1.3).powi(2);
            let arc = (-(arc_d * 16.0)).exp() * 0.35;
            c[0] += 0.10 * arc;
            c[1] += 0.17 * arc;
            c[2] += 0.44 * arc;
            let hash = x.wrapping_mul(374_761_393) ^ y.wrapping_mul(668_265_263);
            let noise = ((hash % 1024) as f32 / 1024.0 - 0.5) * 0.006;
            for value in &mut c {
                *value = (*value + noise).max(0.0);
            }
            let idx = ((y * iw + x) * 4) as usize;
            rgba8[idx] = (c[0].clamp(0.0, 1.0).powf(0.96) * 255.0).round() as u8;
            rgba8[idx + 1] = (c[1].clamp(0.0, 1.0).powf(0.96) * 255.0).round() as u8;
            rgba8[idx + 2] = (c[2].clamp(0.0, 1.0).powf(0.96) * 255.0).round() as u8;
            rgba8[idx + 3] = 255;
        }
    }
    UiImage {
        rect_px: [0.0, 0.0, width as f32, height as f32],
        corner_radius_px: 0.0,
        width: iw,
        height: ih,
        rgba8,
    }
}

struct EditorApp {
    instance: Option<wgpu::Instance>,
    window: Option<Arc<Window>>,
    backend: Option<SceneWgpuBackend>,
    runtime: Option<Runtime>,
    font: Option<FontFace>,
    host: EditorHostState,
    link: Option<ViewportLink>,
    host_hwnd: i64,
    embedded: bool,
    embedded_visible: bool,
    last_content_px: [i32; 4],
    applied_import_revision: u64,
    cursor_pos: [f32; 2],
    mouse_down: bool,
    mouse_pressed: bool,
    mouse_released: bool,
    right_down: bool,
    right_pressed: bool,
    right_released: bool,
    wheel: f32,
    focus_lost: bool,
    ctrl_down: bool,
    shift_down: bool,
    frames: u64,
    submitted: u64,
    failures: u64,
    frame_target: u64,
    started: Instant,
    last_frame: Instant,
    last_output: Option<FrameOutput>,
}

impl EditorApp {
    /// Spawns the separate viewport renderer process after the host's own
    /// GPU device is ready (serialising GPU initialization between the two
    /// processes).
    fn spawn_viewport(&mut self) {
        if self.link.is_some() {
            return;
        }
        match ViewportLink::spawn() {
            Ok(link) => self.link = Some(link),
            Err(error) => {
                eprintln!("viewport process: {error}");
                self.host.status_extra = error;
            }
        }
    }

    fn new() -> Self {
        let mut host = EditorHostState::new(Some(assets::asset_root()));
        if let Ok(mode) = std::env::var("TRIT_WINDOW_MODE_VIEW")
            && matches!(
                mode.trim().to_ascii_lowercase().as_str(),
                "showcase" | "stage"
            )
        {
            host.studio.set_mode(EditorMode::Showcase);
        }
        let now = Instant::now();
        Self {
            instance: None,
            window: None,
            backend: None,
            runtime: None,
            font: load_font(),
            host,
            link: None,
            host_hwnd: 0,
            embedded: false,
            embedded_visible: true,
            last_content_px: [0; 4],
            applied_import_revision: 0,
            cursor_pos: [0.0; 2],
            mouse_down: false,
            mouse_pressed: false,
            mouse_released: false,
            right_down: false,
            right_pressed: false,
            right_released: false,
            wheel: 0.0,
            focus_lost: false,
            ctrl_down: false,
            shift_down: false,
            frames: 0,
            submitted: 0,
            failures: 0,
            frame_target: env_frames(),
            started: now,
            last_frame: now,
            last_output: None,
        }
    }

    fn render(&mut self, event_loop: &ActiveEventLoop) {
        let Some((width, height)) = self
            .backend
            .as_ref()
            .map(|backend| (backend.width(), backend.height()))
        else {
            return;
        };
        if let Some(link) = self.link.as_ref() {
            for event in link.poll() {
                if let ViewportEvent::Ready { .. } = &event {
                    self.last_content_px = [0; 4];
                }
                self.host.handle_viewport_event(event);
            }
        }
        let now = Instant::now();
        let wall_dt = now
            .saturating_duration_since(self.last_frame)
            .clamp(Duration::from_millis(1), Duration::from_millis(100));
        self.last_frame = now;
        let elapsed_s = now.saturating_duration_since(self.started).as_secs_f32();
        if self.host.advance(wall_dt.as_secs_f32()) {
            self.host.apply_sequence();
        }

        let revision = self.host.studio.import_revision();
        if self.applied_import_revision != revision {
            if let Some(link) = self.link.as_mut() {
                link.send(HostCommand::ReloadModels);
            }
            self.applied_import_revision = revision;
        }

        let width_f = width as f32;
        let height_f = height as f32;
        let layout: HostLayout = host_layout(width_f, height_f);

        if let Some(link) = self.link.as_mut()
            && link.alive
            && let Some(hwnd) = self.host.viewport_hwnd()
            && self.host_hwnd != 0
        {
            if !self.embedded {
                let ok = viewport_embed::embed_child(self.host_hwnd as isize, hwnd as isize);
                self.embedded = ok;
                self.host.set_viewport_embedded(ok);
                if ok {
                    println!(
                        "viewport embedded: host_hwnd={} child_hwnd={hwnd}",
                        self.host_hwnd
                    );
                    self.host.status_extra = format!(
                        "3D 视口进程已嵌入 · PID {}",
                        self.host.viewport_pid().unwrap_or(0)
                    );
                } else {
                    eprintln!("viewport embed failed (kept as separate window)");
                }
            }
            if self.embedded {
                let r = layout.viewport_content;
                let rect = [
                    r[0].round() as i32,
                    r[1].round() as i32,
                    r[2].round().max(1.0) as i32,
                    r[3].round().max(1.0) as i32,
                ];
                if rect != self.last_content_px {
                    let corner = ((15.0 * layout.scale).round() as i32).clamp(8, 26);
                    viewport_embed::place_child(
                        hwnd as isize,
                        rect[0],
                        rect[1],
                        rect[2],
                        rect[3],
                        corner,
                    );
                    self.last_content_px = rect;
                }
                let should_show = self.host.studio.mode() != EditorMode::Exhibit;
                if should_show != self.embedded_visible {
                    viewport_embed::set_child_visible(hwnd as isize, should_show);
                    self.embedded_visible = should_show;
                }
            }
        }

        let input = StudioInput {
            pointer: self.cursor_pos,
            pressed: self.mouse_pressed,
            down: self.mouse_down,
            released: self.mouse_released,
            wheel: self.wheel,
            focus_lost: self.focus_lost,
            right_pressed: self.right_pressed,
            right_down: self.right_down,
            right_released: self.right_released,
            middle_pressed: false,
            middle_down: false,
            middle_released: false,
            ctrl_down: self.ctrl_down,
            shift_down: self.shift_down,
        };
        self.mouse_pressed = false;
        self.mouse_released = false;
        self.right_pressed = false;
        self.right_released = false;
        self.wheel = 0.0;
        self.focus_lost = false;

        let mut hud = UiCanvas::new(width, height);
        let s = layout.scale;
        let mut glass = GlassCanvas::new(width, height);
        glass.set_quality(self.host.studio.quality());
        glass.set_accessibility(self.host.studio.accessibility());
        let radius = (25.0_f32 * s).clamp(18.0, 34.0);
        for (id, rect, z, tint, rim) in [
            (
                1u64,
                layout.top_bar,
                0i32,
                [0.008, 0.014, 0.036, 0.86],
                [0.86, 0.94, 1.0, 0.98],
            ),
            (
                2,
                layout.assets,
                1,
                [0.007, 0.012, 0.032, 0.86],
                [0.86, 0.93, 1.0, 0.96],
            ),
            (
                3,
                layout.inspector,
                2,
                [0.008, 0.011, 0.034, 0.86],
                [0.84, 0.93, 1.0, 0.96],
            ),
            (
                4,
                layout.viewport_frame,
                3,
                [0.005, 0.010, 0.028, 0.86],
                [0.86, 0.94, 1.0, 0.98],
            ),
            (
                5,
                layout.timeline,
                4,
                [0.008, 0.011, 0.034, 0.86],
                [0.86, 0.92, 1.0, 0.98],
            ),
        ] {
            glass.push(GlassSurface {
                id,
                rect_px: rect,
                style: host_glass_style(radius, tint, rim),
                z,
            });
        }
        let mut images = Vec::new();
        {
            let mut ctx = PaintCtx {
                ui: &mut hud,
                font: self.font.as_mut(),
                has_font: false,
                pointer: input.pointer,
                pressed: input.pressed,
                down: input.down,
                released: input.released,
                wheel: input.wheel,
                active: None,
                claimed: false,
                shaped: std::collections::HashMap::new(),
            };
            ctx.has_font = ctx.font.is_some();
            self.host.paint(&mut ctx, &layout, &input, &mut images);
        }
        if self.host.sequence.take_dirty() {
            self.host.apply_sequence();
        }
        // Context menu overlay: rendered after the base HUD glyphs so its
        // opaque panel covers underlying timeline text completely.
        let mut overlay = UiCanvas::new(width, height);
        if self.host.timeline_overlay_active() {
            let mut ctx = PaintCtx {
                ui: &mut overlay,
                font: self.font.as_mut(),
                has_font: false,
                pointer: input.pointer,
                pressed: input.pressed,
                down: input.down,
                released: input.released,
                wheel: 0.0,
                active: None,
                claimed: false,
                shaped: std::collections::HashMap::new(),
            };
            ctx.has_font = ctx.font.is_some();
            self.host.paint_timeline_overlay(&mut ctx, &layout);
        }

        if let Some(link) = self.link.as_mut() {
            let anim_blend = self.host.studio.animation_blend().map(|blend| {
                let pose_count = usize::from(blend.pose_count).min(4);
                let multi = pose_count > 2;
                ViewportAnimBlend {
                    actor_id: blend.actor_id,
                    time_a_s: blend.time_a_s,
                    time_b_s: blend.time_b_s,
                    weight_b: blend.weight_b,
                    times_s: if multi {
                        blend.times_s[..pose_count].to_vec()
                    } else {
                        Vec::new()
                    },
                    weights: if multi {
                        blend.weights[..pose_count].to_vec()
                    } else {
                        Vec::new()
                    },
                }
            });
            let sync = SyncState {
                actors: self.host.studio.viewport_actors(elapsed_s),
                camera: self.host.studio.camera_viewport(),
                selected_actor: self.host.studio.selected_actor_id(),
                anim_time_s: self.host.studio.animation_time_seconds(),
                anim_blend,
                showcase: self.host.studio.mode() == EditorMode::Showcase,
                allow_drag: self.host.studio.mode() == EditorMode::Edit,
            };
            link.send(HostCommand::Sync(Box::new(sync)));
        }

        let Some(backend) = self.backend.as_mut() else {
            return;
        };
        backend.set_shadows_enabled(false);
        backend.set_post_fx(host_post_fx());
        backend.set_animation_time(0.0);
        backend.clear_glass_ui();
        backend.set_glass_ui(&glass);
        backend.set_ui(&hud);
        backend.set_ui_overlay(&overlay);
        backend.set_ui_images(Vec::new());
        backend.set_ui_foreground_images(images);
        let (Some(runtime), Some(window)) = (self.runtime.as_mut(), self.window.as_ref()) else {
            return;
        };
        let camera = runtime.camera().local_mm;
        backend.set_camera_world_mm([camera.x, camera.y, camera.z]);
        let input_frame = InputFrame {
            events: Vec::new(),
            pointer: None,
            dropped: 0,
            held: Vec::new(),
        };
        let dt_ns = u64::try_from(wall_dt.as_nanos()).unwrap_or(STEP_NS);
        let result = runtime.frame_with_input_dt(
            backend,
            input_frame,
            &[],
            [0.020, 0.026, 0.040, 1.0],
            dt_ns,
            |_, _| {},
        );
        self.frames += 1;
        match result {
            Ok(Some(outcome)) => {
                self.submitted += 1;
                self.last_output = Some(outcome.output.clone());
                if self.submitted.is_multiple_of(30) {
                    println!(
                        "host frame={} size={}x{} workspace={:?} glass_surfaces={} viewport_pid={:?}",
                        self.submitted,
                        outcome.output.width,
                        outcome.output.height,
                        self.host.studio.mode(),
                        backend.glass_surface_count(),
                        self.host.viewport_pid(),
                    );
                }
            }
            Ok(None) => {}
            Err(error) => {
                self.failures += 1;
                eprintln!("host frame error at {}: {error}", self.frames);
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
            println!(
                "VALIDATION frames={} submitted={} failures={} elapsed_ms={} final_size={} final_hash={} mode=studio-host glass_surfaces={} import_revision={} workspace={:?} viewport_pid={:?} viewport_embedded={}",
                self.frames,
                self.submitted,
                self.failures,
                self.started.elapsed().as_millis(),
                size,
                hash,
                backend.glass_surface_count(),
                self.host.studio.import_revision(),
                self.host.studio.mode(),
                self.host.viewport_pid(),
                self.host.viewport_embedded(),
            );
            event_loop.exit();
            return;
        }
        window.request_redraw();
    }
}

impl ApplicationHandler for EditorApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.backend.is_some() {
            if let Some(window) = self.window.as_ref() {
                window.request_redraw();
            }
            return;
        }
        let (init_w, init_h) = env_window_size((1280, 800));
        let window = Arc::new(
            event_loop
                .create_window(
                    Window::default_attributes()
                        .with_title("TRIT Studio · Editor Host")
                        .with_inner_size(PhysicalSize::new(init_w, init_h)),
                )
                .expect("create editor host window"),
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
            .expect("create host surface");
        let mut backend = SceneWgpuBackend::new(&instance, surface, size.width, size.height)
            .expect("create host backend");
        backend.set_backdrop_images(vec![ambient_backdrop(size.width, size.height)]);
        println!(
            "TRIT Studio host ready: {}x{} {:?} adapter={} viewport_pid={:?}",
            backend.width(),
            backend.height(),
            backend.format(),
            backend.adapter_name(),
            self.host.viewport_pid()
        );
        self.instance = Some(instance);
        self.host_hwnd = window_handle_i64(&window);
        self.window = Some(window.clone());
        self.backend = Some(backend);
        self.runtime = Some(build_runtime());
        self.started = Instant::now();
        self.last_frame = self
            .started
            .checked_sub(Duration::from_millis(16))
            .unwrap_or(self.started);
        self.spawn_viewport();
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
                    self.mouse_down = false;
                    self.focus_lost = true;
                }
            }
            WindowEvent::Resized(size) => {
                if size.width > 0
                    && size.height > 0
                    && let Some(backend) = self.backend.as_mut()
                {
                    backend.resize(size.width, size.height);
                    if std::env::var_os("TRIT_NO_BACKDROP").is_none() {
                        backend
                            .set_backdrop_images(vec![ambient_backdrop(size.width, size.height)]);
                    }
                    self.last_content_px = [0; 4];
                    if let Some(window) = self.window.as_ref() {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::DroppedFile(path) => {
                if trit_window::video_lib::is_video_path(&path) {
                    match self.host.import_video_file(&path) {
                        Ok(message) => println!("host video imported: {message}"),
                        Err(error) => {
                            eprintln!("host video import failed: {error}");
                            self.host
                                .studio
                                .set_status(format!("视频导入失败: {error}"));
                        }
                    }
                    return;
                }
                match self.host.studio.import_model_path(&path) {
                    Ok(id) => {
                        println!("host model imported: {id}");
                        self.host
                            .studio
                            .set_status(format!("已导入模型 {id} · 已加入左侧「模型」"));
                    }
                    Err(error) => {
                        eprintln!("host model import failed: {error}");
                        self.host
                            .studio
                            .set_status(format!("模型导入失败: {error}"));
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_pos = [position.x as f32, position.y as f32];
            }
            WindowEvent::MouseInput { state, button, .. } => match button {
                MouseButton::Left => match state {
                    ElementState::Pressed => {
                        self.mouse_down = true;
                        self.mouse_pressed = true;
                    }
                    ElementState::Released => {
                        self.mouse_down = false;
                        self.mouse_released = true;
                    }
                },
                MouseButton::Right => match state {
                    ElementState::Pressed => {
                        self.right_down = true;
                        self.right_pressed = true;
                    }
                    ElementState::Released => {
                        self.right_down = false;
                        self.right_released = true;
                    }
                },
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
                        text,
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
                        KeyCode::ShiftLeft | KeyCode::ShiftRight => {
                            self.shift_down = pressed;
                            return;
                        }
                        _ => {}
                    }
                    let search_focused = self.host.studio.search_focused();
                    if pressed && !repeat {
                        if search_focused {
                            match code {
                                KeyCode::Escape | KeyCode::Enter => {
                                    self.host.studio.set_search_focus(false);
                                    return;
                                }
                                KeyCode::Backspace => {
                                    self.host.studio.search_backspace();
                                    return;
                                }
                                _ => {}
                            }
                        } else {
                            let name = match code {
                                KeyCode::Escape => {
                                    if self.host.dismiss_timeline_overlay() {
                                        return;
                                    }
                                    let _ = self.host.studio.handle_escape();
                                    return;
                                }
                                KeyCode::KeyQ => Some("KeyQ"),
                                KeyCode::KeyE => Some("KeyE"),
                                KeyCode::KeyF => Some("KeyF"),
                                KeyCode::KeyR => Some("KeyR"),
                                KeyCode::Space => Some("Space"),
                                KeyCode::Delete | KeyCode::Backspace => Some("Delete"),
                                KeyCode::Tab => Some("Tab"),
                                KeyCode::KeyD if self.ctrl_down => Some("KeyD"),
                                KeyCode::KeyZ if self.ctrl_down => Some("KeyZ"),
                                KeyCode::KeyY if self.ctrl_down => Some("KeyY"),
                                KeyCode::KeyS if self.ctrl_down => Some("KeyS"),
                                KeyCode::KeyO if self.ctrl_down => Some("KeyO"),
                                _ => None,
                            };
                            if let Some(name) = name
                                && self.host.handle_shortcut(name, self.ctrl_down)
                            {
                                return;
                            }
                        }
                    }
                    if pressed
                        && let Some(text) = text.as_deref()
                        && !self.ctrl_down
                        && !text.chars().all(char::is_control)
                    {
                        if !self.host.studio.search_focused() {
                            self.host.studio.set_search_focus(true);
                        }
                        self.host.studio.search_push_str(text);
                    }
                }
            }
            WindowEvent::RedrawRequested => self.render(event_loop),
            _ => {}
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = EditorApp::new();
    event_loop.run_app(&mut app)?;
    if let Some(link) = app.link.as_mut() {
        link.send(HostCommand::Shutdown);
    }
    println!(
        "studio host exited: frames={} submitted={} failures={} workspace={:?}",
        app.frames,
        app.submitted,
        app.failures,
        app.host.studio.mode()
    );
    Ok(())
}
