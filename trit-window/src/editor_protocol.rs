//! Line-delimited JSON protocol between the editor host process
//! (`trit-studio`, UI outside the game/render process) and the embedded 3D
//! viewport process (`trit-studio-viewport`).
//!
//! Host → viewport messages are [`HostCommand`] values written to the child's
//! stdin, one JSON object per line. Viewport → host messages are
//! [`ViewportEvent`] values written to stdout, one JSON object per line.

use serde::{Deserialize, Serialize};

/// One 3D actor pose sent from the host to the viewport renderer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewportActor {
    /// Stable actor id.
    pub id: u64,
    /// Material/model asset id (model-bound for 3D characters, box otherwise).
    pub asset: u64,
    /// World position in millimetres.
    pub position_mm: [f32; 3],
    /// Yaw rotation in degrees.
    pub yaw_deg: f32,
    /// Uniform scale (applied to models via the engine's model-scale hint).
    pub scale: f32,
    /// Unscaled half extents in millimetres (hit testing / gizmo selection).
    pub half_mm: [i32; 3],
    /// Background ambient actors are rendered but never clickable.
    pub ambient: bool,
}

/// Orbit camera state shared between host and viewport.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewportCamera {
    /// Orbit pivot in world millimetres.
    pub target_mm: [f32; 3],
    /// Camera yaw in degrees (0 looks along +Z).
    pub yaw_deg: f32,
    /// Camera pitch in degrees (negative looks down from above).
    pub pitch_deg: f32,
    /// Eye distance from the pivot in millimetres.
    pub distance_mm: f32,
}

impl Default for ViewportCamera {
    fn default() -> Self {
        Self {
            target_mm: [0.0, 1600.0, -6800.0],
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            distance_mm: 5200.0,
        }
    }
}

const VIEWPORT_TAN_HALF_FOV: f32 = 0.577_350_3;

/// Camera right/up/forward basis vectors for yaw/pitch (matching the engine).
pub fn camera_basis(yaw_deg: f32, pitch_deg: f32) -> ([f32; 3], [f32; 3], [f32; 3]) {
    let yaw = if yaw_deg.is_finite() {
        yaw_deg.to_radians()
    } else {
        0.0
    };
    let pitch = if pitch_deg.is_finite() {
        pitch_deg.to_radians()
    } else {
        0.0
    };
    let (sin_yaw, cos_yaw) = yaw.sin_cos();
    let (sin_pitch, cos_pitch) = pitch.sin_cos();
    (
        [cos_yaw, 0.0, -sin_yaw],
        [-sin_pitch * sin_yaw, cos_pitch, -sin_pitch * cos_yaw],
        [cos_pitch * sin_yaw, sin_pitch, cos_pitch * cos_yaw],
    )
}

/// World-space eye position in millimetres for an orbit camera.
pub fn camera_eye_mm(camera: &ViewportCamera) -> [f32; 3] {
    let (_, _, forward) = camera_basis(camera.yaw_deg, camera.pitch_deg);
    [
        camera.target_mm[0] - forward[0] * camera.distance_mm,
        camera.target_mm[1] - forward[1] * camera.distance_mm,
        camera.target_mm[2] - forward[2] * camera.distance_mm,
    ]
}

/// Projects a world point to viewport pixels; returns `(screen_xy, depth)`.
pub fn project_point(
    camera: &ViewportCamera,
    pos: [f32; 3],
    width: f32,
    height: f32,
) -> Option<([f32; 2], f32)> {
    let basis = camera_basis(camera.yaw_deg, camera.pitch_deg);
    let eye = camera_eye_mm(camera);
    let rel = [pos[0] - eye[0], pos[1] - eye[1], pos[2] - eye[2]];
    let depth = rel[0] * basis.2[0] + rel[1] * basis.2[1] + rel[2] * basis.2[2];
    if !depth.is_finite() || depth <= 50.0 {
        return None;
    }
    let aspect = (width / height.max(1.0)).max(0.1);
    let half_h = depth * VIEWPORT_TAN_HALF_FOV;
    let x_cam = rel[0] * basis.0[0] + rel[1] * basis.0[1] + rel[2] * basis.0[2];
    let y_cam = rel[0] * basis.1[0] + rel[1] * basis.1[1] + rel[2] * basis.1[2];
    let ndc_x = x_cam / (half_h * aspect);
    let ndc_y = y_cam / half_h;
    Some((
        [(ndc_x + 1.0) * 0.5 * width, (1.0 - ndc_y) * 0.5 * height],
        depth,
    ))
}

/// Multi-pose skeletal blend for one actor, sent from the host to the
/// viewport renderer. `time_a_s`/`time_b_s`/`weight_b` carry the two-pose
/// summary; when three or four skeleton clips overlap, `times_s`/`weights`
/// carry the full per-pose clocks and normalized weights (legacy two-pose
/// messages omit both vectors).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ViewportAnimBlend {
    /// Actor id whose skinned model uses the blended pose.
    pub actor_id: u64,
    /// Clip A clock in seconds (primary pose).
    pub time_a_s: f32,
    /// Clip B clock in seconds (incoming pose).
    pub time_b_s: f32,
    /// Blend weight of clip B (`0..=1`).
    pub weight_b: f32,
    /// Per-pose clocks for 3–4 overlapping clips (empty = use A/B pair).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub times_s: Vec<f32>,
    /// Per-pose normalized weights matching `times_s`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub weights: Vec<f32>,
}

/// Maximum pose slots understood by the viewport renderer.
pub const MAX_VIEWPORT_POSE_SLOTS: usize = 4;

impl ViewportAnimBlend {
    /// Four-slot pose clocks and weights for the renderer: uses `times_s` and
    /// `weights` when present (padded to four slots), otherwise the legacy
    /// two-pose `(time_a_s, time_b_s, weight_b)` pair.
    pub fn pose_slots(
        &self,
    ) -> (
        [f32; MAX_VIEWPORT_POSE_SLOTS],
        [f32; MAX_VIEWPORT_POSE_SLOTS],
    ) {
        if !self.times_s.is_empty() && self.times_s.len() == self.weights.len() {
            let mut times = [self.times_s[0]; MAX_VIEWPORT_POSE_SLOTS];
            let mut weights = [0.0f32; MAX_VIEWPORT_POSE_SLOTS];
            let count = self.times_s.len().min(MAX_VIEWPORT_POSE_SLOTS);
            times[..count].copy_from_slice(&self.times_s[..count]);
            weights[..count].copy_from_slice(&self.weights[..count]);
            (times, weights)
        } else {
            let weight_b = if self.weight_b.is_finite() {
                self.weight_b.clamp(0.0, 1.0)
            } else {
                0.0
            };
            (
                [self.time_a_s, self.time_b_s, self.time_a_s, self.time_a_s],
                [1.0 - weight_b, weight_b, 0.0, 0.0],
            )
        }
    }
}

/// Complete per-frame viewport synchronization state.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SyncState {
    /// Actors to render (host is the scene authority).
    pub actors: Vec<ViewportActor>,
    /// Camera pose.
    pub camera: ViewportCamera,
    /// Selected actor id (draws the selection gizmo).
    pub selected_actor: Option<u64>,
    /// Global skeletal animation clock in seconds.
    pub anim_time_s: f32,
    /// Optional multi-pose skeletal blend for one actor (overlapping skeleton clips).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anim_blend: Option<ViewportAnimBlend>,
    /// True in showcase mode (plain wheel zooms camera, actors spin host-side).
    pub showcase: bool,
    /// True in edit mode (left-drag moves actors inside the viewport).
    pub allow_drag: bool,
}

/// Host → viewport commands (stdin, one JSON line each).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum HostCommand {
    /// Replace the viewport's scene/camera/selection/animation state.
    Sync(Box<SyncState>),
    /// Rescan `assets/models` + `assets/imported_models` and rebuild the GPU
    /// model/material cache (after the host imported a GLB).
    ReloadModels,
    /// Exit the viewport process gracefully.
    Shutdown,
}

/// Viewport → host events (stdout, one JSON line each).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum ViewportEvent {
    /// Viewport window created; `hwnd` is the native window handle to embed.
    Ready { hwnd: i64, pid: u32 },
    /// User clicked an actor (or empty space) inside the viewport.
    SelectActor { id: Option<u64> },
    /// User dragged an actor to a new base position.
    ActorMoved { id: u64, position_mm: [f32; 3] },
    /// Orbit / pan / zoom changed the viewport camera.
    CameraChanged { camera: ViewportCamera },
    /// Wheel over the viewport while an editable actor is selected: the host
    /// scales the actor by this factor.
    WheelScale { factor: f32 },
    /// Keyboard shortcut pressed while the viewport had focus; the host
    /// reinterprets it (Q/E rotate, Del delete, F focus, R reset, Space play,
    /// Ctrl+D duplicate, Tab toggle mode).
    Key { code: String },
    /// Non-fatal error message for the host console.
    Error { message: String },
}

/// Parses one JSON command line from the host.
pub fn parse_host_command(line: &str) -> Result<HostCommand, String> {
    serde_json::from_str(line.trim()).map_err(|error| error.to_string())
}

/// Parses one JSON event line from the viewport.
pub fn parse_viewport_event(line: &str) -> Result<ViewportEvent, String> {
    serde_json::from_str(line.trim()).map_err(|error| error.to_string())
}

/// Serializes a host command into one line (no trailing newline).
pub fn encode_host_command(command: &HostCommand) -> String {
    serde_json::to_string(command).unwrap_or_else(|_| "{\"cmd\":\"shutdown\"}".to_owned())
}

/// Serializes a viewport event into one line (no trailing newline).
pub fn encode_viewport_event(event: &ViewportEvent) -> String {
    serde_json::to_string(event).unwrap_or_else(|_| "{}".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_command_round_trips_json_lines() {
        let sync = SyncState {
            actors: vec![ViewportActor {
                id: 7,
                asset: 16,
                position_mm: [1.0, 1600.0, -6800.0],
                yaw_deg: -18.0,
                scale: 1.5,
                half_mm: [620, 620, 620],
                ambient: false,
            }],
            camera: ViewportCamera {
                target_mm: [0.0, 1600.0, -6800.0],
                yaw_deg: 32.0,
                pitch_deg: -12.0,
                distance_mm: 4800.0,
            },
            selected_actor: Some(7),
            anim_time_s: 0.75,
            anim_blend: Some(ViewportAnimBlend {
                actor_id: 7,
                time_a_s: 0.75,
                time_b_s: 0.25,
                weight_b: 0.5,
                times_s: Vec::new(),
                weights: Vec::new(),
            }),
            showcase: false,
            allow_drag: true,
        };
        let command = HostCommand::Sync(Box::new(sync));
        let line = encode_host_command(&command);
        assert!(!line.contains('\n'));
        let parsed = parse_host_command(&line).unwrap();
        assert_eq!(parsed, command);
        // Older messages without the optional blend field still parse.
        let legacy = line.replace(
            ",\"anim_blend\":{\"actor_id\":7,\"time_a_s\":0.75,\"time_b_s\":0.25,\"weight_b\":0.5}",
            "",
        );
        let parsed_legacy = parse_host_command(&legacy).unwrap();
        match parsed_legacy {
            HostCommand::Sync(state) => assert!(state.anim_blend.is_none()),
            other => panic!("expected sync, got {other:?}"),
        }
        // Multi-pose blends carry times_s/weights; two-pose slots fall back to
        // the legacy pair, and three-pose slots pad to four.
        let two = ViewportAnimBlend {
            actor_id: 7,
            time_a_s: 0.75,
            time_b_s: 0.25,
            weight_b: 0.25,
            times_s: Vec::new(),
            weights: Vec::new(),
        };
        assert_eq!(
            two.pose_slots(),
            ([0.75, 0.25, 0.75, 0.75], [0.75, 0.25, 0.0, 0.0])
        );
        let multi = ViewportAnimBlend {
            actor_id: 7,
            time_a_s: 0.5,
            time_b_s: 1.5,
            weight_b: 0.25,
            times_s: vec![0.5, 1.5, 2.5],
            weights: vec![0.5, 0.25, 0.25],
        };
        assert_eq!(
            multi.pose_slots(),
            ([0.5, 1.5, 2.5, 0.5], [0.5, 0.25, 0.25, 0.0])
        );
        let multi_line = serde_json::to_string(&HostCommand::Sync(Box::new(SyncState {
            anim_blend: Some(multi.clone()),
            ..SyncState::default()
        })))
        .unwrap();
        assert!(
            multi_line.contains("\"times_s\":[0.5,1.5,2.5]"),
            "{multi_line}"
        );
        assert!(
            multi_line.contains("\"weights\":[0.5,0.25,0.25]"),
            "{multi_line}"
        );
        match parse_host_command(&multi_line).unwrap() {
            HostCommand::Sync(state) => assert_eq!(state.anim_blend, Some(multi)),
            other => panic!("expected sync, got {other:?}"),
        }
        // Legacy JSON without times_s/weights parses into empty vectors.
        let legacy_multi = multi_line
            .replace(",\"times_s\":[0.5,1.5,2.5]", "")
            .replace(",\"weights\":[0.5,0.25,0.25]", "");
        match parse_host_command(&legacy_multi).unwrap() {
            HostCommand::Sync(state) => {
                let blend = state.anim_blend.expect("blend");
                assert!(blend.times_s.is_empty() && blend.weights.is_empty());
                assert_eq!(
                    blend.pose_slots(),
                    ([0.5, 1.5, 0.5, 0.5], [0.75, 0.25, 0.0, 0.0])
                );
            }
            other => panic!("expected sync, got {other:?}"),
        }
        assert_eq!(
            parse_host_command(&encode_host_command(&HostCommand::ReloadModels)).unwrap(),
            HostCommand::ReloadModels
        );
        assert_eq!(
            parse_host_command(&encode_host_command(&HostCommand::Shutdown)).unwrap(),
            HostCommand::Shutdown
        );
    }

    #[test]
    fn viewport_events_round_trip_json_lines() {
        let events = vec![
            ViewportEvent::Ready {
                hwnd: 123456,
                pid: 42,
            },
            ViewportEvent::SelectActor { id: Some(5) },
            ViewportEvent::ActorMoved {
                id: 5,
                position_mm: [42.0, 1600.0, -6900.0],
            },
            ViewportEvent::CameraChanged {
                camera: ViewportCamera::default(),
            },
            ViewportEvent::WheelScale { factor: 1.018 },
            ViewportEvent::Key {
                code: "KeyF".to_owned(),
            },
            ViewportEvent::Error {
                message: "boom".to_owned(),
            },
        ];
        for event in events {
            let line = encode_viewport_event(&event);
            assert!(!line.contains('\n'));
            assert_eq!(parse_viewport_event(&line).unwrap(), event);
        }
        assert!(parse_host_command("not json").is_err());
        assert!(parse_viewport_event("{\"event\":\"nope\"}").is_err());
    }

    #[test]
    fn camera_helpers_match_default_framing() {
        let camera = ViewportCamera::default();
        assert_eq!(camera_eye_mm(&camera), [0.0, 1600.0, -12000.0]);
        let (center, depth) = project_point(&camera, [0.0, 1600.0, -6800.0], 800.0, 600.0).unwrap();
        assert!((center[0] - 400.0).abs() < 1e-3 && (center[1] - 300.0).abs() < 1e-3);
        assert!((depth - 5200.0).abs() < 1e-3);
        let orbited = ViewportCamera {
            yaw_deg: 90.0,
            ..camera
        };
        let eye = camera_eye_mm(&orbited);
        assert!(
            (eye[0] + 5200.0).abs() < 1e-2,
            "yaw 90 orbits to -X: {eye:?}"
        );
        let (center, _) = project_point(&orbited, camera.target_mm, 800.0, 600.0).unwrap();
        assert!((center[0] - 400.0).abs() < 1e-3 && (center[1] - 300.0).abs() < 1e-3);
    }
}
